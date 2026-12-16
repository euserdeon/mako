//! Reads the signed-in Windows user's display name, account subtitle (Microsoft account email
//! when present), and profile picture once at Settings startup (zero polling, 0% idle cost).

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use shell_core::IconBitmap;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::Security::{
    GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    REG_SZ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{Interface, PCWSTR, PWSTR, w};

use crate::tracker::to_wide_null;

/// Target square pixel resolution for the decoded sidebar avatar (crisp up to 200% DPI).
const AVATAR_DECODE_PX: u32 = 96;

/// Signed-in Windows user metadata shown in the Settings sidebar header.
#[derive(Clone, Default)]
pub(crate) struct UserProfileView {
    /// Display name (e.g. `"Daniel Senzaki"` or `"Daniel"`). Empty falls back to `"Mako"`.
    pub name: String,
    /// Optional account email; when `None`, Settings renders the localized `local_account` label.
    pub email: Option<String>,
    /// Center-cropped square premultiplied BGRA account photo, if available on disk.
    pub avatar: Option<IconBitmap>,
}

impl UserProfileView {
    /// Single uppercase monogram initial used when no account picture is present.
    pub fn initial(&self) -> String {
        self.name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "M".to_string())
    }
}

/// Queries the current Windows user's name, Microsoft account email (if any), and profile photo.
pub(crate) fn load_windows_user_profile() -> UserProfileView {
    let (msa_name, msa_email) = read_identity_crl_profile();
    let username = std::env::var("USERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let name = msa_name
        .or(username)
        .unwrap_or_else(|| "Mako".to_string());

    let avatar = find_user_avatar_path()
        .and_then(|path| decode_square_avatar_wic(&path, AVATAR_DECODE_PX));

    UserProfileView {
        name,
        email: msa_email,
        avatar,
    }
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key was opened by `RegOpenKeyExW` and is owned exclusively here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Token handle opened by `OpenProcessToken` and owned exclusively here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

fn read_reg_sz(key: HKEY, value_name: &str) -> Option<String> {
    let wide_name = to_wide_null(value_name);
    let mut reg_type = REG_SZ;
    let mut byte_len: u32 = 0;
    // SAFETY: Queries size of a registry string value without writing past buffer.
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&raw mut reg_type),
            None,
            Some(&raw mut byte_len),
        )
    };
    if status.is_err() || !(2..=2048).contains(&byte_len) {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut actual_len = (buf.len() * 2) as u32;
    // SAFETY: `buf` is sized for `actual_len` bytes.
    if unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&raw mut reg_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&raw mut actual_len),
        )
    }
    .is_err()
    {
        return None;
    }
    let words = (actual_len as usize / 2).min(buf.len());
    let end = buf[..words].iter().position(|&c| c == 0).unwrap_or(words);
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Reads the Microsoft Account display name and email from `HKCU\Software\Microsoft\IdentityCRL\UserExtendedProperties`.
fn read_identity_crl_profile() -> (Option<String>, Option<String>) {
    let mut root_raw = HKEY::default();
    // SAFETY: Read-only registry open on current user's IdentityCRL cache.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\IdentityCRL\UserExtendedProperties"),
            Some(0),
            KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
            &mut root_raw,
        )
    }
    .is_err()
    {
        return (None, None);
    }
    let root = OwnedRegKey(root_raw);

    let mut sub_buf = [0u16; 256];
    let mut sub_len = sub_buf.len() as u32;
    // SAFETY: Enumerates first subkey name into `sub_buf`.
    if unsafe {
        RegEnumKeyExW(
            root.0,
            0,
            Some(PWSTR(sub_buf.as_mut_ptr())),
            &mut sub_len,
            None,
            None,
            None,
            None,
        )
    }
    .is_err()
        || sub_len == 0
    {
        return (None, None);
    }
    let email = String::from_utf16_lossy(&sub_buf[..sub_len as usize])
        .trim()
        .to_string();
    let email_opt = (!email.is_empty() && email.contains('@')).then_some(email.clone());

    let sub_wide = to_wide_null(&email);
    let mut user_raw = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            root.0,
            PCWSTR(sub_wide.as_ptr()),
            Some(0),
            KEY_QUERY_VALUE,
            &mut user_raw,
        )
    }
    .is_err()
    {
        return (None, email_opt);
    }
    let user_key = OwnedRegKey(user_raw);

    let full_name = read_reg_sz(user_key.0, "DisplayName").or_else(|| {
        let first = read_reg_sz(user_key.0, "FirstName");
        let last = read_reg_sz(user_key.0, "LastName");
        match (first, last) {
            (Some(f), Some(l)) => Some(format!("{f} {l}")),
            (Some(f), None) => Some(f),
            (None, Some(l)) => Some(l),
            (None, None) => None,
        }
    });
    (full_name, email_opt)
}

/// Formats a binary Windows `SID` into canonical `S-1-<authority>-<sub0>-...` string form.
fn format_sid(authority: [u8; 6], sub_authorities: &[u32]) -> String {
    let auth_val: u64 = ((authority[0] as u64) << 40)
        | ((authority[1] as u64) << 32)
        | ((authority[2] as u64) << 24)
        | ((authority[3] as u64) << 16)
        | ((authority[4] as u64) << 8)
        | (authority[5] as u64);
    let mut out = format!("S-1-{auth_val}");
    for sub in sub_authorities {
        out.push('-');
        out.push_str(&sub.to_string());
    }
    out
}

