//! Offscreen snapshot generator for Mako Notes visual review (Light, Dark, 2× DPI, 2-pane, hover).
//!
//! Run with:
//! `$env:MAKO_NOTES_SNAPSHOT_DIR = "$env:TEMP\mako-notes-snap"; cargo test -p platform-windows notes_snapshot -- --ignored`

use std::path::{Path, PathBuf};

use notes_core::{
    Block, BlockKind, Folder, HighlightColor, Note, ParagraphKind, SidebarSelection, Span,
    TextAlign, TextStyle,
};
use shell_core::{Appearance, InterfaceTheme, Language, ScreenRect};
use shell_ports::FontSourcePort;

use super::NotesApp;
use super::db::NotesDb;
use super::layout::Hit;
use crate::finder_fonts::Win32FontSource;
use crate::test_png::encode_png;

fn sample_app(width: u32, height: u32, scale: f32, dark: bool, sidebar: bool, search: &str) -> NotesApp {
    let source = Win32FontSource;
    let mut fonts = source.load_ui_fonts();
    fonts.bold = source.load_bold_font();
    fonts.italic = source.load_italic_font();
    fonts.bold_italic = source.load_bold_italic_font();
    fonts.mono = source.load_mono_font();
    let db = NotesDb::open_in_memory().unwrap();
    let appearance = Appearance {
        interface: if dark {
            InterfaceTheme::Dark
        } else {
            InterfaceTheme::Light
        },
        ..Appearance::default()
    };
    let mut app = NotesApp::new_for_test(&fonts, appearance, dark, Language::EnUs, db, width, height, scale);
    app.prefs.sidebar_visible = sidebar;

    let now = 1_797_911_400; // 2026-12-22
    app.folders = vec![
        Folder {
            id: 1,
            parent_id: None,
            name: "Recipes".into(),
            sort_order: 0,
            created_at: now - 86_400 * 60,
            sort_override: None,
        },
        Folder {
            id: 2,
            parent_id: None,
            name: "Trips".into(),
            sort_order: 1,
            created_at: now - 86_400 * 30,
            sort_override: None,
        },
    ];

    let mut recipe = Note::new(1, Some(1), ParagraphKind::Title, now - 3_600);
    recipe.pinned = true;
    recipe.doc.blocks = vec![
        Block::text(1, ParagraphKind::Title, "Strawberry Jello Pretzel Salad"),
        Block::text(2, ParagraphKind::Heading, "Ingredients"),
        Block::text(3, ParagraphKind::Checklist { indent: 0, checked: true }, "2 cups crushed pretzels"),
        Block::text(4, ParagraphKind::Checklist { indent: 0, checked: false }, "3/4 cup butter, melted"),
        Block::text(5, ParagraphKind::Checklist { indent: 0, checked: false }, "1 package cream cheese, softened"),
        Block::text(6, ParagraphKind::Checklist { indent: 0, checked: false }, "2 packages frozen strawberries"),
        Block::text(7, ParagraphKind::Heading, "Directions"),
        Block::text_spans(
            8,
            ParagraphKind::Body,
            vec![Span::styled(
                "1. Preheat oven to 400°F. Mix pretzels, melted butter, and sugar; bake 8–10 minutes until set.",
                TextStyle {
                    highlight: Some(HighlightColor::Yellow),
                    ..Default::default()
                },
            )],
        ),
        Block::text(9, ParagraphKind::Quote, "Chill at least 4 hours before serving."),
        Block::text(10, ParagraphKind::Body, "Tagged with #dessert #recipes #summer"),
    ];
    recipe.doc.next_block_id = 11;
    recipe.sync_derived_metadata();

    let mut chicken = Note::new(2, Some(1), ParagraphKind::Title, now - 86_400 * 2);
    chicken.doc.blocks = vec![
        Block::text(1, ParagraphKind::Title, "Shredded Chicken"),
        Block::text(2, ParagraphKind::Body, "Slow cooker meal prep #chicken #dinner"),
    ];
    chicken.sync_derived_metadata();

    let mut trip = Note::new(3, Some(2), ParagraphKind::Title, now - 86_400 * 10);
    trip.doc.blocks = vec![
        Block::text(1, ParagraphKind::Title, "New Orleans"),
        Block::text(2, ParagraphKind::Body, "Holiday Inn Downtown · #travel"),
    ];
    trip.sync_derived_metadata();

    let mut locked = Note::new(4, None, ParagraphKind::Title, now - 86_400 * 14);
    locked.doc.blocks = vec![
        Block {
            id: 1,
            kind: BlockKind::Text {
                kind: ParagraphKind::Title,
                align: TextAlign::Left,
                collapsed: false,
                spans: vec![Span::plain("Passwords")],
            },
        },
    ];
    locked.sync_derived_metadata();
    locked.locked = true;

    app.notes = vec![recipe, chicken, trip, locked];
    app.select_note(Some(1));
    app.list_focused = true;
    app.editor_focused = true;
    app.show_caret = true;
    app.active_sidebar = SidebarSelection::System(notes_core::SystemView::AllNotes);
    if !search.is_empty() {
        app.search_expanded = true;
        app.search_focused = true;
        app.search.set_text(search);
    }
    app.rebuild_layout();
    app
}

