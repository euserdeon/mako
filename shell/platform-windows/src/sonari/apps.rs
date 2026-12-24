//! The programs Windows opens a site's links to apps with (`roblox-player:`, `zoommtg:`,
//! `steam:`): their name and the program itself, as Windows has them for the link's scheme.

use std::path::PathBuf;

use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW};
use windows::core::{HSTRING, PWSTR, w};

/// What Windows has for `scheme`'s links, `what` of it.
fn query(scheme: &str, what: ASSOCSTR) -> Option<String> {
    let assoc = HSTRING::from(scheme);
    let mut len = 0u32;
    // SAFETY: Asks only how long the answer is.
    let _ = unsafe { AssocQueryStringW(ASSOCF_NONE, what, &assoc, w!("open"), None, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: Fills `buf`, `len` characters long.
    unsafe { AssocQueryStringW(ASSOCF_NONE, what, &assoc, w!("open"), Some(PWSTR(buf.as_mut_ptr())), &mut len) }.ok().ok()?;
    let text = String::from_utf16_lossy(&buf);
    let text = text.trim_end_matches('\0').trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The scheme of `uri` (`roblox-player` of `roblox-player:1+launchmode:play`), in lower case.
pub(super) fn scheme_of(uri: &str) -> Option<String> {
    let (scheme, _) = uri.split_once(':')?;
    let ok = !scheme.is_empty()
        && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    ok.then(|| scheme.to_ascii_lowercase())
}

/// The name of the program that opens `scheme`'s links, as Windows shows it.
pub(super) fn name(scheme: &str) -> Option<String> {
    query(scheme, ASSOCSTR_FRIENDLYAPPNAME)
}

/// The program that opens `scheme`'s links.
pub(super) fn program(scheme: &str) -> Option<PathBuf> {
    query(scheme, ASSOCSTR_EXECUTABLE).map(PathBuf::from).filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What this PC has for some app links: `cargo test -p platform-windows --lib apps_on_this_pc -- --ignored --nocapture`
    #[test]
    #[ignore = "reads this PC's programs"]
    fn apps_on_this_pc() {
        for scheme in ["roblox-player", "steam", "zoommtg", "mailto"] {
            println!("{scheme}: {:?} {:?}", name(scheme), program(scheme));
        }
    }

    #[test]
    fn a_links_scheme_is_read_and_a_bad_one_is_not() {
        assert_eq!(scheme_of("roblox-player:1+launchmode:play").as_deref(), Some("roblox-player"));
        assert_eq!(scheme_of("ZoomMtg://zoom.us/join?x").as_deref(), Some("zoommtg"));
        assert_eq!(scheme_of("no scheme here"), None);
        assert_eq!(scheme_of(":empty"), None);
        assert_eq!(scheme_of("1abc:x"), None);
    }
}
