//! Offscreen pictures of the desktop, to be looked at. No window and no file of the user's:
//!
//! ```powershell
//! $env:MAKO_DESKTOP_SNAPSHOT_DIR = "$env:TEMP\mako-desktop"
//! cargo test -p platform-windows desktop_snapshot -- --ignored
//! ```

use std::path::PathBuf;

use desktop_ui::items::{DesktopItem, DiskKind, RawItem};
use desktop_ui::stacks::Today;
use desktop_ui::ui::{Key, Mods};
use desktop_ui::{DesktopUi, Display, Look, NodeKey, NodeKind, Places, Scene};
use finder_core::{FileEntry, TagColor, TagStore};
use mako_ui::{RectF, TextEngine};
use shell_core::i18n::with_language;
use shell_core::{
    Appearance, DesktopPreferences, DesktopSort, IconBitmap, InterfaceTheme, Language,
};
use shell_ports::{DriveVolume, FontSourcePort, FsEntryRaw};

use crate::finder_fonts::Win32FontSource;

const TODAY: Today = Today {
    unix_secs: 1_797_336_000,
    utc_offset_secs: -10_800,
};

fn item(name: &str, dir: bool, tags: &[TagColor]) -> DesktopItem {
    let path = PathBuf::from(r"C:\Users\me\Desktop").join(name);
    let extension = path
        .extension()
        .filter(|_| !dir)
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut store = TagStore::new();
    for &tag in tags {
        store.toggle_tag(&path, tag);
    }
    let label = name.strip_suffix(".lnk").unwrap_or(name).to_string();
    DesktopItem::from_raw(
        RawItem {
            raw: FsEntryRaw {
                name: name.into(),
                path,
                is_dir: dir,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 10_000,
                modified_unix_secs: 1_797_000_000,
                created_unix_secs: 1_797_000_000,
                accessed_unix_secs: 0,
                extension,
            },
            label,
            opened: 1_797_000_000,
        },
        &store,
    )
}

fn items() -> Vec<DesktopItem> {
    vec![
        item("Projetos", true, &[]),
        item("Fotos da viagem", true, &[TagColor::Blue]),
        item("Orçamento 2026.xlsx", false, &[]),
        item("Contrato de aluguel assinado versão final.pdf", false, &[TagColor::Red, TagColor::Green]),
        item("Praia.jpg", false, &[]),
        item("Captura de tela 2026-12-15 às 10.22.33.png", false, &[]),
        item("Captura de tela 2026-12-14 às 18.03.10.png", false, &[]),
        item("Apresentação.pptx", false, &[]),
        item("Discord.lnk", false, &[]),
        item("notas.txt", false, &[]),
        item("main.rs", false, &[]),
        item("Música.mp3", false, &[]),
        item("backup.zip", false, &[]),
        item("Vídeo do aniversário.mp4", false, &[]),
    ]
}

/// A picture as a photo would be: wide or tall, with something in it.
fn photo(wide: u32, high: u32, seed: u32) -> IconBitmap {
    let pixels = (0..wide * high)
        .map(|n| {
            let (x, y) = ((n % wide) as f32 / wide as f32, (n / wide) as f32 / high as f32);
            let hill = 0.55 + 0.12 * (x * 9.0 + seed as f32).sin();
            let (r, g, b) = if y > hill {
                (0.16 + 0.1 * x, 0.42 + 0.2 * (1.0 - y), 0.28)
            } else {
                (0.98 - y * 0.6, 0.62 + y * 0.2, 0.46 + y * 0.6)
            };
            let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0) as u32;
            0xFF00_0000 | (byte(r) << 16) | (byte(g) << 8) | byte(b)
        })
        .collect();
    IconBitmap::new(wide, high, pixels)
}

struct Shot {
    name: &'static str,
    dark: bool,
    scale: f32,
    prefs: DesktopPreferences,
    act: fn(&mut DesktopUi),
}

fn choose(ui: &mut DesktopUi, names: &[&str]) {
    for node in &ui.nodes {
        if let NodeKind::Item(at) = node.kind
            && names.contains(&ui.items[at].label.as_str())
        {
            ui.chosen.insert(node.key.clone());
        }
    }
}

/// The middle of the icon of a stack.
fn stack_at(ui: &mut DesktopUi, id: &str) -> (f32, f32) {
    let node = ui.node(&NodeKey::Stack(id.into())).expect(id).clone();
    let icon = ui.parts(&node).icon;
    (icon.center_x(), icon.center_y())
}

