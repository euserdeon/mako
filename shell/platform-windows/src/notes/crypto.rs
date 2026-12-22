//! Local authenticated encryption for Locked Notes using Windows CNG (`BCrypt`).
//!
//! - Key derivation: **PBKDF2-HMAC-SHA256** (100,000 iterations, random 16-byte salt).
//! - Cipher: **AES-256-GCM** (unique random 12-byte nonce per encrypted note, 16-byte auth tag).
//! - Zero external crypto crates; uses `Win32_Security_Cryptography` built into Windows.

use std::ptr;

use windows::Win32::Security::Cryptography::{
    BCRYPT_AES_ALGORITHM, BCRYPT_ALG_HANDLE, BCRYPT_ALG_HANDLE_HMAC_FLAG,
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
    BCRYPT_CHAIN_MODE_GCM, BCRYPT_CHAINING_MODE, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider, BCryptDecrypt,
    BCryptDeriveKeyPBKDF2, BCryptDestroyKey, BCryptEncrypt, BCryptGenRandom, BCryptGenerateSymmetricKey,
    BCryptOpenAlgorithmProvider, BCryptSetProperty,
};

const PBKDF2_ITERATIONS: u64 = 100_000;
const KEY_LEN: usize = 32;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const VAULT_CHECK_PLAIN: &[u8] = b"mako-notes-vault-ok-v1";

/// Stored in SQLite `meta` table under key `'lock_vault'`. Never stores the plaintext password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VaultConfig {
    pub salt_hex: String,
    pub check_nonce_hex: String,
    pub check_ct_hex: String,
    pub check_tag_hex: String,
    pub hint: String,
}

impl VaultConfig {
    pub(super) fn to_json(&self) -> String {
        serde_json::json!({
            "salt_hex": self.salt_hex,
            "check_nonce_hex": self.check_nonce_hex,
            "check_ct_hex": self.check_ct_hex,
            "check_tag_hex": self.check_tag_hex,
            "hint": self.hint,
        })
        .to_string()
    }

    pub(super) fn from_json(raw: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(raw).ok()?;
        Some(Self {
            salt_hex: v.get("salt_hex")?.as_str()?.to_string(),
            check_nonce_hex: v.get("check_nonce_hex")?.as_str()?.to_string(),
            check_ct_hex: v.get("check_ct_hex")?.as_str()?.to_string(),
            check_tag_hex: v.get("check_tag_hex")?.as_str()?.to_string(),
            hint: v
                .get("hint")
                .and_then(|h| h.as_str())
                .unwrap_or_default()
                .to_string(),
        })
    }
}

/// Encrypted payload stored in `notes.doc_json` when a note is locked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EncryptedEnvelope {
    pub v: u8,
    pub nonce_hex: String,
    pub ct_hex: String,
    pub tag_hex: String,
}

/// Marker prefix allowing `db.rs` to distinguish encrypted envelopes from plaintext `NoteDoc` JSON.
pub(super) const ENVELOPE_PREFIX: &str = "MAKOENC1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CryptoError {
    WrongPassword,
    Platform,
    Format,
}

struct AlgGuard(BCRYPT_ALG_HANDLE);
impl Drop for AlgGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Balanced with `BCryptOpenAlgorithmProvider`.
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
}

struct KeyGuard(BCRYPT_KEY_HANDLE);
impl Drop for KeyGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Balanced with `BCryptGenerateSymmetricKey`.
            unsafe {
                let _ = BCryptDestroyKey(self.0);
            }
        }
    }
}

fn random_bytes(buf: &mut [u8]) -> Result<(), CryptoError> {
    // SAFETY: Valid mutable slice passed to Windows CSPRNG.
    let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_ok() {
        Ok(())
    } else {
        Err(CryptoError::Platform)
    }
}

/// Derives a 256-bit key from `password` and `salt` via PBKDF2-HMAC-SHA256.
pub(super) fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; KEY_LEN], CryptoError> {
    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: Standard CNG SHA-256 HMAC provider open/close.
    let st = unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_ALG_HANDLE_HMAC_FLAG,
        )
    };
    if st.is_err() {
        return Err(CryptoError::Platform);
    }
    let _guard = AlgGuard(alg);

    let mut key = [0u8; KEY_LEN];
    let pw = password.as_bytes();
    // SAFETY: All slices are valid for the duration of the synchronous call.
    let st = unsafe {
        BCryptDeriveKeyPBKDF2(
            alg,
            Some(pw),
            Some(salt),
            PBKDF2_ITERATIONS,
            &mut key,
            0,
        )
    };
    if st.is_ok() {
        Ok(key)
    } else {
        Err(CryptoError::Platform)
    }
}

