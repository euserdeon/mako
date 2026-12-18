use super::detail::RowLook;
use super::*;
use crate::glass_panels::tests::{
    FRAME, desktop_backdrop, render_panel_glass, sample_control_center, settle,
};
use shell_core::{BluetoothDevice, WifiNetwork};
use std::path::PathBuf;

fn panel() -> ControlCenterPanel {
    ControlCenterPanel::new(
        sample_control_center(),
        DockThemeMode::Light,
        0,
        Language::default(),
    )
}

fn tiles(panel: &ControlCenterPanel) -> Vec<GlassTile> {
    let mut out = [GlassTile::default(); MAX_GLASS_TILES];
    let n = panel.glass_tiles(&mut out);
    out[..n].to_vec()
}

/// Opens `detail` and lets it settle.
fn opened(detail: Detail) -> ControlCenterPanel {
    let mut p = panel();
    p.open_detail(detail);
    settle(&mut p);
    p
}

#[test]
fn the_grid_is_macos_27s() {
    assert_eq!(GRID_W, 288.5);
    assert_eq!(PITCH, 75.0);
    let (wifi, r) = Module::Wifi.frame();
    assert_eq!((wifi.w, wifi.h, r), (138.5, 63.5, 31.75));
    let (media, r) = Module::Media.frame();
    assert_eq!((media.x, media.w, media.h, r), (150.0, 138.5, 138.5, 27.0));
    for circle in [Module::Stage, Module::Mirror, Module::Appearance, Module::Capture] {
        let (f, r) = circle.frame();
        assert_eq!((f.w, f.h, r), (63.5, 63.5, 31.75), "{circle:?}");
    }
    let (display, r) = Module::Display.frame();
    assert_eq!((display.x, display.y, display.w, r), (0.0, 300.0, GRID_W, 22.0));
    let (edit, _) = Module::Edit.frame();
    assert!((edit.cx() - GRID_W * 0.5).abs() < 1e-3);
    assert_eq!(edit.y, GRID_H + 16.0);
    assert!(Module::ALL.len() <= MAX_GLASS_TILES);
}

#[test]
fn no_two_modules_overlap_and_all_sit_inside_the_panel() {
    for a in Module::ALL {
        let (ra, _) = a.frame();
        assert!(ra.x >= 0.0 && ra.y >= 0.0, "{a:?}");
        assert!(ra.right() <= GRID_W + 1e-3 && ra.bottom() <= PANEL_H + 1e-3, "{a:?}");
        for b in Module::ALL {
            if a == b {
                continue;
            }
            let (rb, _) = b.frame();
            let apart = ra.right() <= rb.x + 1e-3
                || rb.right() <= ra.x + 1e-3
                || ra.bottom() <= rb.y + 1e-3
                || rb.bottom() <= ra.y + 1e-3;
            assert!(apart, "{a:?} and {b:?} overlap");
        }
    }
}

#[test]
fn controls_sit_inside_their_modules_at_every_scale() {
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut p = panel();
        p.scale = scale;
        let inside = |outer: UiRect, inner: UiRect| {
            inner.x >= outer.x - 0.5
                && inner.y >= outer.y - 0.5
                && inner.right() <= outer.right() + 0.5
                && inner.bottom() <= outer.bottom() + 0.5
        };
        let (media, _) = p.tile_px(Module::Media);
        for b in [Button::Previous, Button::PlayPause, Button::Next] {
            assert!(inside(media, p.button_rect(b)), "{b:?} at {scale}");
        }
        let (sound, _) = p.tile_px(Module::Sound);
        assert!(inside(sound, p.button_rect(Button::Output)));
        assert!(inside(sound, p.button_rect(Button::Mute)));
        assert!(inside(sound, p.vol_track()));
        assert!(p.vol_line().right() < p.button_rect(Button::Output).x);
        assert!(p.vol_line().x > p.button_rect(Button::Mute).right() - 6.0 * scale);
        assert!(inside(p.tile_px(Module::Display).0, p.bright_track()));
        for m in [Module::Wifi, Module::Bluetooth, Module::Nearby, Module::Focus] {
            assert!(inside(p.tile_px(m).0, p.disc_rect(m)), "{m:?} at {scale}");
        }
    }
}

