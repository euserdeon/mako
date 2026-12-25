//! Chrome extensions, as Sonari reads them: their manifest, what they ask to do, the Chrome Web
//! Store's addresses and the `.crx` package around their files.

use serde_json::Value;

/// What an extension says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    /// What it asks to use (`tabs`, `cookies`…), without the sites.
    pub permissions: Vec<String>,
    /// The sites it asks to read and change, as match patterns.
    pub hosts: Vec<String>,
    /// The page its toolbar button opens.
    pub popup: Option<String>,
    pub options: Option<String>,
    /// The largest icon's file.
    pub icon: Option<String>,
    /// What its toolbar button is called, and that button's own icon, when they are others.
    pub title: Option<String>,
    pub button_icon: Option<String>,
    /// It has a worker, which may listen for clicks on the button.
    pub worker: bool,
    /// It may choose the browser's way out to the network, as a VPN's does.
    pub proxies: bool,
}

/// Reads `manifest.json`. `messages` is the `messages.json` of its default language, which names
/// given as `__MSG_key__` come from. None for what is not an extension's manifest.
pub fn parse_manifest(json: &str, messages: Option<&str>) -> Option<Manifest> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let version = root.get("manifest_version")?.as_u64()?;
    if !(2..=3).contains(&version) {
        return None;
    }
    let messages: Option<Value> = messages.and_then(|m| serde_json::from_str(m.trim_start_matches('\u{feff}')).ok());
    let said = |key: &str| {
        let raw = root.get(key).and_then(Value::as_str).unwrap_or_default();
        localized(raw, messages.as_ref())
    };
    let strings = |key: &str| -> Vec<String> {
        root.get(key)
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let is_site = |p: &String| p == "<all_urls>" || p.contains("://");
    let (mut hosts, permissions): (Vec<String>, Vec<String>) = strings("permissions").into_iter().partition(is_site);
    hosts.extend(strings("host_permissions"));
    // Content scripts read and change the pages they match, asked for or not.
    if let Some(scripts) = root.get("content_scripts").and_then(Value::as_array) {
        for script in scripts {
            let matches = script.get("matches").and_then(Value::as_array);
            hosts.extend(matches.into_iter().flatten().filter_map(Value::as_str).map(str::to_string));
        }
    }
    hosts.sort();
    hosts.dedup();
    let page = |path: Option<&Value>| path.and_then(Value::as_str).map(|p| p.trim_start_matches('/').to_string());
    let action = root.get("action").or_else(|| root.get("browser_action"));
    let options = page(root.get("options_page"))
        .or_else(|| page(root.get("options_ui").and_then(|o| o.get("page"))));
    let largest = |icons: Option<&Value>| {
        icons.and_then(Value::as_object).and_then(|icons| {
            icons
                .iter()
                .filter_map(|(size, path)| Some((size.parse::<u32>().ok()?, page(Some(path))?)))
                .max_by_key(|(size, _)| *size)
                .map(|(_, path)| path)
        })
    };
    let icon = largest(root.get("icons"));
    // One file for every size, or one for each.
    let button_icon = action.and_then(|a| a.get("default_icon")).and_then(|i| page(Some(i)).or_else(|| largest(Some(i))));
    let title = action
        .and_then(|a| a.get("default_title"))
        .and_then(Value::as_str)
        .map(|title| localized(title, messages.as_ref()))
        .filter(|title| !title.is_empty());
    let proxies = permissions.iter().chain(&strings("optional_permissions")).any(|p| p == "proxy");
    let name = said("name");
    (!name.is_empty()).then(|| Manifest {
        name,
        version: root.get("version").and_then(Value::as_str).unwrap_or_default().to_string(),
        description: said("description"),
        permissions,
        hosts,
        popup: page(action.and_then(|a| a.get("default_popup"))),
        options,
        icon,
        title,
        button_icon,
        worker: root.pointer("/background/service_worker").is_some(),
        proxies,
    })
}

/// The default language folder of a manifest, under `_locales`.
pub fn default_locale(json: &str) -> Option<String> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let locale = root.get("default_locale")?.as_str()?;
    // A folder's name, never a path.
    (!locale.is_empty() && locale.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .then(|| locale.to_string())
}

