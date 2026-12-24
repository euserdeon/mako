//! Embeds `assets/mako-sonari.ico` as the executable's application icon (resource id 1),
//! so Explorer, the taskbar, the Launcher, Alt+Tab, and the Dock all show it, and the program's
//! name, which Task Manager and Windows' lists show instead of the file's. The `.res`
//! file is written here directly and handed to the MSVC linker, so no resource compiler is
//! needed.

use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const NAME: &str = "Sonari";
const ICON_PATH: &str = "assets/mako-sonari.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICON_PATH}");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    let ico = std::fs::read(ICON_PATH).expect("reading the Mako Sonari icon");
    let mut res = icon_resource(&ico);
    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    push_entry(&mut res, RT_VERSION, 1, 0x0030, &version_info(&version));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("app-icon.res");
    std::fs::write(&out, res).expect("writing the icon resource");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// One `.res` entry with a numeric type and name.
fn push_entry(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    for id in [kind, name] {
        res.extend_from_slice(&0xFFFFu16.to_le_bytes());
        res.extend_from_slice(&id.to_le_bytes());
    }
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    res.extend_from_slice(&0u16.to_le_bytes()); // LanguageId: neutral
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}

fn icon_resource(ico: &[u8]) -> Vec<u8> {
    assert!(
        u16_at(ico, 0) == 0 && u16_at(ico, 2) == 1,
        "not an .ico file"
    );
    let count = u16_at(ico, 4);
    // The empty entry every `.res` file starts with.
    let mut res = Vec::new();
    push_entry(&mut res, 0, 0, 0, &[]);

    let mut group = Vec::with_capacity(6 + usize::from(count) * 14);
    group.extend_from_slice(&ico[..6]);
    for index in 0..count {
        let dir = 6 + usize::from(index) * 16;
        let bytes_len = u32_at(ico, dir + 8) as usize;
        let offset = u32_at(ico, dir + 12) as usize;
        let id = index + 1;
        push_entry(
            &mut res,
            RT_ICON,
            id,
            0x1010,
            &ico[offset..offset + bytes_len],
        );
        group.extend_from_slice(&ico[dir..dir + 12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    res
}

/// A block of the version resource: its length, its value's, whether that is text, its key, the
/// value and the blocks in it, each on a 4 byte boundary.
fn version_block(key: &str, text: bool, value: &[u8], inside: &[Vec<u8>]) -> Vec<u8> {
    let pad = |block: &mut Vec<u8>| {
        while !block.len().is_multiple_of(4) {
            block.push(0);
        }
    };
    let value_len = if text { value.len() / 2 } else { value.len() };
    let mut block = vec![0, 0];
    block.extend_from_slice(&(value_len as u16).to_le_bytes());
    block.extend_from_slice(&u16::from(text).to_le_bytes());
    block.extend(wide(key));
    pad(&mut block);
    block.extend_from_slice(value);
    for part in inside {
        pad(&mut block);
        block.extend_from_slice(part);
    }
    let len = block.len() as u16;
    block[..2].copy_from_slice(&len.to_le_bytes());
    block
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// The program's name and `version` as Windows reads them (`VS_VERSIONINFO`).
fn version_info(version: &str) -> Vec<u8> {
    let mut numbers = version.split(['.', '-', '+']).map(|n| n.parse::<u32>().unwrap_or(0));
    let mut next = || numbers.next().unwrap_or(0);
    let (high, low) = (next() << 16 | next(), next() << 16);
    // VS_FIXEDFILEINFO: signature, structure version, file and product version, flags' mask, flags,
    // Windows NT, a program, no subtype, no date.
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "Mako"),
        ("FileDescription", NAME),
        ("FileVersion", version),
        ("InternalName", NAME),
        ("OriginalFilename", "mako-sonari.exe"),
        ("ProductName", NAME),
        ("ProductVersion", version),
    ]
    .into_iter()
    .map(|(key, value)| version_block(key, true, &wide(value), &[]))
    .collect();
    // US English, Unicode.
    let table = version_block("040904B0", true, &[], &strings);
    let translation = version_block("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let inside = [version_block("StringFileInfo", true, &[], &[table]), version_block("VarFileInfo", true, &[], &[translation])];
    version_block("VS_VERSION_INFO", false, &fixed, &inside)
}
