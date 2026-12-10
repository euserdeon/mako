//! Finder drawn offscreen to PNGs, for visual review (no window is created):
//! `MAKO_FINDER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows finder_snapshot -- --ignored`

use std::collections::HashMap;
use std::path::PathBuf;

use finder_core::{
    FileEntry, FinderConfig, FinderLocation, FinderModel, LocalDateTime, SortColumn, SortOrder,
    TagStore, ViewMode,
};
use finder_render::{FinderRenderContext, FinderRenderer};
use finder_ui::{DirtyRegion, FinderController};
use shell_core::Language;
use shell_core::i18n::{finder_strings, with_language};
use shell_ports::{FontSourcePort, FsEntryRaw, KnownFolderKind};

use crate::finder_fonts::Win32FontSource;

/// 4 December 2026, 15:26.
const NOW: i64 = 1_796_397_960;

#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn finder_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut renderer = FinderRenderer::new(&Win32FontSource.load_ui_fonts());
    let (w, h) = (1140usize, 700usize);
    for lang in Language::ALL {
        for (name, mode, empty) in [
            ("list", ViewMode::List, false),
            ("icons", ViewMode::Icons, false),
            ("columns", ViewMode::Columns, false),
            ("empty", ViewMode::List, true),
        ] {
            with_language(lang, || {
                let entries = if empty { Vec::new() } else { files() };
                let controller =
                    FinderController::new(model(mode, entries), w as f32, h as f32, 1.0);
                let icons = HashMap::new();
                let ctx = FinderRenderContext {
                    controller: &controller,
                    os_icons: &icons,
                    now_local: LocalDateTime {
                        year: 2026,
                        month: 12,
                        day: 4,
                        hour: 18,
                        minute: 0,
                        second: 0,
                    },
                    glass_backdrop: false,
                };
                let mut frame = vec![0u32; w * h];
                renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut frame);
                let rgb: Vec<u8> = frame
                    .iter()
                    .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
                    .collect();
                std::fs::write(
                    dir.join(format!("finder-{}-{name}.png", lang.code())),
                    crate::test_png::encode_png(w as u32, h as u32, &rgb),
                )
                .unwrap();
            });
        }
    }
}

fn model(mode: ViewMode, entries: Vec<FileEntry>) -> FinderModel {
    let home = PathBuf::from(r"C:\Users\Someone");
    let mut model = FinderModel::new(
        FinderConfig::default(),
        TagStore::new(),
        FinderLocation::Directory(home.clone()),
        0,
    );
    let t = finder_strings();
    let folders = [
        (KnownFolderKind::Desktop, t.desktop),
        (KnownFolderKind::Documents, t.documents),
        (KnownFolderKind::Downloads, t.downloads),
        (KnownFolderKind::Pictures, t.pictures),
        (KnownFolderKind::Music, t.music),
        (KnownFolderKind::Videos, t.videos),
    ]
    .map(|(kind, name)| (kind, name.to_string(), home.join(name)));
    model.rebuild_sidebar(&folders, Vec::new());
    model.active_tab_mut().set_entries(
        entries,
        SortColumn::Name,
        SortOrder::Asc,
        true,
        Some(104 * 1024 * 1024 * 1024),
    );
    model.set_view_mode(mode);
    model
}

fn files() -> Vec<FileEntry> {
    let day = 24 * 3600;
    [
        ("Projects", "", NOW),
        ("budget.xlsx", "xlsx", NOW - day),
        ("photo.png", "png", NOW - 213 * day),
        ("notes.md", "md", NOW - 30 * day),
        ("main.rs", "rs", NOW - 60 * day),
        ("setup.exe", "exe", NOW - 90 * day),
        ("backup.zip", "zip", NOW - 400 * day),
        ("movie.mp4", "mp4", NOW - 10 * day),
        ("report.pdf", "pdf", NOW - 3 * day),
        ("data.xyz", "xyz", NOW - 5 * day),
    ]
    .into_iter()
    .map(|(name, extension, modified)| {
        FileEntry::from_raw(
            FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from(r"C:\Users\Someone").join(name),
                is_dir: extension.is_empty(),
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 48_200,
                modified_unix_secs: modified,
                created_unix_secs: modified,
                extension: extension.to_string(),
            },
            Vec::new(),
        )
    })
    .collect()
}