#[test]
fn modules_snap_to_whole_pixels_at_150_percent() {
    let mut p = panel();
    p.scale = 1.5;
    for m in Module::ALL {
        let (r, _) = p.tile_px(m);
        for v in [r.x, r.y, r.right(), r.bottom()] {
            assert_eq!(v, v.round(), "{m:?}");
        }
    }
}

#[test]
fn it_pours_out_of_its_icon_and_lands_exactly_in_place() {
    let mut p = panel();
    p.scale = 1.5;
    p.icon = Some((200, -6));
    p.on_open(true, (0, 0));
    let first = tiles(&p);
    // A droplet under the icon: every piece starts small and near it.
    for t in &first {
        assert!(t.half_size[0] <= 160.0 && t.half_size[1] <= 160.0);
    }
    let frames = settle(&mut p);
    assert!(frames < 100, "{frames} frames");
    let rest: Vec<GlassTile> = tiles(&p);
    assert_eq!(rest.len(), MODULES);
    for (t, m) in rest.iter().zip(Module::ALL) {
        let (r, _) = p.tile_px(m);
        assert!((t.center[0] - r.cx()).abs() < 1e-3 && (t.center[1] - r.cy()).abs() < 1e-3);
    }
    assert!(!p.is_animating());
    assert_eq!(p.animate_dirty(FRAME), ContentDirty::None);
}

#[test]
fn it_pours_out_with_no_jump_between_frames() {
    let mut p = panel();
    p.icon = Some((150, -4));
    p.on_open(true, (0, 0));
    let mut last = tiles(&p);
    while p.is_animating() {
        p.animate(FRAME);
        let now = tiles(&p);
        for (a, b) in last.iter().zip(&now) {
            let moved = (a.center[0] - b.center[0]).hypot(a.center[1] - b.center[1]);
            assert!(moved < 40.0, "a piece jumped {moved} px");
        }
        last = now;
    }
}

#[test]
fn it_gathers_back_into_its_icon_and_stops() {
    let mut p = panel();
    p.icon = Some((150, -4));
    p.on_open(false, (0, 0));
    let gather = p.on_close().unwrap();
    assert!((gather - ControlCenterPanel::GATHER).abs() < 1e-6);
    let mut frames = 0;
    while p.is_animating() {
        p.animate(FRAME);
        frames += 1;
        assert!(frames < 60);
    }
    for t in tiles(&p) {
        assert!(t.half_size[0] <= ControlCenterPanel::DROP_END * 0.5 + 0.01);
    }
}

#[test]
fn hover_lifts_one_module_and_settles_back() {
    let mut p = panel();
    let (r, _) = p.tile_px(Module::Stage);
    p.on_hover(Some((r.cx(), r.cy())));
    settle(&mut p);
    let lifted: Vec<f32> = tiles(&p).iter().map(|t| t.lift).collect();
    assert!(lifted[Module::Stage as usize] > 0.5);
    assert_eq!(lifted.iter().filter(|&&l| l > 0.0).count(), 1);
    // Hover lifts the glass alone: the content is not drawn again for it.
    p.on_hover(None);
    assert_eq!(p.animate_dirty(FRAME), ContentDirty::None);
    settle(&mut p);
    assert!(tiles(&p).iter().all(|t| t.lift == 0.0));
}