fn write_snapshot(dir: &Path, name: &str, app: &mut NotesApp) {
    let (w, h) = (app.width, app.height);
    let mut pixels = vec![0xFF_000000u32; (w * h) as usize];
    app.render_into(&mut pixels, ScreenRect::new(0, 0, w as i32, h as i32));
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in pixels {
        rgb.push(((px >> 16) & 0xFF) as u8);
        rgb.push(((px >> 8) & 0xFF) as u8);
        rgb.push((px & 0xFF) as u8);
    }
    let png = encode_png(w, h, &rgb);
    std::fs::write(dir.join(name), png).unwrap();
}

#[test]
#[ignore = "writes PNG snapshots for manual visual review"]
fn notes_snapshot() {
    let dir = std::env::var_os("MAKO_NOTES_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mako-notes-snap"));
    std::fs::create_dir_all(&dir).unwrap();

    let mut light = sample_app(1180, 760, 1.0, false, true, "");
    write_snapshot(&dir, "notes_light_3pane.png", &mut light);

    let mut dark = sample_app(1180, 760, 1.0, true, true, "");
    write_snapshot(&dir, "notes_dark_3pane.png", &mut dark);

    let mut compact = sample_app(860, 640, 1.0, true, false, "straw");
    write_snapshot(&dir, "notes_dark_2pane.png", &mut compact);

    let mut hidpi = sample_app(2360, 1520, 2.0, false, true, "");
    write_snapshot(&dir, "notes_light_2x.png", &mut hidpi);

    let mut hover = sample_app(1180, 760, 1.0, false, true, "");
    hover.hovered = Some(Hit::NewNote);
    hover.keyboard_focus = Some(Hit::FormatAa);
    write_snapshot(&dir, "notes_light_hover.png", &mut hover);

    // Bloco 4: Aa Liquid Glass formatting popover (Light) + Find & Replace bar (Dark) + 2x rich view.
    let mut pop = sample_app(1180, 760, 1.0, false, true, "");
    pop.editor.selection = notes_core::DocSelection {
        anchor: notes_core::DocPos::new(1, 0),
        cursor: notes_core::DocPos::new(1, 11),
    };
    pop.set_format_popover_open(true);
    pop.format_popover_spring.snap(1.0);
    pop.hover_heading_idx = Some(1);
    pop.rebuild_layout();
    write_snapshot(&dir, "notes_light_format_popover.png", &mut pop);

    let mut find = sample_app(1180, 760, 1.0, true, true, "");
    find.find_open = true;
    find.replace_open = true;
    find.find_field.set_text("cup");
    find.replace_field.set_text("tbsp");
    find.find_focused = true;
    find.refresh_find_matches();
    find.rebuild_layout();
    write_snapshot(&dir, "notes_dark_find_replace.png", &mut find);

    let mut rich_2x = sample_app(2360, 1520, 2.0, false, true, "");
    rich_2x.editor.doc.blocks.push(Block::text(
        20,
        ParagraphKind::Body,
        "Reference: https://example.com/recipe",
    ));
    rich_2x.editor.set_align(TextAlign::Left);
    rich_2x.hover_heading_idx = Some(1);
    rich_2x.set_format_popover_open(true);
    rich_2x.format_popover_spring.snap(1.0);
    rich_2x.rebuild_layout();
    write_snapshot(&dir, "notes_light_rich_2x.png", &mut rich_2x);

    // Bloco 5: Gallery View (Light), Smart Folder modal (Dark), Recently Deleted banner (Light 2x).
    let mut gallery = sample_app(1180, 760, 1.0, false, true, "");
    gallery.prefs.view_mode = notes_core::ViewMode::Gallery;
    gallery.folders.push(Folder {
        id: 3,
        parent_id: Some(1),
        name: "Desserts".into(),
        sort_order: 2,
        created_at: 1_797_910_000,
        sort_override: None,
    });
    gallery.smart_folders.push(notes_core::SmartFolder {
        id: 1,
        name: "Pinned Recipes".into(),
        match_mode: notes_core::MatchMode::All,
        filters: vec![notes_core::SmartFilter::Pinned(true)],
        sort_override: None,
    });
    gallery.rebuild_layout();
    write_snapshot(&dir, "notes_light_gallery.png", &mut gallery);

    let mut sf_modal = sample_app(1180, 760, 1.0, true, true, "");
    sf_modal.open_smart_folder_modal();
    if let Some((_, ref mut draft)) = sf_modal.smart_folder_modal {
        draft.name.set_text("Meal Prep");
        draft.tag.set_text("recipes");
        draft.has_checklist = true;
    }
    sf_modal.rebuild_layout();
    write_snapshot(&dir, "notes_dark_smart_folder.png", &mut sf_modal);

    let mut trash = sample_app(2360, 1520, 2.0, false, true, "");
    trash.notes[2].deleted_at = Some(1_797_910_000);
    trash.active_sidebar = SidebarSelection::System(notes_core::SystemView::RecentlyDeleted);
    trash.rebuild_layout();
    write_snapshot(&dir, "notes_light_trash_2x.png", &mut trash);

    // Bloco 6: Native editable table + inline Math Notes (Light, Dark, 2x).
    for (name, w, h, scale, dark) in [
        ("notes_light_table_math.png", 1180, 760, 1.0, false),
        ("notes_dark_table_math.png", 1180, 760, 1.0, true),
        ("notes_light_table_math_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        app.notes[0].title = "Trip Budget".into();
        let mut tbl = notes_core::TableData::new(3, 3);
        tbl.rows[0] = vec![
            notes_core::TableCell::from_text("Category"),
            notes_core::TableCell::from_text("Qty"),
            notes_core::TableCell::from_text("Cost"),
        ];
        tbl.rows[1] = vec![
            notes_core::TableCell::from_text("Flights"),
            notes_core::TableCell::from_text("2"),
            notes_core::TableCell::from_text("$640"),
        ];
        tbl.rows[2] = vec![
            notes_core::TableCell::from_text("Hotel"),
            notes_core::TableCell::from_text("4 nights"),
            notes_core::TableCell::from_text("$820"),
        ];
        app.editor.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Trip Budget"),
            Block::text(2, ParagraphKind::Heading, "Expenses"),
            Block {
                id: 3,
                kind: BlockKind::Table(tbl),
            },
            Block::text(4, ParagraphKind::Heading, "Math Notes"),
            Block::text(5, ParagraphKind::Body, "flights = 1280"),
            Block::text(6, ParagraphKind::Body, "hotel = 820"),
            Block::text(7, ParagraphKind::Body, "flights + hotel ="),
            Block::text(8, ParagraphKind::Body, "30 c to f ="),
        ];
        app.editor.doc.next_block_id = 9;
        app.active_table_cell = Some((2, 1, 2));
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }
}