/// `__MSG_key__` from the messages (whose keys ignore case), else the text as it is.
fn localized(text: &str, messages: Option<&Value>) -> String {
    let Some(key) = text.strip_prefix("__MSG_").and_then(|t| t.strip_suffix("__")) else {
        return text.trim().to_string();
    };
    messages
        .and_then(Value::as_object)
        .and_then(|all| all.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
        .and_then(|(_, entry)| entry.get("message"))
        .and_then(Value::as_str)
        .map_or_else(String::new, |m| m.trim().to_string())
}

/// The extension a Chrome Web Store page is about, or the id itself when `address` is one.
pub fn store_id(address: &str) -> Option<String> {
    let is_id = |s: &str| s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b));
    let address = address.trim();
    if is_id(address) {
        return Some(address.to_string());
    }
    let rest = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"))
        .unwrap_or(address);
    let path = rest
        .strip_prefix("chromewebstore.google.com/detail/")
        .or_else(|| rest.strip_prefix("chrome.google.com/webstore/detail/"))?;
    let path = path.split(['?', '#']).next()?;
    path.split('/').rev().find(|part| is_id(part)).map(str::to_string)
}

/// Where the zip starts in a `.crx` (versions 2 and 3) or a plain `.zip`.
pub fn zip_offset(bytes: &[u8]) -> Option<usize> {
    if bytes.starts_with(b"PK") {
        return Some(0);
    }
    if !bytes.starts_with(b"Cr24") {
        return None;
    }
    let number = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
    let start = match number(4)? {
        2 => 16usize.checked_add(number(8)?)?.checked_add(number(12)?)?,
        3 => 12usize.checked_add(number(8)?)?,
        _ => return None,
    };
    bytes.get(start..)?.starts_with(b"PK").then_some(start)
}

/// A `.crx` version 3's signed id and the public keys of its signatures: the key whose SHA-256
/// starts with the id is the one that names the extension.
pub fn crx3_keys(bytes: &[u8]) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
    if !bytes.starts_with(b"Cr24") || bytes.get(4..8)? != 3u32.to_le_bytes() {
        return None;
    }
    let length = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    let header = bytes.get(12..12usize.checked_add(length)?)?;
    let mut keys = Vec::new();
    let mut id = None;
    for (field, value) in fields(header)? {
        match field {
            // sha256_with_rsa and sha256_with_ecdsa proofs, each with its public key.
            2 | 3 => keys.extend(fields(value)?.into_iter().filter(|(f, _)| *f == 1).map(|(_, v)| v.to_vec())),
            // signed_header_data, holding the id.
            10000 => id = fields(value)?.into_iter().find(|(f, _)| *f == 1).map(|(_, v)| v.to_vec()),
            _ => {}
        }
    }
    Some((id?, keys))
}

/// The length-delimited fields of a protobuf message: their numbers and bytes.
fn fields(mut bytes: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let varint = |bytes: &mut &[u8]| -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = bytes.split_first()?;
            *bytes = rest;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    };
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let tag = varint(&mut bytes)?;
        // Only length-delimited fields are in a `.crx` header.
        if tag & 7 != 2 {
            return None;
        }
        let length = usize::try_from(varint(&mut bytes)?).ok()?;
        let value = bytes.get(..length)?;
        bytes = &bytes[length..];
        out.push((tag >> 3, value));
    }
    Some(out)
}

/// An extension id (32 letters `a` to `p`) from the first 16 bytes of its key's hash.
pub fn id_from_hash(hash: &[u8]) -> String {
    hash.iter()
        .take(16)
        .flat_map(|b| [b >> 4, b & 15])
        .map(|n| char::from(b'a' + n))
        .collect()
}

