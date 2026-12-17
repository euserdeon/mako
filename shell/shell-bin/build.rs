//! Embeds `assets/mako-shell.ico` as the executable's application icon (resource id 1),
//! so Explorer, the taskbar and the Dock all show it. The `.res` file is written here
//! directly and handed to the MSVC linker, so no resource compiler is needed.
//!
//! With it goes a manifest that says it knows Windows 10 and 11: without one Windows refuses a
//! layered window inside of another, which is what covers an app's buttons as it is dragged.

use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const ICON_PATH: &str = "assets/mako-shell.ico";
const MANIFEST_PATH: &str = "assets/mako-shell.manifest";

fn main() {
    println!("cargo:rerun-if-changed={ICON_PATH}");
    println!("cargo:rerun-if-changed={MANIFEST_PATH}");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    let ico = std::fs::read(ICON_PATH).expect("reading the Mako icon");
    let mut res = icon_resource(&ico);
    let manifest = std::fs::read(MANIFEST_PATH).expect("reading the manifest");
    push_entry(&mut res, RT_MANIFEST, 1, 0x30, &manifest);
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

    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&count.to_le_bytes());
    for index in 0..count as usize {
        let entry = &ico[6 + index * 16..6 + (index + 1) * 16];
        let (size, offset) = (u32_at(entry, 8) as usize, u32_at(entry, 12) as usize);
        let id = index as u16 + 1;
        push_entry(&mut res, RT_ICON, id, 0x1010, &ico[offset..offset + size]);
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    res
}
