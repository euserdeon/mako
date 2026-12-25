//! What a picture's menu does with the picture itself: looks it up with Google Lens, or puts it
//! on the desktop.
//!
//! Both want its bytes. They come from the page, which already has them (`Web::read_picture`), so
//! that a picture no address reaches from outside (a `data:` or `blob:` one, or one behind a
//! login) works as any other. Lens gets them only when its item is chosen.

use std::path::{Path, PathBuf};

use serde_json::Value;
use shell_core::sonari::encode_query;

use super::together::Order;
use super::web::Post;
use super::{SonariApp, data_dir};
use crate::app_window::MakoAppWindow;

/// The largest picture read, in bytes.
pub(super) const MOST: usize = 64 << 20;
/// The largest picture Lens takes, in bytes.
const LENS_MOST: usize = 20 << 20;
const LENS_UPLOAD: &str = "https://lens.google.com/v3/upload?ep=ccm&s=&st=";
const LENS_ADDRESS: &str = "https://lens.google.com/uploadbyurl?url=";
/// Between the parts of what is sent to Lens.
const BOUNDARY: &str = "----SonariPicture7d1f0c5b2a";
/// What the desktop's picture is called, before when it was put there.
const BACKGROUND: &str = "sonari-background-";

/// A picture as its file has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Picture {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// What a picture was read for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Want {
    Lens,
    Background,
}

pub(super) fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let six = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        held = held << 6 | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn unpercent(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut n = 0;
    while n < raw.len() {
        let code = (raw[n] == b'%')
            .then(|| raw.get(n + 1..n + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(byte) => {
                out.push(byte);
                n += 3;
            }
            None => {
                out.push(raw[n]);
                n += 1;
            }
        }
    }
    out
}

/// The picture a `data:` address carries.
pub(super) fn from_data(url: &str) -> Option<Picture> {
    let rest = url.get(..5).filter(|s| s.eq_ignore_ascii_case("data:")).map(|_| &url[5..])?;
    let (head, body) = rest.split_once(',')?;
    let mime = head.split(';').next().unwrap_or_default().to_ascii_lowercase();
    let plain = unpercent(body);
    let bytes = if head.to_ascii_lowercase().ends_with(";base64") {
        unbase64(std::str::from_utf8(&plain).ok()?)?
    } else {
        plain
    };
    (!bytes.is_empty()).then_some(Picture { bytes, mime })
}

/// The frame of a page that has `source`, and its kind, in DevTools' `Page.getResourceTree`: the
/// page's own frame when none says it has it.
pub(super) fn find(tree: &str, source: &str) -> Option<(String, String)> {
    fn look(node: &Value, source: &str) -> Option<(String, String)> {
        let has = node.get("resources").and_then(Value::as_array).and_then(|list| {
            list.iter().find(|r| r.get("url").and_then(Value::as_str) == Some(source))
        });
        let frame = node.get("frame")?;
        // A picture opened on its own is the frame itself.
        let itself = frame.get("url").and_then(Value::as_str) == Some(source);
        if let Some(mime) = has.or(itself.then_some(frame)).map(|r| r.get("mimeType").and_then(Value::as_str).unwrap_or_default()) {
            return Some((frame.get("id")?.as_str()?.to_string(), mime.to_string()));
        }
        node.get("childFrames")?.as_array()?.iter().find_map(|child| look(child, source))
    }
    let source = source.split('#').next().unwrap_or(source);
    let tree: Value = serde_json::from_str(tree).ok()?;
    let top = tree.get("frameTree")?;
    look(top, source).or_else(|| Some((top.get("frame")?.get("id")?.as_str()?.to_string(), String::new())))
}

/// A picture's kind, by how its file begins; else what was `said`.
pub(super) fn kind_of(bytes: &[u8], said: &str) -> String {
    let kind = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'B', b'M', ..] => "image/bmp",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', ..] => "image/avif",
        _ => said,
    };
    kind.to_string()
}

/// The stream in DevTools' answer to `Network.loadNetworkResource`, when it got the picture.
pub(super) fn stream(answer: &str) -> Option<String> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let resource = v.get("resource")?;
    let status = resource.get("httpStatusCode").and_then(Value::as_u64).unwrap_or(200);
    (resource.get("success")?.as_bool()? && (200..300).contains(&status))
        .then(|| resource.get("stream")?.as_str().map(str::to_string))
        .flatten()
}