pub fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(SET[(n >> shift) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The manifest with its `key`, which keeps the extension's id when it is loaded from a folder.
/// None when it already has one or is not a manifest.
pub fn manifest_with_key(json: &str, key: &str) -> Option<String> {
    let mut root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let object = root.as_object_mut()?;
    if object.contains_key("key") {
        return None;
    }
    object.insert("key".to_string(), Value::String(key.to_string()));
    serde_json::to_string_pretty(&root).ok()
}

/// What an extension's sites amount to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    Nothing,
    /// Every page on the web.
    Everything,
    /// These sites' names.
    Sites(Vec<String>),
}

pub fn reach(hosts: &[String]) -> Reach {
    let mut sites = Vec::new();
    for pattern in hosts {
        if pattern == "<all_urls>" {
            return Reach::Everything;
        }
        let Some((_, rest)) = pattern.split_once("://") else {
            continue;
        };
        let host = rest.split('/').next().unwrap_or_default().trim_start_matches("*.");
        if host == "*" {
            return Reach::Everything;
        }
        if !host.is_empty() && !sites.iter().any(|s| s == host) {
            sites.push(host.to_string());
        }
    }
    if sites.is_empty() { Reach::Nothing } else { Reach::Sites(sites) }
}

/// Orders version folders (`2.10.1_0` after `2.9_0`).
pub fn version_key(folder: &str) -> Vec<u64> {
    folder
        .split(['.', '_'])
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// The ids a browser's profile marks as its own parts (Chromium's component locations, 5 and
/// 10), from its `Preferences` or `Secure Preferences`: they are no extension of the user's.
pub fn built_in_ids(prefs_json: &str) -> Vec<String> {
    let Ok(root) = serde_json::from_str::<Value>(prefs_json.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let Some(settings) = root.pointer("/extensions/settings").and_then(Value::as_object) else {
        return Vec::new();
    };
    settings
        .iter()
        .filter(|(_, v)| matches!(v.get("location").and_then(Value::as_u64), Some(5 | 10)))
        .map(|(id, _)| id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browsers_own_parts_are_told_from_the_users_extensions() {
        let json = r#"{"extensions":{"settings":{
            "jmjflgjpcpepeafmmgdpfkogkghcpiha":{"location":10,"was_installed_by_default":true},
            "ghbmnnjooekpmoecnnnilnnbdlolhkhi":{"location":6,"was_installed_by_default":true},
            "iikmkjmpaadaobahmlepeloendndfphd":{"location":1},
            "mhjfbmdgcfjbbpaeojofohoefgiehjai":{"location":5}}}}"#;
        let mut ids = built_in_ids(json);
        ids.sort();
        assert_eq!(ids, ["jmjflgjpcpepeafmmgdpfkogkghcpiha", "mhjfbmdgcfjbbpaeojofohoefgiehjai"]);
        assert!(built_in_ids("not json").is_empty());
        assert!(built_in_ids("{}").is_empty());
    }

    #[test]
    fn a_manifest_is_read_with_its_names_in_its_language() {
        let json = r#"{"manifest_version":3,"name":"__MSG_appName__","version":"1.2","default_locale":"en",
            "description":"Blocks ads","permissions":["storage","tabs"],
            "host_permissions":["*://*.example.com/*"],
            "content_scripts":[{"matches":["https://news.site/*"],"js":["a.js"]}],
            "action":{"default_popup":"/popup.html"},"options_ui":{"page":"options.html"},
            "icons":{"16":"i16.png","128":"/img/i128.png"}}"#;
        let messages = r#"{"APPNAME":{"message":"Blocker"}}"#;
        let m = parse_manifest(json, Some(messages)).unwrap();
        assert_eq!(m.name, "Blocker");
        assert_eq!(m.permissions, ["storage", "tabs"]);
        assert_eq!(m.hosts, ["*://*.example.com/*", "https://news.site/*"]);
        assert_eq!(m.popup.as_deref(), Some("popup.html"));
        assert_eq!(m.options.as_deref(), Some("options.html"));
        assert_eq!(m.icon.as_deref(), Some("img/i128.png"));
        assert_eq!(default_locale(json).as_deref(), Some("en"));
        assert_eq!((m.title, m.button_icon), (None, None), "its button has the extension's own");
        assert!(parse_manifest(r#"{"manifest_version":1,"name":"x"}"#, None).is_none());
        assert!(parse_manifest("not json", None).is_none());
        assert_eq!(default_locale(r#"{"default_locale":"../x"}"#), None);
    }

    #[test]
    fn a_button_may_have_a_name_and_an_icon_of_its_own() {
        let read = |action: &str| {
            let json = format!(r#"{{"manifest_version":3,"name":"x","action":{action}}}"#);
            let m = parse_manifest(&json, Some(r#"{"go":{"message":"Go"}}"#)).unwrap();
            (m.title, m.button_icon)
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(read(r#"{"default_title":"__MSG_go__","default_icon":"/a.png"}"#), (some("Go"), some("a.png")));
        assert_eq!(read(r#"{"default_title":"","default_icon":{"16":"s.png","32":"l.png"}}"#), (None, some("l.png")));
    }

    #[test]
    fn a_v2_manifest_keeps_its_sites_apart_from_its_permissions() {
        let m = parse_manifest(
            r#"{"manifest_version":2,"name":"Old","permissions":["cookies","<all_urls>"],"browser_action":{"default_popup":"p.html"}}"#,
            None,
        )
        .unwrap();
        assert_eq!(m.permissions, ["cookies"]);
        assert!(!m.proxies);
        assert_eq!(m.hosts, ["<all_urls>"]);
        assert_eq!(m.popup.as_deref(), Some("p.html"));
    }

    #[test]
    fn an_extension_that_may_choose_the_way_out_is_known() {
        for key in ["permissions", "optional_permissions"] {
            let json = format!(r#"{{"manifest_version":3,"name":"Vpn","{key}":["storage","proxy"]}}"#);
            assert!(parse_manifest(&json, None).unwrap().proxies, "{key}");
        }
    }

    #[test]
    fn store_addresses_give_their_extension() {
        let id = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        for address in [
            id.to_string(),
            format!("https://chromewebstore.google.com/detail/ublock-origin/{id}"),
            format!("https://chromewebstore.google.com/detail/{id}?hl=pt-BR"),
            format!("chrome.google.com/webstore/detail/x/{id}#reviews"),
        ] {
            assert_eq!(store_id(&address).as_deref(), Some(id), "{address}");
        }
        assert_eq!(store_id("https://chromewebstore.google.com/category/extensions"), None);
        assert_eq!(store_id(&format!("https://evil.com/detail/{id}")), None);
    }

    #[test]
    fn a_crx_gives_the_zip_inside() {
        let mut crx3 = b"Cr24".to_vec();
        crx3.extend(3u32.to_le_bytes());
        crx3.extend(5u32.to_le_bytes());
        crx3.extend([9; 5]);
        crx3.extend(b"PK\x03\x04");
        assert_eq!(zip_offset(&crx3), Some(17));
        let mut crx2 = b"Cr24".to_vec();
        for n in [2u32, 2, 3] {
            crx2.extend(n.to_le_bytes());
        }
        crx2.extend([1; 5]);
        crx2.extend(b"PK\x03\x04");
        assert_eq!(zip_offset(&crx2), Some(21));
        assert_eq!(zip_offset(b"PK\x03\x04"), Some(0));
        assert_eq!(zip_offset(b"<html>"), None);
        assert_eq!(zip_offset(b"Cr24\x03\0\0\0\xff\xff\xff\xff"), None);
    }

    #[test]
    fn a_crx3_names_its_key() {
        // header: proof { public_key: [1,2] }, signed data { crx_id: [7; 16] }
        let proof = [0x0A, 2, 1, 2];
        let signed = [&[0x0Au8, 16][..], &[7; 16]].concat();
        let mut header = vec![0x12, proof.len() as u8];
        header.extend(proof);
        header.extend([0x82, 0xF1, 0x04, signed.len() as u8]);
        header.extend(&signed);
        let mut crx = b"Cr24".to_vec();
        crx.extend(3u32.to_le_bytes());
        crx.extend((header.len() as u32).to_le_bytes());
        crx.extend(&header);
        crx.extend(b"PK");
        let (id, keys) = crx3_keys(&crx).unwrap();
        assert_eq!(id, [7; 16]);
        assert_eq!(keys, [vec![1, 2]]);
        assert_eq!(crx3_keys(b"Cr24\x03\0\0\0\xff\xff\xff\xff"), None);
        assert_eq!(id_from_hash(&[0x01, 0xAF]), "abkp");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        let keyed = manifest_with_key(r#"{"name":"x"}"#, "abc").unwrap();
        assert!(keyed.contains("\"key\": \"abc\""));
        assert_eq!(manifest_with_key(&keyed, "other"), None);
    }

    #[test]
    fn sites_add_up_to_everything_or_to_their_names() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(reach(&s(&["<all_urls>"])), Reach::Everything);
        assert_eq!(reach(&s(&["*://*/*"])), Reach::Everything);
        assert_eq!(reach(&s(&["https://*.a.com/*", "http://a.com/x", "https://b.org/*"])), Reach::Sites(s(&["a.com", "b.org"])));
        assert_eq!(reach(&[]), Reach::Nothing);
        assert!(version_key("2.10.0_0") > version_key("2.9_0"));
    }
}
