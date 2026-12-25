//! Finder drawn offscreen to PNGs, for visual review (no window is created):
//! `MAKO_FINDER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows finder_snapshot -- --ignored`

use std::collections::HashMap;
use std::path::PathBuf;

use finder_core::{SearchFilter, SearchKind,
    BatchRenameMode, BatchRenameState, FileEntry, FinderConfig, FinderLocation, FinderModel,
    FinderThemeMode, GoToFolderState, LocalDateTime, PickerError, PickerFilter, PickerMode,
    PickerRequest, PickerState, QuickLookContent, QuickLookState, SortColumn, SortOrder, TagColor,
    TagStore, ViewMode,
};
use finder_render::{FinderRenderContext, FinderRenderer};
use finder_ui::{DirtyRegion, FinderController, Modifiers, UiInput};
use shell_core::{AccentColor, Appearance, Language};
use shell_core::i18n::{finder_strings, with_language};
use shell_ports::{DiskKind, DiskState, DriveVolume, FontSourcePort, FsEntryRaw, KnownFolderKind};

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
    let mut fonts = Win32FontSource.load_ui_fonts();
    fonts.mono = Win32FontSource.load_mono_font();
    let mut renderer = FinderRenderer::new(&fonts);
    let (w, h) = (1140usize, 700usize);
    let now_local = LocalDateTime {
        year: 2026,
        month: 12,
        day: 4,
        hour: 18,
        minute: 0,
        second: 0,
    };
    let icons = HashMap::new();

    // 1. Classic EN-US / PT-BR views
    for lang in Language::ALL {
        for (name, mode, empty) in [
            ("list", ViewMode::List, false),
            ("icons", ViewMode::Icons, false),
            ("columns", ViewMode::Columns, false),
            ("gallery", ViewMode::Gallery, false),
            ("empty", ViewMode::List, true),
        ] {
            with_language(lang, || {
                let entries = if empty { Vec::new() } else { files() };
                let controller =
                    FinderController::new(model(mode, entries, FinderThemeMode::Dark), w as f32, h as f32, 1.0);
                write_snap(&mut renderer, &controller, &icons, now_local, w, h, &dir.join(format!("finder-{}-{name}.png", lang.code())));
            });
        }
    }

    // 2. Finder Pro 2x Light & Dark visual review snapshots
    let (w2, h2) = (2280usize, 1400usize);
    for (theme_name, mode) in [("dark", FinderThemeMode::Dark), ("light", FinderThemeMode::Light)] {
        with_language(Language::PtBr, || {
            // Inspector + Path Bar + Pinned Favorite + Tagged Item
            let mut m = model(ViewMode::List, files(), mode);
            m.config.show_path_bar = true;
            m.config.show_preview_pane = true;
            m.pin_favorite(PathBuf::from(r"X:\Projects\mako"));
            let drives = std::mem::take(&mut m.drives);
            let t = finder_strings();
            let home = PathBuf::from(r"C:\Users\Someone");
            let folders = [
                (KnownFolderKind::Desktop, t.desktop),
                (KnownFolderKind::Documents, t.documents),
                (KnownFolderKind::Downloads, t.downloads),
                (KnownFolderKind::Pictures, t.pictures),
                (KnownFolderKind::Music, t.music),
                (KnownFolderKind::Videos, t.videos),
            ]
            .map(|(kind, name)| (kind, name.to_string(), home.join(name)));
            m.rebuild_sidebar(&folders, drives);
            if let Some(e) = m.active_tab_mut().entries.get_mut(1) {
                e.tags = vec![TagColor::Blue, TagColor::Green];
            }
            m.active_tab_mut().selection.select_only(1);
            let ctrl = FinderController::new(m, w2 as f32, h2 as f32, 2.0);
            write_snap(&mut renderer, &ctrl, &icons, now_local, w2, h2, &dir.join(format!("finder-pro-inspector-{theme_name}-2x.png")));

            // Go to Folder sheet with live suggestions
            let mut m_go = model(ViewMode::List, files(), mode);
            let mut gtf = GoToFolderState::new(r"C:\Users\Someone\Do");
            gtf.field.move_to(gtf.field.len(), false);
            gtf.set_suggestions(vec![
                PathBuf::from(r"C:\Users\Someone\Documents"),
                PathBuf::from(r"C:\Users\Someone\Downloads"),
            ]);
            gtf.selected_suggestion = Some(0);
            m_go.go_to_folder = Some(gtf);
            let ctrl_go = FinderController::new(m_go, w2 as f32, h2 as f32, 2.0);
            write_snap(&mut renderer, &ctrl_go, &icons, now_local, w2, h2, &dir.join(format!("finder-pro-goto-{theme_name}-2x.png")));

            // Batch Rename sheet
            let mut m_br = model(ViewMode::List, files(), mode);
            m_br.active_tab_mut().selection.set_indices(0..4);
            let sel = m_br.active_tab().selected_entries();
            let mut br = BatchRenameState::from_entries(&sel).unwrap();
            br.set_mode(BatchRenameMode::Format);
            br.primary_field.set_text("Projeto Mako");
            br.secondary_field.set_text("1");
            m_br.batch_rename = Some(br);
            let ctrl_br = FinderController::new(m_br, w2 as f32, h2 as f32, 2.0);
            write_snap(&mut renderer, &ctrl_br, &icons, now_local, w2, h2, &dir.join(format!("finder-pro-batch-rename-{theme_name}-2x.png")));

            // Quick Look Pro with syntax-highlighted Rust code + line numbers
            let mut m_ql = model(ViewMode::List, files(), mode);
            let code_entry = m_ql
                .active_tab()
                .entries
                .iter()
                .find(|e| e.extension == "rs")
                .cloned()
                .unwrap();
            m_ql.quick_look = Some(QuickLookState {
                entry: code_entry,
                content: QuickLookContent::Text {
                    lines: vec![
                        "//! Mako Finder Pro Quick Look preview".to_string(),
                        "#[derive(Debug, Clone)]".to_string(),
                        "pub struct QuickLookSample {".to_string(),
                        "    pub title: String,".to_string(),
                        "    pub pages: u32,".to_string(),
                        "}".to_string(),
                        "".to_string(),
                        "pub fn summarize(item: &QuickLookSample) -> String {".to_string(),
                        "    let count = item.pages + 1; // 1-based page".to_string(),
                        r#"    format!("{} ({} pages)", item.title, count)"#.to_string(),
                        "}".to_string(),
                    ],
                    truncated: false,
                },
                scroll_y: 0.0,
            });
            let ctrl_ql = FinderController::new(m_ql, w2 as f32, h2 as f32, 2.0);
            write_snap(&mut renderer, &ctrl_ql, &icons, now_local, w2, h2, &dir.join(format!("finder-pro-quicklook-code-{theme_name}-2x.png")));
        });
    }
}