#[test]
#[ignore = "writes pictures to look at"]
fn desktop_snapshot() {
    let dir = std::env::var_os("MAKO_DESKTOP_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mako-desktop"));
    std::fs::create_dir_all(&dir).unwrap();
    let usual = DesktopPreferences::default();
    let shots = [
        Shot {
            name: "rest",
            dark: false,
            scale: 1.0,
            prefs: usual,
            act: |_| {},
        },
        Shot {
            name: "chosen",
            dark: false,
            scale: 1.0,
            prefs: usual,
            act: |ui| {
                choose(ui, &["Projetos", "Contrato de aluguel assinado versão final.pdf", "Praia.jpg"]);
            },
        },
        Shot {
            name: "rest-dark",
            dark: true,
            scale: 1.0,
            prefs: usual,
            act: |ui| {
                choose(ui, &["Fotos da viagem"]);
                ui.set_active(false);
            },
        },
        Shot {
            name: "band-dark-150",
            dark: true,
            scale: 1.5,
            prefs: usual,
            act: |ui| {
                ui.pointer_down(0, (900.0, 60.0), Mods::default(), 1);
                ui.pointer_move(0, (1300.0, 420.0));
            },
        },
        Shot {
            name: "chosen-150",
            dark: false,
            scale: 1.5,
            prefs: usual,
            act: |ui| choose(ui, &["Projetos", "Captura de tela 2026-12-15 às 10.22.33.png"]),
        },
        Shot {
            name: "rename",
            dark: false,
            scale: 1.0,
            prefs: usual,
            act: |ui| {
                choose(ui, &["Orçamento 2026.xlsx"]);
                ui.key(Key::F2, Mods::default());
            },
        },
        Shot {
            name: "rename-dark-150",
            dark: true,
            scale: 1.5,
            prefs: usual,
            act: |ui| {
                choose(ui, &["Orçamento 2026.xlsx"]);
                ui.key(Key::F2, Mods::default());
            },
        },
        Shot {
            name: "stacks",
            dark: false,
            scale: 1.0,
            prefs: DesktopPreferences {
                use_stacks: true,
                ..usual
            },
            act: |_| {},
        },
        Shot {
            name: "stacks-open-dark-150",
            dark: true,
            scale: 1.5,
            prefs: DesktopPreferences {
                use_stacks: true,
                ..usual
            },
            act: |ui| {
                let at = stack_at(ui, "kind:screenshots");
                ui.pointer_down(0, at, Mods::default(), 1);
                ui.pointer_up();
            },
        },
        Shot {
            name: "info-right",
            dark: false,
            scale: 1.0,
            prefs: DesktopPreferences {
                label_right: true,
                item_info: true,
                icon_size: 32.0,
                sort_by: DesktopSort::Name,
                ..usual
            },
            act: |ui| choose(ui, &["Projetos"]),
        },
        Shot {
            name: "info-large-dark",
            dark: true,
            scale: 1.0,
            prefs: DesktopPreferences {
                item_info: true,
                icon_size: 96.0,
                text_size: 14.0,
                ..usual
            },
            act: |_| {},
        },
    ];
    let fonts = Win32FontSource.load_ui_fonts();
    with_language(Language::PtBr, || {
        for shot in &shots {
            let mut ui = DesktopUi::new(
                TextEngine::from_system_fonts(&fonts),
                shot.prefs,
                Places::default(),
                TODAY,
            );
            ui.set_displays(vec![Display {
                id: "a".into(),
                width: 1440.0,
                height: 900.0,
                area: RectF::new(0.0, 28.0, 1440.0, 790.0),
                scale: shot.scale,
                main: true,
            }]);
            ui.set_files(items());
            ui.set_disks(vec![(
                FileEntry::from_drive(&DriveVolume {
                    root_path: PathBuf::from(r"E:\"),
                    label: "PENDRIVE".into(),
                    display_name: "PENDRIVE".into(),
                    total_bytes: 64_000_000_000,
                    free_bytes: 20_000_000_000,
                    kind: DiskKind::External,
                    ..DriveVolume::default()
                }),
                DiskKind::External,
            )]);
            let keys: Vec<_> = ui.items.iter().map(|item| item.key.clone()).collect();
            for key in keys {
                ui.set_info(&key, "1920 × 1080".into());
            }
            ui.set_active(true);
            (shot.act)(&mut ui);

            let appearance = Appearance {
                interface: if shot.dark {
                    InterfaceTheme::Dark
                } else {
                    InterfaceTheme::Light
                },
                ..Appearance::default()
            };
            let look = Look::new(&appearance, shot.dark);
            let mut scene = Scene::new();
            for (n, want) in scene.wants(&ui).into_iter().enumerate() {
                let raw = if n % 2 == 0 {
                    photo(320, 200, n as u32)
                } else {
                    photo(160, 220, n as u32)
                };
                scene.put_icon(want.key, finder_render::frame_image_thumbnail(&raw, want.size));
            }
            let (frame, (w, h), _) = scene.draw(&mut ui, 0, &look);
            let dark = shot.dark;
            let shown = desktop_ui::scene::over(frame, |n| {
                let (x, y) = ((n % w) as f32 / w as f32, (n / w) as f32 / h as f32);
                // From a light sky to a white beach, or a night: names must read over both.
                let wave = (x * 6.0 + y * 4.0).sin() * 0.06;
                let (r, g, b) = if dark {
                    (0.06 + 0.10 * y + wave, 0.08 + 0.06 * x, 0.20 + 0.18 * (1.0 - y) + wave)
                } else if x > 0.82 {
                    (0.97, 0.96, 0.94)
                } else {
                    (0.45 + 0.4 * y + wave, 0.68 + 0.2 * y, 0.90 + wave)
                };
                let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0) as u32;
                0xFF00_0000 | (byte(r) << 16) | (byte(g) << 8) | byte(b)
            });
            let rgb: Vec<u8> = shown
                .iter()
                .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
                .collect();
            let png = crate::test_png::encode_png(w as u32, h as u32, &rgb);
            std::fs::write(dir.join(format!("{}.png", shot.name)), png).unwrap();
        }
    });
}

