//! One small text from the internet, over HTTPS alone. Waits for it: never on a thread that draws.

use std::ffi::c_void;
use std::time::Duration;

use windows::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DECOMPRESSION,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_RETRY_AFTER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

/// What programs say they are. No name, no version of Windows, nothing of the user's.
const AGENT: PCWSTR = w!("lyrics-client/1.0");
/// Both ways of packing that Windows undoes by itself (`winhttp.h` has the name, not its crate).
const WINHTTP_DECOMPRESSION_FLAG_ALL: u32 = 3;
/// More than that is not what was asked for.
const MOST: usize = 4 << 20;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Text(String),
    /// The server has no such thing, or cannot say.
    Nothing,
    /// It is not to be asked again before then.
    Later(Duration),
    /// No connection, or it broke.
    Unreachable,
}

struct Handle(*mut c_void);

impl Handle {
    fn of(handle: *mut c_void) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Opened with it.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub(crate) fn get(host: &str, path: &str) -> Answer {
    ask(host, path, MOST).map_or(Answer::Unreachable, |answer| match answer {
        Raw::Body(bytes) => String::from_utf8(bytes).map_or(Answer::Nothing, Answer::Text),
        Raw::Nothing => Answer::Nothing,
        Raw::Later(wait) => Answer::Later(wait),
    })
}

/// A whole file over HTTPS, following redirects, when it is no larger than `most` bytes. Waits
/// for it, as [`get`] does.
pub(crate) fn download(host: &str, path: &str, most: usize) -> Option<Vec<u8>> {
    match ask(host, path, most)? {
        Raw::Body(bytes) => Some(bytes),
        _ => None,
    }
}

enum Raw {
    Body(Vec<u8>),
    Nothing,
    Later(Duration),
}

fn ask(host: &str, path: &str, most: usize) -> Option<Raw> {
    // SAFETY: Each handle is closed with its `Handle`, the last opened first; the buffers outlive
    // the calls that fill them.
    unsafe {
        let proxy = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let session = Handle::of(WinHttpOpen(AGENT, proxy, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 12000).ok()?;
        // Packed it is a tenth of the size; without, it only takes longer.
        let packed = WINHTTP_DECOMPRESSION_FLAG_ALL.to_ne_bytes();
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_DECOMPRESSION, Some(&packed));
        let port = INTERNET_DEFAULT_HTTPS_PORT;
        let server = Handle::of(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let request = Handle::of(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let number = |what: u32| {
            let (mut value, mut size) = (0u32, size_of::<u32>() as u32);
            let into = Some((&raw mut value).cast());
            let what = what | WINHTTP_QUERY_FLAG_NUMBER;
            WinHttpQueryHeaders(request.0, what, PCWSTR::null(), into, &mut size, std::ptr::null_mut())
                .ok()
                .map(|()| value)
        };
        match number(WINHTTP_QUERY_STATUS_CODE)? {
            200 => {}
            429 | 503 => {
                let seconds = number(WINHTTP_QUERY_RETRY_AFTER).unwrap_or(60).clamp(1, 3600);
                // And a little more, so that not everybody is back at once.
                return Some(Raw::Later(Duration::from_secs(u64::from(seconds) * 13 / 10 + 1)));
            }
            _ => return Some(Raw::Nothing),
        }
        let mut text = Vec::new();
        let mut part = vec![0u8; 32 << 10];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read).ok()?;
            if read == 0 {
                break;
            }
            text.extend_from_slice(&part[..read as usize]);
            if text.len() > most {
                return Some(Raw::Nothing);
            }
        }
        Some(Raw::Body(text))
    }
}

/// `text` as it can be after the `=` of an address.
pub(crate) fn escaped(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_a_name_ends_the_address_it_is_in() {
        assert_eq!(escaped("Name 2"), "Name%202");
        assert_eq!(escaped("a&b=c?#/%"), "a%26b%3Dc%3F%23%2F%25");
        assert_eq!(escaped("ção"), "%C3%A7%C3%A3o");
    }

    #[test]
    fn a_server_that_is_not_there_is_told_of() {
        assert_eq!(get("nowhere.invalid", "/"), Answer::Unreachable);
    }
}