/// The whole sidebar, every icon of the set in it, at each scale in both themes. Columns, left to
/// right: at rest with the home folder selected, the pointer on Downloads, a drive selected, and
/// three more accent colours.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn finder_sidebar_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let fonts = Win32FontSource.load_ui_fonts();
    let mut renderer = FinderRenderer::new(&fonts);
    let home = PathBuf::from(r"C:\Users\Someone");
    let now_local = LocalDateTime { year: 2026, month: 12, day: 4, hour: 18, minute: 0, second: 0 };
    for (theme_name, theme) in [("dark", FinderThemeMode::Dark), ("light", FinderThemeMode::Light)] {
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let (w, h) = ((900.0 * scale) as usize, (860.0 * scale) as usize);
            let mut columns = Vec::new();
            let mut column_w = 0;
            for state in 0..6 {
                let mut m = with_language(Language::PtBr, || model(ViewMode::List, files(), theme));
                let t = with_language(Language::PtBr, finder_strings);
                let folders = [
                    (KnownFolderKind::Home, "Someone", home.clone()),
                    (KnownFolderKind::Desktop, t.desktop, home.join("Desktop")),
                    (KnownFolderKind::Documents, t.documents, home.join("Documents")),
                    (KnownFolderKind::Downloads, t.downloads, home.join("Downloads")),
                    (KnownFolderKind::Pictures, t.pictures, home.join("Pictures")),
                    (KnownFolderKind::Music, t.music, home.join("Music")),
                    (KnownFolderKind::Videos, t.videos, home.join("Videos")),
                    (KnownFolderKind::OneDrive, "OneDrive", home.join("OneDrive")),
                ]
                .map(|(kind, name, path)| (kind, name.to_string(), path));
                let drive = DriveVolume {
                    root_path: PathBuf::from(r"C:\"),
                    display_name: "Windows (C:)".to_string(),
                    label: "Windows".to_string(),
                    total_bytes: 512 << 30,
                    free_bytes: 104 << 30,
                    ..DriveVolume::default()
                };
                m.config.pinned_favorites = vec![PathBuf::from(r"C:\Projects")];
                with_language(Language::PtBr, || m.rebuild_sidebar(&folders, vec![drive]));
                let accent = match state {
                    3 => AccentColor::Purple,
                    4 => AccentColor::Yellow,
                    5 => AccentColor::Graphite,
                    _ => AccentColor::default(),
                };
                let dark = theme == FinderThemeMode::Dark;
                m.apply_appearance(Appearance { accent, ..Appearance::default() }, dark);
                if state == 2 {
                    m.active_tab_mut().location = FinderLocation::Directory(PathBuf::from(r"C:\"));
                }
                let mut ctrl = FinderController::new(m, w as f32, h as f32, scale);
                if state == 1 {
                    let row = ctrl.layout.sidebar_sections[1].items[4].rect;
                    let (x, y) = (row.center_x(), row.center_y());
                    ctrl.handle_input(UiInput::PointerMove { x, y, mods: Modifiers::default() });
                }
                for _ in 0..240 {
                    ctrl.step_animations(1.0 / 60.0);
                }
                let ctx = FinderRenderContext {
                    controller: &ctrl,
                    os_icons: &HashMap::new(),
                    now_local,
                    glass_backdrop: false,
                    film: None,
                };
                let mut frame = vec![0u32; w * h];
                renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut frame);
                column_w = ctrl.layout.sidebar_rect.right().round() as usize;
                columns.push(frame);
            }
            let mut rgb = Vec::with_capacity(column_w * columns.len() * h * 3);
            for y in 0..h {
                for px in columns.iter().flat_map(|frame| &frame[y * w..y * w + column_w]) {
                    rgb.extend([(px >> 16) as u8, (px >> 8) as u8, *px as u8]);
                }
            }
            let name = format!("finder-sidebar-{theme_name}-{}.png", (scale * 100.0) as u32);
            let png = crate::test_png::encode_png((column_w * columns.len()) as u32, h as u32, &rgb);
            std::fs::write(dir.join(name), png).unwrap();
        }
    }
}