fn save(name: &str, (w, h): (usize, usize), pixels: &[u32]) {
    let dir = std::env::var_os("MAKO_DESKTOP_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mako-desktop"));
    std::fs::create_dir_all(&dir).unwrap();
    let rgb: Vec<u8> = pixels
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8])
        .collect();
    let png = crate::test_png::encode_png(w as u32, h as u32, &rgb);
    std::fs::write(dir.join(format!("{name}.png")), png).unwrap();
}

/// The slider of the icons' size dragged from 48 to 96 in half a second, at 120 frames a second:
/// some of the frames, one over the other, and what each took.
#[test]
#[ignore = "writes pictures to look at"]
fn desktop_resize_film() {
    let fonts = Win32FontSource.load_ui_fonts();
    with_language(Language::PtBr, || {
        for (sort, sort_by) in [("grid", DesktopSort::SnapToGrid), ("name", DesktopSort::Name)] {
            let mut prefs = DesktopPreferences {
                sort_by,
                icon_size: 48.0,
                item_info: true,
                ..DesktopPreferences::default()
            };
            let mut ui = DesktopUi::new(TextEngine::from_system_fonts(&fonts), prefs, Places::default(), TODAY);
            ui.set_displays(vec![Display {
                id: "a".into(),
                width: 1920.0,
                height: 1080.0,
                area: RectF::new(0.0, 28.0, 1920.0, 960.0),
                scale: 1.0,
                main: true,
            }]);
            let mut files = items();
            files.extend((1..9).map(|n| item(&format!("Relatório {n}.docx"), n % 3 == 0, &[])));
            ui.set_files(files);
            let look = Look::new(&Appearance::default(), false);
            let mut scene = Scene::new();
            let mut film: Vec<u32> = Vec::new();
            let (mut took, mut size) = (Vec::new(), (0, 0));
            const FROM: usize = 1330;
            for frame in 0..220 {
                let start = std::time::Instant::now();
                if frame % 5 == 1 && prefs.icon_size < 96.0 {
                    prefs.icon_size += 4.0;
                    ui.set_prefs(prefs);
                }
                ui.tick(1.0 / 120.0);
                for (n, want) in scene.wants(&ui).into_iter().enumerate() {
                    let raw = photo(320, 200, n as u32);
                    scene.put_icon(want.key, finder_render::frame_image_thumbnail(&raw, want.size));
                }
                let (pixels, (w, _), _) = scene.draw(&mut ui, 0, &look);
                took.push(start.elapsed().as_secs_f32() * 1000.0);
                if [0, 12, 30, 48, 66, 219].contains(&frame) {
                    let part = (28..330).flat_map(|y| &pixels[y * w + FROM..(y + 1) * w]);
                    film.extend(desktop_ui::scene::over(&part.copied().collect::<Vec<_>>(), |_| 0xFF_4878A8));
                    size = (w - FROM, size.1 + 302);
                }
            }
            assert!(!ui.is_moving());
            save(&format!("film-{sort}"), size, &film);
            let moving = &mut took[1..100];
            moving.sort_by(f32::total_cmp);
            println!("film {sort}: middle {:.1} ms, 95% {:.1} ms, longest {:.1} ms", moving[49], moving[94], moving[98]);
        }
    });
}

