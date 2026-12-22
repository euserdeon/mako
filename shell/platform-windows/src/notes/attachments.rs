//! Content-addressed attachment store (`%APPDATA%\MakoShell\notes-attachments\<sha256>.<ext>`).
//!
//! Uses `sha2` for deduplication and `app_kit::image` (WIC) for image dimensions/thumbnails.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use notes_core::{
    AttachmentDisplaySize, AttachmentId, AttachmentKind, AttachmentRef, BlockKind, Note,
};
use sha2::{Digest, Sha256};
use shell_core::IconBitmap;

use crate::app_kit::image::decode_bytes;

pub(crate) const ATTACHMENTS_DIR: &str = "notes-attachments";
/// Upper bound on a single ingested attachment (100 MiB).
const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;

/// Computes lowercase hex SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Errors returned when ingesting an attachment into the content-addressed store.
#[derive(Debug)]
pub(crate) enum AttachmentError {
    TooLarge,
    Io,
}

impl From<std::io::Error> for AttachmentError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}

/// Copies a local file into `dir` under `<sha256>.<ext>`, deduplicating identical content.
pub(crate) fn ingest_file(
    dir: &Path,
    path: &Path,
    id: AttachmentId,
) -> Result<AttachmentRef, AttachmentError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_ATTACHMENT_BYTES {
        return Err(AttachmentError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    let display_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment")
        .to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin")
        .to_ascii_lowercase();
    ingest_bytes(dir, &display_name, &ext, &bytes, id)
}

/// Stores raw `bytes` under `<sha256>.<ext>` in `dir` and returns its [`AttachmentRef`].
pub(crate) fn ingest_bytes(
    dir: &Path,
    display_name: &str,
    ext: &str,
    bytes: &[u8],
    id: AttachmentId,
) -> Result<AttachmentRef, AttachmentError> {
    std::fs::create_dir_all(dir)?;
    let clean_ext = ext
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(12)
        .collect::<String>()
        .to_ascii_lowercase();
    let ext_final = if clean_ext.is_empty() {
        "bin".to_string()
    } else {
        clean_ext
    };
    let hash = sha256_hex(bytes);
    let file_name = format!("{hash}.{ext_final}");
    let dest = dir.join(&file_name);
    if !dest.exists() {
        let tmp = dir.join(format!("{file_name}.tmp"));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &dest)?;
    }
    let kind = AttachmentKind::from_extension(&ext_final);
    let (width, height) = if kind == AttachmentKind::Image {
        decode_bytes(bytes, 1024).map_or((None, None), |bmp| (Some(bmp.width), Some(bmp.height)))
    } else {
        (None, None)
    };
    Ok(AttachmentRef {
        id,
        kind,
        display_name: display_name.to_string(),
        file_name,
        sha256: hash,
        size_bytes: bytes.len() as u64,
        mime_type: mime_for_ext(&ext_final).to_string(),
        width,
        height,
        page_count: None,
        inline_size: AttachmentDisplaySize::Large,
    })
}

/// Decodes a thumbnail bitmap for an image attachment stored under `dir`.
pub(crate) fn load_thumbnail(dir: &Path, att: &AttachmentRef, max_px: u32) -> Option<IconBitmap> {
    if att.kind != AttachmentKind::Image {
        return None;
    }
    let path = safe_child(dir, &att.file_name)?;
    let bytes = std::fs::read(path).ok()?;
    decode_bytes(&bytes, max_px)
}

/// Opens an attachment with the OS default handler.
pub(crate) fn open_attachment(dir: &Path, att: &AttachmentRef) {
    let Some(path) = safe_child(dir, &att.file_name) else {
        return;
    };
    if !path.exists() {
        return;
    }
    let wide = crate::tracker::to_wide_null(&path.to_string_lossy());
    // SAFETY: Launches the default registered Windows handler for an existing local attachment.
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            windows::core::w!("open"),
            windows::core::PCWSTR(wide.as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

/// Deletes attachment files in `dir` not referenced by any surviving note.
pub(crate) fn gc_orphans(dir: &Path, notes: &[Note]) -> usize {
    let mut keep: HashSet<String> = HashSet::new();
    for note in notes {
        for block in &note.doc.blocks {
            match &block.kind {
                BlockKind::Attachment(att) => {
                    keep.insert(att.file_name.clone());
                }
                BlockKind::Audio(audio) => {
                    keep.insert(audio.file_name.clone());
                }
                _ => {}
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".tmp") && !keep.contains(&name) && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Human-readable file size formatter (`840 B`, `14 KB`, `2.3 MB`).
pub(crate) fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn safe_child(dir: &Path, file_name: &str) -> Option<PathBuf> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return None;
    }
    Some(dir.join(file_name))
}

fn mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notes_core::{Block, ParagraphKind};

    #[test]
    fn ingest_deduplicates_by_sha256_and_gc_removes_orphans() {
        let dir = std::env::temp_dir().join(format!("mako-notes-att-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let a1 = ingest_bytes(&dir, "one.txt", "txt", b"hello mako", 1).unwrap();
        let a2 = ingest_bytes(&dir, "copy.txt", "txt", b"hello mako", 2).unwrap();
        assert_eq!(a1.sha256, a2.sha256);
        assert_eq!(a1.file_name, a2.file_name);

        let orphan = ingest_bytes(&dir, "orphan.txt", "txt", b"remove me", 3).unwrap();
        let mut note = Note::new(1, None, ParagraphKind::Title, 1);
        note.doc.blocks.push(Block {
            id: 2,
            kind: BlockKind::Attachment(a1.clone()),
        });
        assert_eq!(gc_orphans(&dir, &[note]), 1);
        assert!(dir.join(&a1.file_name).exists());
        assert!(!dir.join(&orphan.file_name).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