/// The bytes in DevTools' answer to `IO.read`, and whether they are the last.
pub(super) fn part(answer: &str) -> Option<(Vec<u8>, bool)> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let text = v.get("data")?.as_str()?;
    let bytes = if v.pointer("/base64Encoded").and_then(Value::as_bool).unwrap_or(false) { unbase64(text)? } else { text.as_bytes().to_vec() };
    Some((bytes, v.get("eof").and_then(Value::as_bool).unwrap_or(true)))
}

/// The bytes in DevTools' answer to `Page.getResourceContent`.
pub(super) fn content(answer: &str) -> Option<Vec<u8>> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let text = v.get("content")?.as_str()?;
    let bytes = if v.pointer("/base64Encoded").and_then(Value::as_bool).unwrap_or(false) {
        unbase64(text)?
    } else {
        text.as_bytes().to_vec()
    };
    (!bytes.is_empty()).then_some(bytes)
}

/// What is sent to Google Lens to look `picture` up, as its own page sends it.
fn lens_upload(picture: &Picture, now_ms: u128) -> Post {
    let mime = if picture.mime.starts_with("image/") { picture.mime.as_str() } else { "image/png" };
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"encoded_image\"; filename=\"image.{}\"\r\nContent-Type: {mime}\r\n\r\n",
        extension(mime)
    )
    .into_bytes();
    body.extend_from_slice(&picture.bytes);
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    Post {
        url: format!("{LENS_UPLOAD}{now_ms}"),
        kind: format!("multipart/form-data; boundary={BOUNDARY}"),
        body,
    }
}

/// A picture file's extension for its kind.
fn extension(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

/// Writes `picture` where Windows can keep it as the desktop's: as it is when Windows takes its
/// kind, else as a PNG. The one put there before goes.
fn keep_background(dir: &Path, picture: &Picture, now: i64) -> Option<PathBuf> {
    let kind = extension(&picture.mime);
    let (bytes, kind) = match kind {
        "jpg" | "bmp" => (picture.bytes.clone(), kind),
        _ => (super::image::to_png(&picture.bytes)?, "png"),
    };
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("{BACKGROUND}{now}.{kind}"));
    std::fs::write(&path, bytes).ok()?;
    for old in std::fs::read_dir(dir).ok()?.flatten() {
        let ours = old.file_name().to_string_lossy().starts_with(BACKGROUND);
        if ours && old.path() != path {
            let _ = std::fs::remove_file(old.path());
        }
    }
    Some(path)
}

impl SonariApp {
    /// Reads the picture at `source` out of the tab in front, for `want`.
    pub(super) fn use_picture(&mut self, source: &str, want: Want) {
        if let Some(id) = self.tabs.active_id() {
            self.web.read_picture(id, source, want);
        }
    }

    /// The picture asked for came (or could not be read).
    pub(super) fn picture_read(&mut self, window: &mut MakoAppWindow, source: &str, want: Want, picture: Option<Picture>) {
        match (want, picture) {
            (Want::Lens, Some(picture)) if picture.bytes.len() <= LENS_MOST => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let post = lens_upload(&picture, now);
                if self.is_app() {
                    self.shared.order(Order::Show { profile: self.profile.clone(), url: post.url.clone(), post: Some(Box::new(post)) });
                    return;
                }
                let id = self.open_tab(window, &post.url.clone(), true);
                self.web.send_first(id, post);
                self.after_switch(window);
            }
            // One the page would not give, out of a frame of another site: Lens fetches it.
            (Want::Lens, _) if source.starts_with("http") => {
                self.open_tab(window, &format!("{LENS_ADDRESS}{}", encode_query(source)), true);
                self.after_switch(window);
            }
            (Want::Background, Some(picture)) => {
                let now = super::now_secs();
                // Windows tells every program of the new picture: not on the window's thread.
                let _ = std::thread::Builder::new().name("sonari-background".into()).spawn(move || {
                    let _com = crate::wallpaper::ComApartmentGuard::init();
                    if let Some(path) = keep_background(&data_dir(), &picture, now) {
                        let _ = crate::wallpaper::apply_desktop_wallpaper(&path);
                    }
                });
            }
            _ => self.say(self.strings().picture_failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_address_carries_its_picture() {
        let got = from_data("data:image/png;base64,iVBORw0KGgo=").unwrap();
        assert_eq!(got.mime, "image/png");
        assert_eq!(got.bytes, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let svg = from_data("data:image/svg+xml,%3Csvg%20a='1'/%3E").unwrap();
        assert_eq!(svg.bytes, b"<svg a='1'/>");
        assert!(from_data("https://a.com/p.png").is_none());
        assert!(from_data("data:image/png;base64,").is_none(), "nothing in it");
        assert!(from_data("ação").is_none(), "no cut inside a letter");
    }

    #[test]
    fn a_picture_is_found_in_the_frame_that_has_it() {
        let tree = r#"{"frameTree":{"frame":{"id":"A","url":"https://a.com/"},"resources":[
            {"url":"https://a.com/x.css","mimeType":"text/css"}],
            "childFrames":[{"frame":{"id":"B","url":"https://a.com/in"},"resources":[
                {"url":"https://i.com/p.jpg","mimeType":"image/jpeg"}]}]}}"#;
        assert_eq!(find(tree, "https://i.com/p.jpg"), Some(("B".into(), "image/jpeg".into())));
        assert_eq!(find(tree, "https://i.com/p.jpg#top"), Some(("B".into(), "image/jpeg".into())));
        assert_eq!(find(tree, "https://i.com/other.jpg"), Some(("A".into(), String::new())), "asked of the page itself");
        assert_eq!(find("", "https://i.com/p.jpg"), None, "the page is gone");
        let alone = r#"{"frameTree":{"frame":{"id":"A","url":"https://i.com/p.webp","mimeType":"image/webp"},"resources":[]}}"#;
        assert_eq!(find(alone, "https://i.com/p.webp"), Some(("A".into(), "image/webp".into())));
    }