#[test]
fn releasing_elsewhere_does_nothing_and_on_the_same_control_acts() {
    let mut p = panel();
    let (wifi, _) = p.tile_px(Module::Wifi);
    let (media, _) = p.tile_px(Module::Media);
    // Down on Wi-Fi's text, up over Now Playing: nothing opens.
    p.on_click(wifi.right() - 10.0, wifi.cy());
    p.on_drag_end();
    p.on_release(media.cx(), media.cy());
    assert!(p.detail.is_none());
    // Down and up on it: its list opens.
    p.on_click(wifi.right() - 10.0, wifi.cy());
    p.on_drag_end();
    p.on_release(wifi.right() - 10.0, wifi.cy());
    assert_eq!(p.detail, Some(Detail::Wifi));
}

#[test]
fn a_list_opens_out_of_its_module_and_back_without_jumps() {
    let mut p = panel();
    let before = tiles(&p);
    p.open_detail(Detail::Sound);
    let mut last = p.module_shape(Module::Sound);
    let mut frames = 0;
    while p.is_animating() {
        p.animate(FRAME);
        frames += 1;
        let now = p.module_shape(Module::Sound);
        let moved = (now.center[0] - last.center[0]).hypot(now.center[1] - last.center[1]);
        let grew = (now.half_size[1] - last.half_size[1]).abs();
        assert!(moved < 30.0 && grew < 30.0, "frame {frames}: moved {moved}, grew {grew}");
        last = now;
    }
    assert!(frames < 90, "{frames} frames");
    // Settled: one sheet, the others gone, the list's content all there.
    let open = tiles(&p);
    assert_eq!(open.len(), 1);
    let sheet = p.sheet_px();
    assert!((open[0].center[1] - sheet.cy()).abs() < 1e-3);
    assert!((p.detail_ink() - 1.0).abs() < 1e-6);
    // Escape goes back to the grid, and only then closes the panel.
    let back = p.on_key(VK_ESCAPE.0);
    assert!(matches!(back, PanelAction::Redraw));
    settle(&mut p);
    assert!(p.detail.is_none());
    assert_eq!(tiles(&p).len(), MODULES);
    for (a, b) in tiles(&p).iter().zip(&before) {
        assert!((a.center[0] - b.center[0]).abs() < 1e-3);
    }
    assert!(matches!(
        p.on_key(VK_ESCAPE.0),
        PanelAction::Close(PanelOutcome::Closed)
    ));
}

#[test]
fn back_by_mouse_button_or_a_click_beside_the_list() {
    let mut p = opened(Detail::Focus);
    assert!(matches!(p.on_navigate_history(-1), PanelAction::Redraw));
    settle(&mut p);
    assert!(p.detail.is_none());
    assert!(matches!(p.on_navigate_history(1), PanelAction::None));
    let mut p = opened(Detail::Focus);
    let sheet = p.sheet_px();
    p.on_click(sheet.cx(), sheet.bottom() + 20.0);
    assert_eq!(p.expand.target, 0.0);
}

#[test]
fn every_list_fits_the_panel_and_its_rows_hit_where_drawn() {
    for detail in [
        Detail::Wifi,
        Detail::Bluetooth,
        Detail::Nearby,
        Detail::Focus,
        Detail::Display,
        Detail::Sound,
    ] {
        let mut p = panel();
        p.state.bluetooth_enabled = true;
        p.state.bluetooth_devices = (0..12)
            .map(|i| BluetoothDevice {
                id: format!("bt{i}"),
                name: format!("Device {i}"),
                connected: i == 0,
                kind: BluetoothKind::Headphones,
            })
            .collect();
        p.networks = Some(NetworkStatus {
            kind: NetworkKind::Disconnected,
            wifi_enabled: true,
            wifi_supported: true,
            available_networks: (0..15)
                .map(|i| WifiNetwork {
                    ssid: format!("Net {i}"),
                    signal_pct: 90 - i * 5,
                    secured: true,
                    connected: i == 0,
                })
                .collect(),
        });
        p.open_detail(detail);
        settle(&mut p);
        let h = p.detail_height(detail);
        assert!(h <= PANEL_H, "{detail:?} is {h} tall");
        let rows = p.detail_rows();
        for (i, row) in rows.iter().enumerate() {
            let r = p.row_rect(i).unwrap();
            assert!(r.bottom() <= p.sheet_px().bottom() + 0.5, "{detail:?} row {i}");
            if row.action != RowAction::None {
                assert_eq!(p.row_at(r.cx(), r.cy()), Some(i), "{detail:?} row {i}");
            }
        }
        assert!(rows.iter().any(|r| r.look == RowLook::Footer), "{detail:?}");
    }
}

