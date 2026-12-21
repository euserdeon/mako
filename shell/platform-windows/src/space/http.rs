//! Minimal, zero-dependency HTTPS GET client backed by WinHTTP (`Win32_Networking_WinHttp`).

use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::core::PCWSTR;

use crate::tracker::to_wide_null;

const USER_AGENT: &str = "MakoSpace/0.1 (Windows; Mako Desktop Shell)";
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct HttpResponse {
    pub status: u32,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub(super) enum HttpError {
    InvalidUrl,
    WinHttp,
    TooLarge,
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a valid WinHTTP HINTERNET handle owned by this guard.
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

struct ParsedUrl {
    https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

fn parse_url(url: &str) -> Option<ParsedUrl> {
    let trimmed = url.trim();
    let (https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }

    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => {
            if let Ok(port_num) = p.parse::<u16>() {
                (h, port_num)
            } else {
                (authority, if https { 443 } else { 80 })
            }
        }
        _ => (authority, if https { 443 } else { 80 }),
    };

    Some(ParsedUrl {
        https,
        host: host.to_string(),
        port,
        path_and_query: path_and_query.to_string(),
    })
}

/// Performs a blocking HTTP/HTTPS GET request and returns status + body bytes.
pub(super) fn http_get(url: &str) -> Result<HttpResponse, HttpError> {
    let parsed = parse_url(url).ok_or(HttpError::InvalidUrl)?;
    let ua_wide = to_wide_null(USER_AGENT);
    let host_wide = to_wide_null(&parsed.host);
    let path_wide = to_wide_null(&parsed.path_and_query);
    let verb_wide = to_wide_null("GET");
    let headers_wide = to_wide_null("Accept: application/json, image/*;q=0.9, */*;q=0.8\r\n");

    // SAFETY: All wide strings are NUL-terminated and live for the duration of the calls;
    // handles are wrapped in RAII `WinHttpHandle` guards so they are always closed.
    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua_wide.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err(HttpError::WinHttp);
        }
        let session = WinHttpHandle(session);
        let _ = WinHttpSetTimeouts(session.0, 8_000, 8_000, 10_000, 20_000);

        let connect = WinHttpConnect(session.0, PCWSTR(host_wide.as_ptr()), parsed.port, 0);
        if connect.is_null() {
            return Err(HttpError::WinHttp);
        }
        let connect = WinHttpHandle(connect);

        let flags = if parsed.https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let request = WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb_wide.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            return Err(HttpError::WinHttp);
        }
        let request = WinHttpHandle(request);

        WinHttpSendRequest(
            request.0,
            Some(&headers_wide[..headers_wide.len().saturating_sub(1)]),
            None,
            0,
            0,
            0,
        )
        .map_err(|_| HttpError::WinHttp)?;

        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|_| HttpError::WinHttp)?;

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut header_index: u32 = 0;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast::<c_void>()),
            &mut status_len,
            &mut header_index,
        )
        .map_err(|_| HttpError::WinHttp)?;

        let mut body = Vec::new();
        loop {
            let mut available: u32 = 0;
            WinHttpQueryDataAvailable(request.0, &mut available)
                .map_err(|_| HttpError::WinHttp)?;
            if available == 0 {
                break;
            }
            let chunk_len = available as usize;
            if body.len().saturating_add(chunk_len) > MAX_RESPONSE_BYTES {
                return Err(HttpError::TooLarge);
            }
            let start = body.len();
            body.resize(start + chunk_len, 0);
            let mut read: u32 = 0;
            WinHttpReadData(
                request.0,
                body[start..].as_mut_ptr().cast::<c_void>(),
                available,
                &mut read,
            )
            .map_err(|_| HttpError::WinHttp)?;
            body.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }

        Ok(HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_and_query_urls() {
        let u = parse_url(
            "https://ll.thespacedevs.com/2.3.0/launches/upcoming/?mode=detailed&limit=100",
        )
        .unwrap();
        assert!(u.https);
        assert_eq!(u.host, "ll.thespacedevs.com");
        assert_eq!(u.port, 443);
        assert_eq!(
            u.path_and_query,
            "/2.3.0/launches/upcoming/?mode=detailed&limit=100"
        );
    }
}
