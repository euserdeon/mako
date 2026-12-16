//! Which apps are used most, from the counts Explorer keeps for this user, so the launcher knows
//! from the first day: how often each was started, and lately (`UserAssist`), and how often it was
//! switched to from the taskbar (`FeatureUsage`), which goes on where the other is turned off.
//! Read on this PC only, and kept nowhere.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use shell_core::fold_latin_lower;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

/// Programs started by their file, and by their shortcut.
const LISTS: [&str; 2] = [
    "{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}",
    "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}",
];

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";

/// What being the app switched to most counts for, next to the times one was started. Explorer
/// keeps no dates for it.
const MOST_SWITCHED: f32 = 100.0;

/// The apps by the name they are shown with, as many ids counts are kept under can have it.
static NAMED: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Tells that the app counted as `id` (an app's id or its program) is shown as `title`.
pub(crate) fn app_is_named(id: &str, title: &str) {
    let key = key_of(id);
    let mut named = NAMED.lock().unwrap_or_else(PoisonError::into_inner);
    let ids = named
        .get_or_insert_default()
        .entry(fold_latin_lower(title.trim()))
        .or_default();
    if !ids.contains(&key) {
        ids.push(key);
    }
}

/// Seconds between 1601 (`FILETIME`) and 1970.
const EPOCH_GAP_S: u64 = 11_644_473_600;

/// How much an app is used: how often, less the longer ago.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Use {
    runs: u32,
    /// Unix time, in seconds (`0`: never).
    last: u64,
}

impl Use {
    /// Halved for each month since it was last used.
    fn weight(self, now: u64) -> f32 {
        if self.runs == 0 || self.last == 0 {
            return 0.0;
        }
        let days = now.saturating_sub(self.last) as f32 / 86_400.0;
        self.runs as f32 * 0.5_f32.powf(days / 30.0)
    }
}

/// How much each app is used, by the end of its name (`key_of`).
#[derive(Debug, Default)]
pub(crate) struct Usage {
    by_key: HashMap<String, f32>,
}

impl Usage {
    /// What Explorer counted until `now` (Unix time, in seconds).
    pub(crate) fn read(now: u64) -> Self {
        let mut usage = Self::default();
        for list in LISTS {
            for (name, data) in read_counts(&format!(r"UserAssist\{list}\Count")) {
                usage.count(&name, &data, now);
            }
        }
        usage.count_switches(read_counts(r"FeatureUsage\AppSwitched"));
        usage
    }

    fn count_switches(&mut self, counts: Vec<(String, Vec<u8>)>) {
        let counts: Vec<(String, u32)> = counts
            .into_iter()
            .filter_map(|(name, data)| {
                Some((key_of(&name), u32::from_le_bytes(data.try_into().ok()?)))
            })
            .collect();
        let most = counts.iter().map(|(_, n)| *n).max().unwrap_or(0).max(1) as f32;
        for (key, n) in counts {
            if !key.is_empty() && n > 0 {
                *self.by_key.entry(key).or_default() += n as f32 / most * MOST_SWITCHED;
            }
        }
    }

    fn count(&mut self, name: &str, data: &[u8], now: u64) {
        let Some(used) = parse_use(data) else {
            return;
        };
        let key = key_of(&rot13(name));
        let weight = used.weight(now);
        if key.is_empty() || weight <= 0.0 {
            return;
        }
        *self.by_key.entry(key).or_default() += weight;
    }

    /// How much the app launched as `target`, shown as `title`, is used (`0`: never).
    pub(crate) fn of(&self, target: &str, title: &str) -> f32 {
        let by_target = self.by_key.get(&key_of(target)).copied().unwrap_or(0.0);
        // A shortcut's use is counted for the program it starts too, under its own name.
        let title = fold_latin_lower(title.trim());
        let by_title = self.by_key.get(&title).copied().unwrap_or(0.0);
        let named = NAMED.lock().unwrap_or_else(PoisonError::into_inner);
        let ids = named.as_ref().and_then(|named| named.get(&title));
        let by_id = ids
            .into_iter()
            .flatten()
            .filter_map(|id| self.by_key.get(id).copied())
            .fold(0.0, f32::max);
        by_target.max(by_title).max(by_id)
    }
}

/// The end of a path or of an app's id, without `.lnk` or `.exe`, folded: what a catalog entry
/// and a count of the same app have in common.
fn key_of(name: &str) -> String {
    let end = name.rsplit(['\\', '/']).next().unwrap_or(name).trim();
    let end = [".lnk", ".exe"]
        .iter()
        .find_map(|ext| {
            let at = end.len().checked_sub(ext.len())?;
            (end.is_char_boundary(at) && end[at..].eq_ignore_ascii_case(ext)).then(|| &end[..at])
        })
        .unwrap_or(end);
    fold_latin_lower(end)
}