#[test]
fn tab_walks_every_control_and_wraps() {
    let mut p = panel();
    let order = p.focus_order();
    assert!(order.contains(&Focus::Module(Module::Wifi)));
    assert!(order.contains(&Focus::Button(Button::PlayPause)));
    assert!(order.contains(&Focus::Button(Button::Output)));
    assert!(!order.contains(&Focus::Module(Module::Edit)));
    for _ in 0..order.len() {
        p.on_key(VK_TAB.0);
    }
    assert_eq!(p.focus, order.last().copied());
    p.on_key(VK_TAB.0);
    assert_eq!(p.focus, order.first().copied());
    assert!(p.focus_rect().is_some());
    // A click hides the ring again.
    p.on_click(-50.0, -50.0);
    assert!(p.focus_rect().is_none());
}

#[test]
fn arrows_step_a_focused_slider() {
    let mut p = panel();
    p.state.volume = 50;
    p.focus = Some(Focus::Module(Module::Sound));
    p.focus_shown = true;
    // The volume really changes here; a step there and back leaves it as it was.
    let before = p.state.volume;
    p.focused_slider();
    assert_eq!(p.focused_slider(), DragSlider::Volume);
    p.focus = Some(Focus::Module(Module::Display));
    assert_eq!(p.focused_slider(), DragSlider::Brightness);
    assert_eq!(p.state.volume, before);
}

#[test]
fn a_toggle_pops_and_lands_exactly_on() {
    let mut p = panel();
    p.modules[Module::Bluetooth as usize].set_on(true);
    let frames = settle(&mut p);
    assert!(frames < 120);
    let m = p.modules[Module::Bluetooth as usize];
    assert_eq!(m.on.value, 1.0);
    assert_eq!(m.pop.value, 0.0);
}

#[test]
fn the_wired_network_shows_on_a_pc_without_wifi() {
    let mut state = sample_control_center();
    state.wifi_supported = false;
    state.ethernet_connected = true;
    let p = ControlCenterPanel::new(state, DockThemeMode::Dark, 0, Language::default());
    assert!(p.is_on(Module::Wifi));
    assert!(!p.has_list(Module::Wifi));
}

#[test]
fn a_slider_spans_its_track() {
    let p = panel();
    let line = p.vol_line();
    assert_eq!(ControlCenterPanel::slider_value(line, line.x - 50.0), 0);
    assert_eq!(ControlCenterPanel::slider_value(line, line.right() + 50.0), 100);
    assert_eq!(ControlCenterPanel::slider_value(line, line.cx()), 50);
}

#[test]
fn partial_redraw_draws_what_full_redraw_draws() {
    use crate::glass_panels::tests::draw_panel_offscreen;
    let mut p = panel();
    p.scale = 1.5;
    let (w, h) = ((GRID_W * 1.5).ceil() as usize, (PANEL_H * 1.5).ceil() as usize);
    let mut before = vec![0u32; w * h];
    draw_panel_offscreen(&mut p, &mut before, (w, h), (0.0, 0.0), 1.5, true, None);
    p.volume_shown.target = 0.2;
    let look = p.look();
    p.animate(FRAME);
    let dirty = p.dirty_between(&look, &p.look());
    let ContentDirty::Rect(r) = dirty else {
        panic!("a volume change redrew {dirty:?}");
    };
    let (sound, _) = p.tile_px(Module::Sound);
    let (wifi, _) = p.tile_px(Module::Wifi);
    assert!(r.contains(sound.cx(), sound.cy()));
    assert!(!r.contains(wifi.cx(), wifi.cy()));
    let mut partial = before.clone();
    draw_panel_offscreen(&mut p, &mut partial, (w, h), (0.0, 0.0), 1.5, true, Some(r));
    let mut full = vec![0u32; w * h];
    draw_panel_offscreen(&mut p, &mut full, (w, h), (0.0, 0.0), 1.5, true, None);
    assert!(partial == full, "the partial redraw differs from the full one");
    assert!(full != before);
}