/// Creates a new vault verifier for `password` with optional `hint`.
pub(super) fn create_vault(password: &str, hint: String) -> Result<(VaultConfig, [u8; KEY_LEN]), CryptoError> {
    let mut salt = [0u8; SALT_LEN];
    random_bytes(&mut salt)?;
    let key = derive_key(password, &salt)?;
    let env = encrypt_bytes(&key, VAULT_CHECK_PLAIN)?;
    Ok((
        VaultConfig {
            salt_hex: hex_encode(&salt),
            check_nonce_hex: env.nonce_hex,
            check_ct_hex: env.ct_hex,
            check_tag_hex: env.tag_hex,
            hint,
        },
        key,
    ))
}

/// Verifies `password` against `vault` and returns the derived 256-bit key on success.
pub(super) fn unlock_vault(vault: &VaultConfig, password: &str) -> Result<[u8; KEY_LEN], CryptoError> {
    let salt = hex_decode(&vault.salt_hex).ok_or(CryptoError::Format)?;
    let key = derive_key(password, &salt)?;
    let env = EncryptedEnvelope {
        v: 1,
        nonce_hex: vault.check_nonce_hex.clone(),
        ct_hex: vault.check_ct_hex.clone(),
        tag_hex: vault.check_tag_hex.clone(),
    };
    let plain = decrypt_bytes(&key, &env)?;
    if plain.as_slice() == VAULT_CHECK_PLAIN {
        Ok(key)
    } else {
        Err(CryptoError::WrongPassword)
    }
}

/// Encrypts `plaintext` with `AES-256-GCM` and a fresh random 12-byte nonce.
pub(super) fn encrypt_bytes(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Result<EncryptedEnvelope, CryptoError> {
    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: Standard CNG AES provider open/close.
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_AES_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .is_err()
    {
        return Err(CryptoError::Platform);
    }
    let _alg_guard = AlgGuard(alg);

    // SAFETY: `BCRYPT_CHAIN_MODE_GCM` is a static null-terminated UTF-16 constant.
    let mode_bytes = bytemuck_utf16(unsafe { BCRYPT_CHAIN_MODE_GCM.as_wide() });
    // SAFETY: Valid UTF-16 null-terminated mode string buffer.
    if unsafe { BCryptSetProperty(alg.into(), BCRYPT_CHAINING_MODE, &mode_bytes, 0) }.is_err() {
        return Err(CryptoError::Platform);
    }

    let mut kh = BCRYPT_KEY_HANDLE::default();
    // SAFETY: Creates symmetric AES-256 key handle released by `KeyGuard`.
    if unsafe { BCryptGenerateSymmetricKey(alg, &mut kh, None, key, 0) }.is_err() {
        return Err(CryptoError::Platform);
    }
    let _key_guard = KeyGuard(kh);

    let mut nonce = [0u8; NONCE_LEN];
    random_bytes(&mut nonce)?;
    let mut tag = [0u8; TAG_LEN];
    let mut ct = vec![0u8; plaintext.len()];
    let mut written = 0u32;

    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: nonce.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        ..Default::default()
    };

    // SAFETY: All pointers in `info` and buffers remain alive for the synchronous call.
    let st = unsafe {
        BCryptEncrypt(
            kh,
            Some(plaintext),
            Some(ptr::from_mut(&mut info).cast()),
            None,
            Some(&mut ct),
            &mut written,
            BCRYPT_FLAGS(0),
        )
    };
    if st.is_err() {
        return Err(CryptoError::Platform);
    }
    ct.truncate(written as usize);

    Ok(EncryptedEnvelope {
        v: 1,
        nonce_hex: hex_encode(&nonce),
        ct_hex: hex_encode(&ct),
        tag_hex: hex_encode(&tag),
    })
}