/// The disks in every view, and what is only there for a moment: a folded section of the sidebar,
/// files of another window held over the folder.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn finder_disks_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let fonts = Win32FontSource.load_ui_fonts();
    let mut renderer = FinderRenderer::new(&fonts);
    let now_local = LocalDateTime { year: 2026, month: 12, day: 4, hour: 18, minute: 0, second: 0 };
    let disk = |letter: char, name: &str, kind, gb: u64, free: u64, format: &str, state| DriveVolume {
        root_path: PathBuf::from(format!(r"{letter}:\")),
        display_name: format!("{name} ({letter}:)"),
        label: name.to_string(),
        total_bytes: gb << 30,
        free_bytes: free << 30,
        kind,
        format: format.to_string(),
        read_only: kind == DiskKind::Optical,
        state,
    };
    let disks = || {
        vec![
            disk('C', "Windows", DiskKind::Hard, 512, 104, "NTFS", DiskState::default()),
            disk('D', "Jogos", DiskKind::Hard, 1024, 37, "NTFS", DiskState::default()),
            disk('E', "Pendrive", DiskKind::External, 64, 61, "exFAT", DiskState::default()),
            disk('F', "Filme", DiskKind::Optical, 5, 0, "UDF", DiskState::default()),
            disk('Z', "Servidor", DiskKind::Server, 4096, 2100, "NTFS", DiskState::default()),
        ]
    };
    let scale = 1.5f32;
    let (w, h) = ((1240.0 * scale) as usize, (720.0 * scale) as usize);
    for (theme_name, theme) in [("dark", FinderThemeMode::Dark), ("light", FinderThemeMode::Light)] {
        for (name, mode) in [
            ("icons", ViewMode::Icons),
            ("list", ViewMode::List),
            ("columns", ViewMode::Columns),
            ("gallery", ViewMode::Gallery),
            ("folded", ViewMode::Icons),
            ("held", ViewMode::List),
            ("trash", ViewMode::List),
            ("trash-icons", ViewMode::Icons),
            ("trash-empty", ViewMode::List),
            ("search", ViewMode::List),
            ("search-filter", ViewMode::Icons),
        ] {
            with_language(Language::PtBr, || {
            let mut m = model(mode, files(), theme);
            m.config.show_path_bar = true;
            m.config.show_preview_pane = matches!(name, "list" | "trash");
            if name.starts_with("trash") {
                let entries = if name == "trash-empty" { Vec::new() } else { files() };
                m.active_tab_mut().location = FinderLocation::Trash;
                m.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
                m.active_tab_mut().selection.select_only(1);
            } else if name.starts_with("search") {
                let here = PathBuf::from(r"C:\Users\Someone\Documents");
                let mut filter = SearchFilter::default();
                let mut root = here.clone();
                if name == "search-filter" {
                    filter = SearchFilter { kind: Some(SearchKind::Images), days: Some(7), over_mb: None };
                    root = PathBuf::new();
                }
                m.active_tab_mut().search_home = Some(here);
                m.active_tab_mut().search_query.set_text("a");
                m.active_tab_mut().location = FinderLocation::Search { root, query: "a".to_string(), filter };
                m.active_tab_mut().set_entries(files(), SortColumn::Name, SortOrder::Asc, true, None);
            } else if name != "held" {
                m.active_tab_mut().location = FinderLocation::ThisPc;
                let entries = with_language(Language::PtBr, || disks().iter().map(FileEntry::from_drive).collect());
                m.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, None);
                m.active_tab_mut().selection.select_only(2);
            }
            m.config.folded_sections = if name == "folded" { vec!["favorites".to_string()] } else { Vec::new() };
            with_language(Language::PtBr, || {
                let folders = [(KnownFolderKind::Home, "Someone".to_string(), PathBuf::from(r"C:\Users\Someone"))];
                m.rebuild_sidebar(&folders, disks());
                m.set_view_mode(mode);
            });
            let mut ctrl = FinderController::new(m, w as f32, h as f32, scale);
            if name == "held" {
                let view = ctrl.layout.content_viewport;
                ctrl.files_over(Some((view.center_x(), view.bottom() - 60.0)));
            } else {
                let row = ctrl.layout.sidebar_sections[1].title_row;
                let (x, y) = (row.center_x(), row.center_y());
                ctrl.handle_input(UiInput::PointerMove { x, y, mods: Modifiers::default() });
            }
            for _ in 0..120 {
                ctrl.step_animations(1.0 / 60.0);
            }
            let path = dir.join(format!("finder-disks-{name}-{theme_name}.png"));
            write_snap(&mut renderer, &ctrl, &HashMap::new(), now_local, w, h, &path);
            });
        }
    }
}