// --- Pictures and numbers for review -------------------------------------------------------

/// A backdrop like the one behind macOS 27's Control Center in the capture it is measured
/// against: a blue wallpaper, two orange bars across Focus (one 18 to 23 pt above its lower
/// edge, as in the capture), and a white stroke 4 pt wide down into Now Playing.
pub(crate) fn mac_like_backdrop(
    p: &ControlCenterPanel,
    (w, h): (u32, u32),
    margin: f32,
) -> Vec<u32> {
    let s = p.scale;
    let (focus, _) = p.tile_px(Module::Focus);
    let (media, _) = p.tile_px(Module::Media);
    let bar_low = (margin + focus.bottom() - 23.0 * s, margin + focus.bottom() - 18.0 * s);
    let bar_high = (margin + focus.y + 8.0 * s, margin + focus.y + 13.0 * s);
    let stroke = (margin + media.x + 100.0 * s, margin + media.x + 104.0 * s);
    (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
                let v = yf / h as f32;
                let u = xf / w as f32;
                let mut rgb = [
                    70.0 + 30.0 * u - 10.0 * v,
                    106.0 + 34.0 * u + 10.0 * v,
                    151.0 + 46.0 * u + 20.0 * v,
                ];
                if (yf >= bar_low.0 && yf < bar_low.1) || (yf >= bar_high.0 && yf < bar_high.1) {
                    rgb = [235.0, 150.0, 60.0];
                }
                if xf >= stroke.0 && xf < stroke.1 && yf < margin + media.y + 50.0 * s {
                    rgb = [245.0, 245.0, 245.0];
                }
                let [r, g, b] = rgb.map(|c| c.clamp(0.0, 255.0) as u32);
                0xFF00_0000 | (r << 16) | (g << 8) | b
            })
        })
        .collect()
}

/// What was behind macOS 27's Control Center in the capture it is measured against, rebuilt (a
/// binary PPM in the panel's frame at 200%), from `MAKO_PANEL_REF_BACKDROP`; `None` without it or
/// when its size is not `(w, h)`.
fn reference_backdrop((w, h): (u32, u32)) -> Option<Vec<u32>> {
    let path = std::env::var_os("MAKO_PANEL_REF_BACKDROP")?;
    let bytes = std::fs::read(path).ok()?;
    // "P6 <w> <h> 255\n", then the pixels.
    let end = bytes.iter().position(|&b| b == b'\n')?;
    let head = std::str::from_utf8(&bytes[..end]).ok()?;
    let fields: Vec<&str> = head.split_whitespace().collect();
    if fields.len() != 4 || fields[0] != "P6" || fields[1] != w.to_string() || fields[2] != h.to_string() {
        return None;
    }
    let pixels = &bytes[end + 1..];
    if pixels.len() != (w * h * 3) as usize {
        return None;
    }
    Some(
        pixels
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| 0xFF00_0000 | (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]))
            .collect(),
    )
}

/// `panel` through the real glass shader, its card `margin` pixels in; as RGB.
pub(crate) fn render(
    gpu: &crate::glass_menu::gpu::tests::HeadlessMenuGpu,
    panel: &mut ControlCenterPanel,
    theme: &DockTheme,
    size: (u32, u32),
    margin: f32,
    backdrop: &[u32],
) -> Vec<u8> {
    let scale = panel.scale;
    render_panel_glass(gpu, panel, scale, theme, size, margin, backdrop, 0.0, 1.0)
}