/// Queries the current process user's Windows SID string (e.g. `S-1-5-21-...-1001`).
pub(crate) fn current_user_sid_string() -> Option<String> {
    let mut raw_token = HANDLE::default();
    // SAFETY: Opens read-only query token for the current process.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }.ok()?;
    let token = OwnedHandle(raw_token);

    let mut needed = 0u32;
    // SAFETY: Queries required byte size for `TokenUser`.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut needed) };
    if needed < std::mem::size_of::<TOKEN_USER>() as u32 || needed > 4096 {
        return None;
    }
    let mut buf = vec![0u8; needed as usize];
    // SAFETY: `buf` is allocated with `needed` bytes for `TOKEN_USER`.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        )
    }
    .ok()?;

    // SAFETY: Buffer starts with a valid `TOKEN_USER` populated by `GetTokenInformation`.
    let sid: PSID = unsafe { (*(buf.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    if sid.is_invalid() {
        return None;
    }
    // SAFETY: Read-only SID component queries on the valid `PSID` backed by `buf`.
    unsafe {
        let auth_ptr = GetSidIdentifierAuthority(sid);
        let count_ptr = GetSidSubAuthorityCount(sid);
        if auth_ptr.is_null() || count_ptr.is_null() {
            return None;
        }
        let count = (*count_ptr) as u32;
        let mut subs = Vec::with_capacity(count as usize);
        for i in 0..count {
            let sub_ptr = GetSidSubAuthority(sid, i);
            if sub_ptr.is_null() {
                return None;
            }
            subs.push(*sub_ptr);
        }
        Some(format_sid((*auth_ptr).Value, &subs))
    }
}

/// Finds the best available Windows user account picture file on disk.
fn find_user_avatar_path() -> Option<PathBuf> {
    // 1. Official Windows 10/11 AccountPicture registry map for the current user's SID.
    if let Some(sid) = current_user_sid_string() {
        let subkey = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users\{sid}");
        let wide_sub = to_wide_null(&subkey);
        let mut hkey_raw = HKEY::default();
        // SAFETY: Read-only registry lookup of the user's cached account picture JPEG paths.
        if unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(wide_sub.as_ptr()),
                Some(0),
                KEY_QUERY_VALUE,
                &mut hkey_raw,
            )
        }
        .is_ok()
        {
            let key = OwnedRegKey(hkey_raw);
            // Windows registry value names are case-insensitive (`Image192`, `Image240`, ...).
            for px in [192u32, 240, 448, 200, 96, 1080, 64, 40] {
                let val_name = format!("image{px}");
                if let Some(path_str) = read_reg_sz(key.0, &val_name) {
                    let p = PathBuf::from(path_str);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }

    // 2. User-scoped AccountPictures folder (plain image files).
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join(r"Microsoft\Windows\AccountPictures");
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| {
                            matches!(
                                e.to_ascii_lowercase().as_str(),
                                "jpg" | "jpeg" | "png" | "bmp"
                            )
                        })
                {
                    return Some(p);
                }
            }
        }
    }

    // 3. Default Windows account picture in ProgramData.
    if let Some(pd) = std::env::var_os("ProgramData") {
        let base = PathBuf::from(pd).join(r"Microsoft\User Account Pictures");
        for name in ["user-192.png", "user.png", "user.bmp"] {
            let p = base.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    None
}

/// Decodes `path` via WIC, center-crops it to a square, and scales it to `target_px x target_px`
/// premultiplied BGRA (`IconBitmap`).
fn decode_square_avatar_wic(path: &Path, target_px: u32) -> Option<IconBitmap> {
    let target_px = target_px.clamp(32, 256);
    // SAFETY: Standard per-thread COM STA initialization balanced by drop guard.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = hr.is_ok();
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return None;
    }
    struct UninitGuard(bool);
    impl Drop for UninitGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balances successful `CoInitializeEx`.
                unsafe { CoUninitialize() };
            }
        }
    }
    let _guard = UninitGuard(should_uninit);

    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: Standard read-only WIC decode -> center clip -> Fant scale -> 32bppPBGRA copy.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut src_w, mut src_h) = (0u32, 0u32);
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }

        let side = src_w.min(src_h);
        let clip_x = ((src_w - side) / 2) as i32;
        let clip_y = ((src_h - side) / 2) as i32;
        let clipper = factory.CreateBitmapClipper().ok()?;
        let clip_rect = WICRect {
            X: clip_x,
            Y: clip_y,
            Width: side as i32,
            Height: side as i32,
        };
        let frame_src: IWICBitmapSource = frame.cast().ok()?;
        clipper.Initialize(&frame_src, &clip_rect).ok()?;

        let scaler = factory.CreateBitmapScaler().ok()?;
        let clip_src: IWICBitmapSource = clipper.cast().ok()?;
        scaler
            .Initialize(
                &clip_src,
                target_px,
                target_px,
                WICBitmapInterpolationModeFant,
            )
            .ok()?;

        let converter = factory.CreateFormatConverter().ok()?;
        let scaled_src: IWICBitmapSource = scaler.cast().ok()?;
        converter
            .Initialize(
                &scaled_src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = target_px * 4;
        let mut bytes = vec![0u8; (stride * target_px) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut bytes).ok()?;
        let pixels: Vec<u32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        Some(IconBitmap::new(target_px, target_px, pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_binary_windows_sid_canonically() {
        let sid = format_sid([0, 0, 0, 0, 0, 5], &[21, 123456, 789012, 345678, 1001]);
        assert_eq!(sid, "S-1-5-21-123456-789012-345678-1001");
    }

    #[test]
    fn user_profile_initial_uses_first_alphanumeric_character() {
        let p = UserProfileView {
            name: "daniel senzaki".to_string(),
            email: None,
            avatar: None,
        };
        assert_eq!(p.initial(), "D");
        assert_eq!(UserProfileView::default().initial(), "M");
    }
}