/// Decrypts and authenticates an [`EncryptedEnvelope`] using `AES-256-GCM`.
pub(super) fn decrypt_bytes(key: &[u8; KEY_LEN], env: &EncryptedEnvelope) -> Result<Vec<u8>, CryptoError> {
    let mut nonce = hex_decode(&env.nonce_hex).ok_or(CryptoError::Format)?;
    let ct = hex_decode(&env.ct_hex).ok_or(CryptoError::Format)?;
    let mut tag = hex_decode(&env.tag_hex).ok_or(CryptoError::Format)?;
    if nonce.len() != NONCE_LEN || tag.len() != TAG_LEN {
        return Err(CryptoError::Format);
    }

    let mut alg = BCRYPT_ALG_HANDLE::default();
    // SAFETY: Standard CNG AES provider open/close.
    if unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_AES_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .is_err()
    {
        return Err(CryptoError::Platform);
    }
    let _alg_guard = AlgGuard(alg);

    // SAFETY: `BCRYPT_CHAIN_MODE_GCM` is a static null-terminated UTF-16 constant.
    let mode_bytes = bytemuck_utf16(unsafe { BCRYPT_CHAIN_MODE_GCM.as_wide() });
    // SAFETY: Valid UTF-16 null-terminated mode string buffer.
    if unsafe { BCryptSetProperty(alg.into(), BCRYPT_CHAINING_MODE, &mode_bytes, 0) }.is_err() {
        return Err(CryptoError::Platform);
    }

    let mut kh = BCRYPT_KEY_HANDLE::default();
    // SAFETY: Creates symmetric AES-256 key handle released by `KeyGuard`.
    if unsafe { BCryptGenerateSymmetricKey(alg, &mut kh, None, key, 0) }.is_err() {
        return Err(CryptoError::Platform);
    }
    let _key_guard = KeyGuard(kh);

    let mut plain = vec![0u8; ct.len()];
    let mut written = 0u32;
    let mut info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: std::mem::size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: nonce.len() as u32,
        pbTag: tag.as_mut_ptr(),
        cbTag: tag.len() as u32,
        ..Default::default()
    };

    // SAFETY: All pointers in `info` and buffers remain alive for the synchronous call.
    let st = unsafe {
        BCryptDecrypt(
            kh,
            Some(&ct),
            Some(ptr::from_mut(&mut info).cast()),
            None,
            Some(&mut plain),
            &mut written,
            BCRYPT_FLAGS(0),
        )
    };
    if st.is_err() {
        return Err(CryptoError::WrongPassword);
    }
    plain.truncate(written as usize);
    Ok(plain)
}

pub(super) fn encode_envelope(env: &EncryptedEnvelope) -> String {
    let json = serde_json::json!({
        "v": env.v,
        "nonce_hex": env.nonce_hex,
        "ct_hex": env.ct_hex,
        "tag_hex": env.tag_hex,
    })
    .to_string();
    format!("{ENVELOPE_PREFIX}{json}")
}

pub(super) fn decode_envelope(raw: &str) -> Option<EncryptedEnvelope> {
    let json = raw.strip_prefix(ENVELOPE_PREFIX)?;
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(EncryptedEnvelope {
        v: v.get("v")?.as_u64()? as u8,
        nonce_hex: v.get("nonce_hex")?.as_str()?.to_string(),
        ct_hex: v.get("ct_hex")?.as_str()?.to_string(),
        tag_hex: v.get("tag_hex")?.as_str()?.to_string(),
    })
}

fn bytemuck_utf16(slice: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity((slice.len() + 1) * 2);
    for &u in slice {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let b = hex.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crypto_round_trip_wrong_password_fails_and_vault_verifies() {
        let (vault, key) = create_vault("correct horse battery", "test".into()).unwrap();
        let unlocked = unlock_vault(&vault, "correct horse battery").unwrap();
        assert_eq!(unlocked, key);
        assert_eq!(unlock_vault(&vault, "wrong password"), Err(CryptoError::WrongPassword));

        let secret = b"{\"blocks\":[{\"text\":\"Private note\"}]}";
        let env = encrypt_bytes(&key, secret).unwrap();
        let packed = encode_envelope(&env);
        assert!(packed.starts_with(ENVELOPE_PREFIX));
        let parsed = decode_envelope(&packed).unwrap();
        assert_eq!(decrypt_bytes(&key, &parsed).unwrap(), secret);

        let wrong_key = derive_key("other", &[1u8; SALT_LEN]).unwrap();
        assert_eq!(decrypt_bytes(&wrong_key, &parsed), Err(CryptoError::WrongPassword));
    }
}
