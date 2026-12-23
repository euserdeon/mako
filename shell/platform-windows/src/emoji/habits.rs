//! What the picker remembers (`EmojiHabits`), in `%APPDATA%\MakoShell\emoji.json`.

use std::fs;
use std::path::{Path, PathBuf};

use shell_core::EmojiHabits;

/// More than a file of ours ever has.
const MOST: u64 = 64 << 10;

fn file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("MakoShell")
            .join("emoji.json"),
    )
}

pub(crate) fn load_habits() -> EmojiHabits {
    file().map(|file| load_from(&file)).unwrap_or_default()
}

/// Kept on disk, so that the picker opens with them next time. A disk that refuses costs only that.
pub(crate) fn save_habits(habits: &EmojiHabits) {
    if let Some(file) = file() {
        let _ = save_to(&file, habits);
    }
}

fn load_from(file: &Path) -> EmojiHabits {
    let small = fs::metadata(file).is_ok_and(|about| about.len() <= MOST);
    let text = small.then(|| fs::read_to_string(file).ok()).flatten();
    let mut habits: EmojiHabits = text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    habits.sanitize();
    habits
}

fn save_to(file: &Path, habits: &EmojiHabits) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    // Written beside it and put in its place: a power cut leaves the old one or the new one.
    let new = file.with_extension("json.new");
    fs::write(&new, serde_json::to_string(habits)?)?;
    fs::rename(&new, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_come_back_as_they_were_and_a_broken_file_starts_anew() {
        let folder = std::env::temp_dir().join(format!("mako-emoji-habits-{}", std::process::id()));
        let file = folder.join("emoji.json");
        assert_eq!(load_from(&file), EmojiHabits::default());
        let mut habits = EmojiHabits::default();
        habits.choose_tone(
            &shell_core::emojis()[shell_core::emoji_at("👍").unwrap().0],
            shell_core::SkinTone::Dark,
        );
        habits.used("💀");
        save_to(&file, &habits).unwrap();
        assert_eq!(load_from(&file), habits);
        fs::write(&file, "{ not this").unwrap();
        assert_eq!(load_from(&file), EmojiHabits::default());
        let _ = fs::remove_dir_all(&folder);
    }
}