    #[test]
    fn what_devtools_hands_over_is_read_either_way() {
        assert_eq!(content(r#"{"content":"/9g=","base64Encoded":true}"#), Some(vec![0xFF, 0xD8]));
        assert_eq!(content(r#"{"content":"<svg/>","base64Encoded":false}"#), Some(b"<svg/>".to_vec()));
        assert_eq!(content(""), None);
    }

    #[test]
    fn a_picture_got_again_comes_in_parts_and_says_its_own_kind() {
        assert_eq!(stream(r#"{"resource":{"success":true,"httpStatusCode":200,"stream":"7"}}"#).as_deref(), Some("7"));
        assert_eq!(stream(r#"{"resource":{"success":true,"httpStatusCode":404,"stream":"7"}}"#), None);
        assert_eq!(stream(r#"{"resource":{"success":false,"netError":-3}}"#), None);
        assert_eq!(part(r#"{"base64Encoded":true,"data":"/9j/","eof":false}"#), Some((vec![0xFF, 0xD8, 0xFF], false)));
        assert_eq!(part(r#"{"data":"","eof":true}"#), Some((Vec::new(), true)));
        assert_eq!(kind_of(&[0xFF, 0xD8, 0xFF, 0xE0], "text/plain"), "image/jpeg");
        assert_eq!(kind_of(b"RIFF1234WEBPVP8 ", ""), "image/webp");
        assert_eq!(kind_of(b"<svg/>", "image/svg+xml"), "image/svg+xml");
    }

    #[test]
    fn lens_gets_the_picture_as_one_file_of_a_form() {
        let post = lens_upload(&Picture { bytes: vec![1, 2, 3], mime: "image/jpeg".into() }, 42);
        assert!(post.url.ends_with("&st=42"));
        assert!(post.kind.ends_with(BOUNDARY));
        let start = format!("--{BOUNDARY}\r\n");
        let end = format!("\r\n--{BOUNDARY}--\r\n");
        assert!(post.body.starts_with(start.as_bytes()) && post.body.ends_with(end.as_bytes()));
        let head = String::from_utf8_lossy(&post.body[..post.body.len() - end.len() - 3]).into_owned();
        assert!(head.contains("name=\"encoded_image\"; filename=\"image.jpg\"") && head.ends_with("\r\n\r\n"), "{head}");
    }

    #[test]
    fn the_desktops_picture_is_kept_and_the_one_before_goes() {
        let dir = std::env::temp_dir().join(format!("sonari-background-test-{}", std::process::id()));
        let picture = Picture { bytes: vec![0xFF, 0xD8, 0xFF], mime: "image/jpeg".into() };
        let first = keep_background(&dir, &picture, 1).unwrap();
        let second = keep_background(&dir, &picture, 2).unwrap();
        assert!(!first.exists() && second.exists());
        assert_eq!(second.extension().unwrap(), "jpg");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
