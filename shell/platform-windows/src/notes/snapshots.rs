//! Offscreen snapshot generator for Mako Notes visual review (Light, Dark, 2× DPI, 2-pane, hover).
//!
//! Run with:
//! `$env:MAKO_NOTES_SNAPSHOT_DIR = "$env:TEMP\mako-notes-snap"; cargo test -p platform-windows notes_snapshot -- --ignored`
//! `MAKO_NOTES_SNAPSHOT_LANG=de-DE` draws every one in that language.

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
    let lang = std::env::var("MAKO_NOTES_SNAPSHOT_LANG")
        .ok()
        .map_or(Language::EnUs, |tag| Language::from_locale_tag(&tag));
    let mut appearance = Appearance {
        interface: if dark {
            InterfaceTheme::Dark
        } else {
            InterfaceTheme::Light
        },
        ..Appearance::default()
    };
    appearance.menu_bar.language = lang.into();
    let mut app = NotesApp::new_for_test(&fonts, appearance, dark, lang, db, width, height, scale);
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

    // Bloco 7: Inline Image + PDF + Link Card (Light/Dark) + Attachments Browser (2x).
    let make_photo = || {
        let (w, h) = (320u32, 180u32);
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = (240.0 - x as f32 * 0.45 - y as f32 * 0.25).clamp(40.0, 255.0) as u32;
                let g = (190.0 - y as f32 * 0.55 + x as f32 * 0.1).clamp(50.0, 240.0) as u32;
                let b = (110.0 + x as f32 * 0.35).clamp(40.0, 220.0) as u32;
                px.push(0xFF00_0000 | (r << 16) | (g << 8) | b);
            }
        }
        shell_core::IconBitmap::new(w, h, px)
    };
    let sample_img = notes_core::AttachmentRef {
        id: 1,
        kind: notes_core::AttachmentKind::Image,
        display_name: "sunset-beach.png".into(),
        file_name: "sample-sunset.png".into(),
        sha256: "abc".into(),
        size_bytes: 248_320,
        mime_type: "image/png".into(),
        width: Some(320),
        height: Some(180),
        page_count: None,
        inline_size: notes_core::AttachmentDisplaySize::Large,
    };
    let sample_pdf = notes_core::AttachmentRef {
        id: 2,
        kind: notes_core::AttachmentKind::Pdf,
        display_name: "Flight-Itinerary-2026.pdf".into(),
        file_name: "sample-pdf.pdf".into(),
        sha256: "def".into(),
        size_bytes: 1_450_000,
        mime_type: "application/pdf".into(),
        width: None,
        height: None,
        page_count: Some(4),
        inline_size: notes_core::AttachmentDisplaySize::Large,
    };
    let sample_card = notes_core::LinkCardMeta {
        url: "https://example.com/guide".into(),
        title: Some("Tahoe Coastal Guide".into()),
        site_name: Some("example.com".into()),
        description: Some("Scenic stops, coffee shops, and trail maps.".into()),
    };

    for (name, dark) in [
        ("notes_light_attachments.png", false),
        ("notes_dark_attachments.png", true),
    ] {
        let mut app = sample_app(1180, 760, 1.0, dark, true, "");
        app.thumbs
            .insert("sample-sunset.png".into(), Some(make_photo()));
        app.editor.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Travel Docs"),
            Block {
                id: 2,
                kind: BlockKind::Attachment(sample_img.clone()),
            },
            Block {
                id: 3,
                kind: BlockKind::Attachment(sample_pdf.clone()),
            },
            Block {
                id: 4,
                kind: BlockKind::LinkCard(sample_card.clone()),
            },
        ];
        app.editor.doc.next_block_id = 5;
        app.notes[0].doc = app.editor.doc.clone();
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }

    let mut browser = sample_app(2360, 1520, 2.0, false, true, "");
    browser
        .thumbs
        .insert("sample-sunset.png".into(), Some(make_photo()));
    browser.notes[0].doc.blocks.push(Block {
        id: 50,
        kind: BlockKind::Attachment(sample_img),
    });
    browser.notes[1].doc.blocks.push(Block {
        id: 51,
        kind: BlockKind::Attachment(sample_pdf),
    });
    browser.notes[2].doc.blocks.push(Block {
        id: 52,
        kind: BlockKind::LinkCard(sample_card),
    });
    browser.active_sidebar = SidebarSelection::System(notes_core::SystemView::AttachmentsBrowser);
    browser.browser_tab = super::browser::AttachmentTab::Photos;
    browser.rebuild_layout();
    write_snapshot(&dir, "notes_light_att_browser_2x.png", &mut browser);

    // Bloco 8: Inline Markup drawing (Reed, Marker, Watercolor, Arrow, Text Box) +
    // Floating Liquid Glass bottom bar + vertical tool popover with Reed selected (refs. 4 & 5).
    let make_sketch = || {
        let mut d = notes_core::DrawingData::new(560.0, 260.0);
        // Soft watercolor sky wash.
        d.add_stroke(
            notes_core::DrawingTool::Watercolor,
            0x00_7AFF,
            15.0,
            0.35,
            vec![
                notes_core::StrokePoint::new(70.0, 72.0, 0.7, 0),
                notes_core::StrokePoint::new(190.0, 62.0, 0.75, 40),
                notes_core::StrokePoint::new(300.0, 78.0, 0.65, 80),
            ],
        );
        // Translucent amber marker highlight ribbon.
        d.add_stroke(
            notes_core::DrawingTool::Marker,
            0xD4_9B00,
            15.0,
            0.42,
            vec![
                notes_core::StrokePoint::new(60.0, 145.0, 0.5, 0),
                notes_core::StrokePoint::new(260.0, 145.0, 0.5, 40),
            ],
        );
        // Expressive calligraphic Reed Pen flourish.
        d.add_stroke(
            notes_core::DrawingTool::Reed,
            0x1D_1D22,
            9.0,
            1.0,
            vec![
                notes_core::StrokePoint::new(68.0, 145.0, 0.8, 0),
                notes_core::StrokePoint::new(112.0, 92.0, 0.9, 25),
                notes_core::StrokePoint::new(152.0, 152.0, 0.6, 50),
                notes_core::StrokePoint::new(198.0, 108.0, 0.85, 75),
                notes_core::StrokePoint::new(248.0, 142.0, 0.7, 100),
            ],
        );
        // Coral arrow pointing to annotation.
        d.add_shape(notes_core::DrawingShape {
            id: 0,
            kind: notes_core::ShapeKind::Arrow,
            color: 0xFF_3B30,
            width: 3.0,
            fill: None,
            x0: 270.0,
            y0: 120.0,
            x1: 360.0,
            y1: 92.0,
        });
        d.add_shape(notes_core::DrawingShape {
            id: 0,
            kind: notes_core::ShapeKind::Ellipse,
            color: 0x34_C759,
            width: 2.5,
            fill: None,
            x0: 380.0,
            y0: 135.0,
            x1: 492.0,
            y1: 205.0,
        });
        d.add_text_box("Tahoe Reed Pen".into(), 370.0, 74.0, 160.0, 0x1D_1D22, 14.0);
        d
    };

    for (name, w, h, scale, dark) in [
        ("notes_light_markup_popover.png", 1180, 760, 1.0, false),
        ("notes_dark_markup_popover.png", 1180, 760, 1.0, true),
        ("notes_light_markup_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        app.notes[0].title = "Supernovae Sketch".into();
        app.editor.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Supernovae Sketch"),
            Block::text(2, ParagraphKind::Body, "Handwritten notes & Tahoe 26 Reed Pen."),
            Block {
                id: 3,
                kind: BlockKind::Drawing(make_sketch()),
            },
        ];
        app.editor.doc.next_block_id = 4;
        app.notes[0].doc = app.editor.doc.clone();
        app.markup_active = true;
        app.markup_block_idx = Some(2);
        app.markup_mode = super::drawing_canvas::MarkupMode::Tool(notes_core::DrawingTool::Reed);
        app.markup_width_idx = 3;
        app.markup_color = 0xD4_9B00;
        app.markup_popover_open = true;
        app.markup_popover_spring.snap(1.0);
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }

    // Bloco 9: Inline voice/meeting recording card with waveform peaks, speed pill,
    // export WAV chip, and honest transcription placeholder (Light, Dark, 2x).
    let sample_peaks: Vec<u8> = (0..56)
        .map(|i| {
            let t = i as f32 * 0.34;
            let env = (t.sin().abs() * 0.65 + (t * 2.3).cos().abs() * 0.35).clamp(0.15, 1.0);
            (env * 230.0) as u8
        })
        .collect();
    let sample_audio = notes_core::AudioMeta {
        attachment_id: 9,
        file_name: "standup-sync.wav".into(),
        title: "Weekly Product Sync".into(),
        duration_ms: 148_000,
        peaks: sample_peaks,
    };
    for (name, w, h, scale, dark) in [
        ("notes_light_audio.png", 1180, 760, 1.0, false),
        ("notes_dark_audio.png", 1180, 760, 1.0, true),
        ("notes_light_audio_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        app.notes[0].title = "Meeting Notes".into();
        app.editor.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Meeting Notes"),
            Block::text(2, ParagraphKind::Body, "Key decisions and recorded recap below."),
            Block {
                id: 3,
                kind: BlockKind::Audio(sample_audio.clone()),
            },
        ];
        app.editor.doc.next_block_id = 4;
        app.notes[0].doc = app.editor.doc.clone();
        app.audio_speed_idx = 1; // 1.25×
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }

    // Bloco 10: Locked Notes masked password modal (Light, Dark, 2x).
    for (name, w, h, scale, dark) in [
        ("notes_light_locked_modal.png", 1180, 760, 1.0, false),
        ("notes_dark_locked_modal.png", 1180, 760, 1.0, true),
        ("notes_light_locked_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        app.notes[3].locked = true;
        app.selected_note = Some(app.notes[3].id);
        app.lock_modal = Some(super::LockModalState {
            note_id: app.notes[3].id,
            creating: false,
            password: "••••••••".into(),
            hint: String::new(),
            hint_focused: false,
            error: None,
        });
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }

    // Bloco 11: Notes Settings sheet (Light, Dark, 2x).
    for (name, w, h, scale, dark) in [
        ("notes_light_settings.png", 1180, 760, 1.0, false),
        ("notes_dark_settings.png", 1180, 760, 1.0, true),
        ("notes_light_settings_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        app.settings_open = true;
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }

    // Inline color emojis across title, body, checklist, table, and note list (Light, Dark, 2x).
    for (name, w, h, scale, dark) in [
        ("notes_light_emoji.png", 1180, 760, 1.0, false),
        ("notes_dark_emoji.png", 1180, 760, 1.0, true),
        ("notes_light_emoji_2x.png", 2360, 1520, 2.0, false),
    ] {
        let mut app = sample_app(w, h, scale, dark, true, "");
        let mut tbl = notes_core::TableData::new(2, 2);
        tbl.rows[0] = vec![
            notes_core::TableCell::from_text("Item 🧾"),
            notes_core::TableCell::from_text("Status ✅"),
        ];
        tbl.rows[1] = vec![
            notes_core::TableCell::from_text("Deploy 🚀"),
            notes_core::TableCell::from_text("Pronto 🎉"),
        ];
        app.editor.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Ideias do Projeto 🚀✨"),
            Block::text(
                2,
                ParagraphKind::Body,
                "Reunião com o time 🧑‍💻👍🏿 às 1️⃣4h ❤️ 🇧🇷",
            ),
            Block::text(
                3,
                ParagraphKind::Checklist {
                    indent: 0,
                    checked: true,
                },
                "Comprar café ☕ e pizza 🍕",
            ),
            Block::text(
                4,
                ParagraphKind::Checklist {
                    indent: 0,
                    checked: false,
                },
                "Testar emojis no tema claro e escuro 🌞🌙🔥",
            ),
            Block {
                id: 5,
                kind: BlockKind::Table(tbl),
            },
        ];
        app.editor.doc.next_block_id = 6;
        app.notes[0].doc = app.editor.doc.clone();
        app.notes[0].sync_derived_metadata();
        app.rebuild_layout();
        write_snapshot(&dir, name, &mut app);
    }
}