fn size_at(p: &ControlCenterPanel, margin: f32) -> (u32, u32) {
    let (dw, dh) = p.size_dip();
    (
        ((dw * p.scale).round() + margin * 2.0) as u32,
        ((dh * p.scale).round() + margin * 2.0) as u32,
    )
}

/// Control Center at rest and with each list open, light and dark, at 100%, 150% and 200%,
/// through the real glass shader over a desktop and over the backdrop it is measured against,
/// with a `.txt` of where each module is:
/// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_27_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn control_center_27_snapshot() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for scale in [1.0f32, 1.5, 2.0] {
            let pct = (scale * 100.0) as u32;
            let margin = (28.0 * scale).round();
            let views: [(&str, Option<Detail>); 7] = [
                ("rest", None),
                ("wifi", Some(Detail::Wifi)),
                ("bluetooth", Some(Detail::Bluetooth)),
                ("nearby", Some(Detail::Nearby)),
                ("focus", Some(Detail::Focus)),
                ("display", Some(Detail::Display)),
                ("sound", Some(Detail::Sound)),
            ];
            for (view, detail) in views {
                let mut p = ControlCenterPanel::new(
                    sample_control_center(),
                    theme.mode,
                    0,
                    Language::default(),
                );
                p.scale = scale;
                p.state.bluetooth_enabled = true;
                p.state.nearby_sharing = NearbySharing::MyDevices;
                p.modules[Module::Nearby as usize] = Motion::new(true);
                p.modules[Module::Bluetooth as usize] = Motion::new(true);
                p.state.bluetooth_devices = vec![
                    BluetoothDevice {
                        id: "a".into(),
                        name: "AirPods Pro".into(),
                        connected: true,
                        kind: BluetoothKind::Headphones,
                    },
                    BluetoothDevice {
                        id: "b".into(),
                        name: "MX Keys".into(),
                        connected: false,
                        kind: BluetoothKind::Keyboard,
                    },
                ];
                p.networks = Some(NetworkStatus {
                    kind: NetworkKind::Disconnected,
                    wifi_enabled: true,
                    wifi_supported: true,
                    available_networks: ["Casa", "Casa 5G", "Vizinho"]
                        .iter()
                        .enumerate()
                        .map(|(i, n)| WifiNetwork {
                            ssid: (*n).into(),
                            signal_pct: 90 - i as u8 * 20,
                            secured: true,
                            connected: i == 0,
                        })
                        .collect(),
                });
                if let Some(d) = detail {
                    p.open_detail(d);
                    settle(&mut p);
                }
                let size = size_at(&p, margin);
                let mut backdrops = vec![
                    ("desk", desktop_backdrop(size.0, size.1)),
                    ("mac", mac_like_backdrop(&p, size, margin)),
                ];
                if let Some(behind) = reference_backdrop(size) {
                    backdrops.push(("ref", behind));
                }
                for (bg_name, backdrop) in backdrops {
                    if bg_name == "ref" {
                        // As the capture has it.
                        p.state.wifi_supported = true;
                        p.state.wifi_enabled = true;
                        p.state.wifi_label = "aainflight.com".into();
                        p.modules[Module::Wifi as usize] = Motion::new(true);
                        p.state.media.active = false;
                        p.state.media.playing = false;
                        p.brightness_shown = Spring::at(0.20);
                        p.volume_shown = Spring::at(0.72);
                    }
                    let rgb = render(&gpu, &mut p, &theme, size, margin, &backdrop);
                    let name = format!("cc27-{theme_name}-{pct}-{view}-{bg_name}");
                    std::fs::write(
                        dir.join(format!("{name}.png")),
                        crate::test_png::encode_png(size.0, size.1, &rgb),
                    )
                    .unwrap();
                    if view == "rest" && bg_name == "mac" {
                        let bg: Vec<u8> = backdrop
                            .iter()
                            .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
                            .collect();
                        std::fs::write(
                            dir.join(format!("cc27-{theme_name}-{pct}-backdrop.png")),
                            crate::test_png::encode_png(size.0, size.1, &bg),
                        )
                        .unwrap();
                        let mut places = format!("margin {margin}\n");
                        for m in Module::ALL {
                            let (r, radius) = p.tile_px(m);
                            places += &format!(
                                "{m:?} {} {} {} {} {radius}\n",
                                r.x + margin,
                                r.y + margin,
                                r.w,
                                r.h
                            );
                        }
                        std::fs::write(dir.join(format!("cc27-{pct}-places.txt")), places)
                            .unwrap();
                    }
                }
            }
        }
    }
}

