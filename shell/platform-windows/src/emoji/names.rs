//! The official name of a character, which Windows' own Unicode library knows. The library is only
//! loaded once a name is asked for.

use std::ffi::c_char;
use std::sync::OnceLock;

use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{s, w};

/// ICU's `u_charName`: writes a character's name, and returns how long it is.
type CharName = unsafe extern "C" fn(i32, i32, *mut c_char, i32, *mut i32) -> i32;

fn char_name() -> Option<CharName> {
    static FOUND: OnceLock<Option<CharName>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: Windows' own library, from its own folder, and left loaded.
        let icu =
            unsafe { LoadLibraryExW(w!("icuuc.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        // SAFETY: The signature is the one ICU documents for this name.
        unsafe {
            GetProcAddress(icu, s!("u_charName"))
                .map(|found| std::mem::transmute::<_, CharName>(found))
        }
    })
}

/// "BLACK SCISSORS", say: in English in every language, as Unicode has it.
pub(crate) fn official_name(ch: char) -> Option<String> {
    let mut name = [0u8; 128];
    let mut error = 0i32;
    // SAFETY: The buffer is as long as it is said to be, and the error is a local.
    let long = unsafe {
        char_name()?(
            ch as i32,
            0,
            name.as_mut_ptr().cast(),
            name.len() as i32,
            &raw mut error,
        )
    };
    let long = usize::try_from(long)
        .ok()
        .filter(|&long| error <= 0 && long > 0)?;
    Some(String::from_utf8_lossy(name.get(..long)?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::official_name;

    #[test]
    fn every_symbol_has_its_official_name() {
        assert_eq!(official_name('\u{2702}').as_deref(), Some("BLACK SCISSORS"));
        for text in shell_core::emoji_symbols().iter().flatten() {
            let first = text.chars().next().unwrap();
            assert!(official_name(first).is_some(), "{first:?}");
        }
        assert_eq!(official_name('\u{E123}'), None);
    }
}