/// Modal Finder Picker snapshots across Light/Dark themes and 1x/2x DPI scales.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn finder_picker_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut fonts = Win32FontSource.load_ui_fonts();
    fonts.mono = Win32FontSource.load_mono_font();
    let mut renderer = FinderRenderer::new(&fonts);
    let now_local = LocalDateTime {
        year: 2026,
        month: 12,
        day: 4,
        hour: 18,
        minute: 0,
        second: 0,
    };
    let icons = HashMap::new();

    for (theme_name, theme) in [("light", FinderThemeMode::Light), ("dark", FinderThemeMode::Dark)] {
        // 1x OpenFile picker (EN-US)
        with_language(Language::EnUs, || {
            let (w, h) = (1140usize, 700usize);
            let mut m = model(ViewMode::List, files(), theme);
            m.picker = Some(PickerState::from_request(PickerRequest {
                mode: PickerMode::OpenFile,
                title: Some("Import Note".to_string()),
                filters: vec![
                    PickerFilter::new("Markdown & Text", "*.md;*.txt"),
                    PickerFilter::new("All Files", "*.*"),
                ],
                ..Default::default()
            }));
            m.refresh_active_visible();
            m.active_tab_mut().selection.select_only(1);
            let ctrl = FinderController::new(m, w as f32, h as f32, 1.0);
            write_snap(
                &mut renderer,
                &ctrl,
                &icons,
                now_local,
                w,
                h,
                &dir.join(format!("finder-picker-open-{theme_name}-1x.png")),
            );
        });

        // 2x SaveFile picker (PT-BR; dark theme also previews validation error pill)
        with_language(Language::PtBr, || {
            let (w, h) = (2280usize, 1400usize);
            let mut m = model(ViewMode::List, files(), theme);
            let mut picker = PickerState::from_request(PickerRequest {
                mode: PickerMode::SaveFile,
                title: Some("Exportar Nota".to_string()),
                filters: vec![
                    PickerFilter::new("Markdown", "*.md"),
                    PickerFilter::new("Texto", "*.txt"),
                ],
                default_ext: Some("md".to_string()),
                default_name: Some("projeto-mako.md".to_string()),
                ..Default::default()
            });
            if theme == FinderThemeMode::Dark {
                picker.validation_error = Some(PickerError::InvalidFileName);
            }
            m.picker = Some(picker);
            m.refresh_active_visible();
            let ctrl = FinderController::new(m, w as f32, h as f32, 2.0);
            write_snap(
                &mut renderer,
                &ctrl,
                &icons,
                now_local,
                w,
                h,
                &dir.join(format!("finder-picker-save-{theme_name}-2x.png")),
            );
        });
    }
}