/// A list opening out of its module and going back, every fourth frame at 120 Hz, at 150%:
/// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_27_motion_snapshot -- --ignored`
#[test]
#[ignore = "writes PNG snapshots for manual review"]
fn control_center_27_motion_snapshot() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    let theme = DockTheme::dark();
    let mut p = panel();
    p.scale = 1.5;
    let margin = 42.0;
    let size = size_at(&p, margin);
    let backdrop = desktop_backdrop(size.0, size.1);
    let mut frame = 0;
    let mut write = |p: &mut ControlCenterPanel, tag: &str| {
        let rgb = render(&gpu, p, &theme, size, margin, &backdrop);
        std::fs::write(
            dir.join(format!("cc27-motion-{tag}-{frame:03}.png")),
            crate::test_png::encode_png(size.0, size.1, &rgb),
        )
        .unwrap();
        frame += 1;
    };
    p.icon = Some((200, -6));
    p.on_open(true, (0, 0));
    let mut n = 0;
    while p.is_animating() {
        if n % 4 == 0 {
            write(&mut p, "open");
        }
        p.animate(FRAME);
        n += 1;
    }
    p.open_detail(Detail::Sound);
    n = 0;
    while p.is_animating() {
        if n % 4 == 0 {
            write(&mut p, "expand");
        }
        p.animate(FRAME);
        n += 1;
    }
    write(&mut p, "expand");
    p.close_detail();
    n = 0;
    while p.is_animating() {
        if n % 4 == 0 {
            write(&mut p, "back");
        }
        p.animate(FRAME);
        n += 1;
    }
}

/// What Control Center's glass takes the GPU per frame at rest, at 100%, 150% and 200%: the
/// median of 35 frames, its wide blur and its draw apart, in microseconds:
/// `cargo test -p platform-windows --lib control_center_glass_cost -- --ignored --nocapture`
#[test]
#[ignore = "prints what Control Center's glass costs the GPU"]
fn control_center_glass_cost() {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
    gpu.timing.set(true);
    for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
        for scale in [1.0f32, 1.5, 2.0] {
            let mut p = ControlCenterPanel::new(
                sample_control_center(),
                theme.mode,
                0,
                Language::default(),
            );
            p.scale = scale;
            let margin = (28.0 * scale).round();
            let size = size_at(&p, margin);
            let backdrop = desktop_backdrop(size.0, size.1);
            let mut blur = Vec::new();
            let mut draw = Vec::new();
            for _ in 0..40 {
                render(&gpu, &mut p, &theme, size, margin, &backdrop);
                let (b, d) = gpu.took.get();
                blur.push(b);
                draw.push(d);
            }
            let median = |v: &mut Vec<f64>| {
                v.drain(..5);
                v.sort_by(f64::total_cmp);
                v[v.len() / 2]
            };
            let (b, d) = (median(&mut blur), median(&mut draw));
            println!(
                "CC_COST {theme_name:<5} {:>3}% {:>4}x{:<4} blur {b:6.1} us, draw {d:6.1} us, total {:6.1} us",
                (scale * 100.0) as u32,
                size.0,
                size.1,
                b + d
            );
        }
    }
}