/// Quick Look's window with each kind of file, and the picture of a drag.
#[test]
#[ignore = "writes pictures to look at"]
fn quick_look_and_drag_snapshot() {
    use super::quick_look::{Button, Painter, Seen, View};
    use mako_ui::ThemeTokens;

    let mut fonts = Win32FontSource.load_ui_fonts();
    fonts.mono = Win32FontSource.load_mono_font();
    with_language(Language::PtBr, || {
        for (dark, scale) in [(false, 1.0f32), (true, 1.5)] {
            let mut painter = Painter::new(
                TextEngine::from_system_fonts(&fonts),
                ThemeTokens::new(dark),
                shell_core::GlassProfile::default(),
                scale,
            );
            let text = "fn main() {\n    println!(\"Olá\");\n}".lines();
            let shots = [
                ("picture", "Praia.jpg", false, Seen::Picture { bitmap: photo(720, 420, 1), natural_width: 720, natural_height: 420 }),
                (
                    "page",
                    "Contrato.pdf",
                    false,
                    Seen::Page {
                        picture: photo(300, 400, 2),
                        page: 1,
                        pages: 12,
                    },
                ),
                (
                    "text",
                    "main.rs",
                    false,
                    Seen::Text {
                        lines: text.map(str::to_string).collect(),
                        truncated: false,
                    },
                ),
                (
                    "about",
                    "Projetos",
                    true,
                    Seen::About {
                        icon: None,
                        lines: vec!["Pasta".into(), "12 itens".into(), "Hoje às 10:22".into()],
                    },
                ),
            ];
            for (name, file, dir, seen) in shots {
                let mut view = View::new(item(file, dir, &[]).entry, true);
                view.seen = seen;
                view.program = Some("Fotos".into());
                view.hovered = Some(Button::Open);
                let size = ((760.0 * scale) as usize, (480.0 * scale) as usize);
                let chrome_layout = super::quick_look::compute_chrome_layout(
                    size.0 as f32,
                    size.1 as f32,
                    scale,
                );
                let chrome_state = mako_chrome::WindowChromeState::new(
                    chrome_layout.capabilities,
                );
                let chrome_anim = mako_chrome::ChromeAnimation::from_state(&chrome_state);
                let mut pixels = vec![0u32; size.0 * size.1];
                painter.paint(
                    &mut pixels,
                    size,
                    &view,
                    &chrome_layout,
                    &chrome_state,
                    &chrome_anim,
                );
                let theme = if dark { "dark-150" } else { "light" };
                save(&format!("quick-{name}-{theme}"), size, &pixels);
            }
        }

        let mut ui = DesktopUi::new(
            TextEngine::from_system_fonts(&fonts),
            DesktopPreferences::default(),
            Places::default(),
            TODAY,
        );
        ui.set_displays(vec![Display {
            id: "a".into(),
            width: 1440.0,
            height: 900.0,
            area: RectF::new(0.0, 28.0, 1440.0, 790.0),
            scale: 1.0,
            main: true,
        }]);
        ui.set_files(items());
        choose(&mut ui, &["Projetos", "Fotos da viagem", "notas.txt"]);
        let node = ui.nodes.iter().find(|node| ui.chosen.contains(&node.key));
        let node = node.unwrap().clone();
        let icon = ui.parts(&node).icon;
        ui.pointer_down(0, (icon.center_x(), icon.center_y()), Mods::default(), 1);
        let look = Look::new(&Appearance::default(), false);
        let (picture, hot) = Scene::new().drag_picture(&mut ui, &look).expect("a picture");
        assert!(hot.0 < picture.width as i32 && hot.1 < picture.height as i32);
        let size = (picture.width as usize, picture.height as usize);
        let shown = desktop_ui::scene::over(&picture.bgra_premul, |_| 0xFF_6FA8D0);
        save("drag", size, &shown);
    });
}