/// The names are written in ROT13.
fn rot13(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a') + 13) % 26 + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A') + 13) % 26 + b'A') as char,
            _ => c,
        })
        .collect()
}

/// A count as Windows 7 and later write it: runs at byte 4, the last one's `FILETIME` at 60.
fn parse_use(data: &[u8]) -> Option<Use> {
    if data.len() != 72 {
        return None;
    }
    let runs = u32::from_le_bytes(data[4..8].try_into().ok()?);
    let filetime = u64::from_le_bytes(data[60..68].try_into().ok()?);
    Some(Use {
        runs,
        last: (filetime / 10_000_000).saturating_sub(EPOCH_GAP_S),
    })
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Opened by `RegOpenKeyExW` and owned here alone.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The names and the data of the counts Explorer keeps at `path`.
fn read_counts(path: &str) -> Vec<(String, Vec<u8>)> {
    let path = format!(r"{EXPLORER}\{path}");
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut key = HKEY::default();
    // SAFETY: A NUL-terminated path and a valid out-pointer.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide.as_ptr()),
            Some(0),
            KEY_READ,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return Vec::new();
    }
    let key = Key(key);
    let mut found = Vec::new();
    let mut name = [0u16; 1024];
    let mut data = [0u8; 256];
    // A bound, so a list changing meanwhile can never keep this going.
    for index in 0..4096 {
        let mut name_len = name.len() as u32;
        let mut data_len = data.len() as u32;
        // SAFETY: Both buffers are writable for the lengths given with them.
        let status = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == windows::Win32::Foundation::ERROR_MORE_DATA {
            continue;
        }
        if status != ERROR_SUCCESS {
            break;
        }
        found.push((
            String::from_utf16_lossy(&name[..name_len as usize]),
            data[..data_len as usize].to_vec(),
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_790_000_000;

    fn counted(runs: u32, days_ago: u64) -> Vec<u8> {
        let mut data = vec![0u8; 72];
        data[4..8].copy_from_slice(&runs.to_le_bytes());
        let filetime = (NOW - days_ago * 86_400 + EPOCH_GAP_S) * 10_000_000;
        data[60..68].copy_from_slice(&filetime.to_le_bytes());
        data
    }

    #[test]
    fn a_count_is_found_by_shortcut_program_or_app_id() {
        let mut usage = Usage::default();
        for name in [
            r"{0139D44E-6AFE-49F2-8690-3DAFCAE6FFB8}\Firefox.lnk",
            r"{6D809377-6AF0-444B-8957-A3773F02200E}\Blender\blender.exe",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
        ] {
            usage.count(&rot13(name), &counted(10, 0), NOW);
        }
        let programs = r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs";
        assert_eq!(usage.of(&format!(r"{programs}\Firefox.lnk"), "Firefox"), 10.0);
        assert_eq!(usage.of(r"C:\Apps\Blender\BLENDER.EXE", "Blender 5"), 10.0);
        let calc = r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(usage.of(calc, "Calculadora"), 10.0);
        assert_eq!(usage.of(r"C:\Windows\notepad.exe", "Notepad"), 0.0);
    }

    #[test]
    fn an_app_switched_to_is_found_by_the_name_its_id_is_shown_with() {
        app_is_named("com.squirrel.Testcord.Testcord", "Testcord");
        app_is_named(r"{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}\Teststeam\tsteam.exe", "Test Steam");
        let mut usage = Usage::default();
        usage.count_switches(vec![
            ("com.squirrel.Testcord.Testcord".into(), 2000u32.to_le_bytes().into()),
            (r"C:\Games\Teststeam\tsteam.exe".into(), 500u32.to_le_bytes().into()),
            ("Other".into(), vec![1, 2]),
        ]);
        let start = r"C:\Start";
        assert_eq!(usage.of(&format!(r"{start}\Testcord.lnk"), "Testcord"), MOST_SWITCHED);
        assert_eq!(usage.of(&format!(r"{start}\Test Steam.lnk"), "Test Steam"), 25.0);
        assert_eq!(usage.of("other", "Other"), 0.0);
    }

    #[test]
    fn an_app_used_lately_comes_before_one_used_more_long_ago() {
        let lately = parse_use(&counted(20, 1)).unwrap().weight(NOW);
        let long_ago = parse_use(&counted(100, 180)).unwrap().weight(NOW);
        assert!(lately > long_ago && long_ago > 0.0);
        // Never run, or a count in another form: nothing.
        assert_eq!(parse_use(&[0; 72]).unwrap().weight(NOW), 0.0);
        assert!(parse_use(&[0; 16]).is_none());
    }

    #[test]
    fn names_are_written_in_rot13_and_other_characters_stay() {
        assert_eq!(rot13(r"P:\Jvaqbjf\abgrcnq.rkr"), r"C:\Windows\notepad.exe");
        assert_eq!(key_of("ã.lnk"), "a");
        assert_eq!(key_of("é"), "e");
    }
}