/// A file of each kind Mako has an icon for, before any preview is there.
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn finder_file_icons_snapshot() {
    let Some(dir) = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut renderer = FinderRenderer::new(&Win32FontSource.load_ui_fonts());
    let now_local = LocalDateTime { year: 2026, month: 12, day: 25, hour: 10, minute: 0, second: 0 };
    let kinds = "mp3 mp4 png pdf docx txt xlsx pptx epub py html json sh sql ipynb exe msi apk dll sys ini lnk \
                 url bak ttf blend srt eml ics vcf torrent zip rar 7z gz iso dmg bin";
    let entries = || {
        let file = files().into_iter().find(|file| !file.is_dir).unwrap();
        let of = |extension: &str| FileEntry {
            name: format!("{extension}.{extension}"),
            path: PathBuf::from(format!(r"C:\Users\Someone\{extension}.{extension}")),
            extension: extension.to_string(),
            kind: finder_core::FileKind::from_extension(false, extension),
            ..file.clone()
        };
        kinds.split_whitespace().map(of).collect::<Vec<_>>()
    };
    for (theme_name, theme) in [("dark", FinderThemeMode::Dark), ("light", FinderThemeMode::Light)] {
        for (name, mode, scale) in [
            ("icons", ViewMode::Icons, 1.0f32),
            ("icons-2x", ViewMode::Icons, 2.0),
            ("list", ViewMode::List, 1.0),
            ("gallery", ViewMode::Gallery, 1.0),
        ] {
            let (w, h) = ((1180.0 * scale) as usize, (780.0 * scale) as usize);
            let ctrl = FinderController::new(model(mode, entries(), theme), w as f32, h as f32, scale);
            let path = dir.join(format!("finder-files-{name}-{theme_name}.png"));
            write_snap(&mut renderer, &ctrl, &HashMap::new(), now_local, w, h, &path);
        }
    }
}

fn write_snap(
    renderer: &mut FinderRenderer,
    controller: &FinderController,
    icons: &HashMap<String, shell_core::IconBitmap>,
    now_local: LocalDateTime,
    w: usize,
    h: usize,
    path: &std::path::Path,
) {
    let ctx = FinderRenderContext {
        controller,
        os_icons: icons,
        now_local,
        glass_backdrop: false,
        film: None,
    };
    let mut frame = vec![0u32; w * h];
    renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut frame);
    let rgb: Vec<u8> = frame
        .iter()
        .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
        .collect();
    std::fs::write(path, crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
}

fn model(mode: ViewMode, entries: Vec<FileEntry>, theme_mode: FinderThemeMode) -> FinderModel {
    let home = PathBuf::from(r"C:\Users\Someone");
    let cfg = FinderConfig {
        theme: theme_mode,
        ..FinderConfig::default()
    };
    let mut model = FinderModel::new(
        cfg,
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
                accessed_unix_secs: 0,
                extension: extension.to_string(),
            },
            Vec::new(),
        )
    })
    .collect()
}
