    use super::*;
use super::agenda::*;
use super::battery::*;
use super::clock::*;
use super::dialogs::*;
use super::network::*;
use super::now_playing::*;
use super::spotlight::*;
use super::tray::*;
    use shell_core::{AudioDevice, MediaPlaybackState};
    use std::path::PathBuf;

    /// One frame at 120 Hz.
    pub(in crate::glass_panels) const FRAME: f32 = 1.0 / 120.0;

    /// Steps `fade` a frame at a time until it stops, returning the opacity of every frame.
    fn play(mut fade: PanelFade) -> (PanelFade, Vec<f32>) {
        let mut alphas = vec![fade.alpha()];
        for _ in 0..240 {
            fade = fade.advanced(FRAME);
            alphas.push(fade.alpha());
            if !fade.is_running() {
                return (fade, alphas);
            }
        }
        panic!("the fade never ended");
    }

    #[test]
    fn panel_fades_in_from_clear_to_opaque_and_then_stops_drawing() {
        let (end, alphas) = play(PanelFade::Opening(0.0));
        assert!(matches!(end, PanelFade::Shown));
        assert!(alphas[0] < 0.01, "starts clear: {}", alphas[0]);
        assert!((alphas.last().unwrap() - 1.0).abs() < 1e-6);
        assert!(
            alphas.windows(2).all(|pair| pair[1] >= pair[0]),
            "{alphas:?}"
        );
        // The menus' fade: about 220 ms at 120 Hz.
        let frames = alphas.len() - 1;
        assert!((26..=28).contains(&frames), "{frames} frames");
    }

    #[test]
    fn panel_fades_out_from_wherever_its_fade_in_got_to() {
        for opened_for in [0.0, 0.05, 0.11, 0.2, OPEN_FADE_DURATION] {
            let fade = PanelFade::Opening(0.0).advanced(opened_for);
            let closing = fade.closing_from();
            assert!(
                (closing.alpha() - fade.alpha()).abs() < 1e-4,
                "after {opened_for} s the fade out jumps from {} to {}",
                fade.alpha(),
                closing.alpha()
            );
            let (end, alphas) = play(closing);
            assert!(matches!(end, PanelFade::Closing(_)) && !end.is_running());
            assert!(alphas.last().unwrap().abs() < 1e-6, "ends clear");
            assert!(
                alphas.windows(2).all(|pair| pair[1] <= pair[0]),
                "{alphas:?}"
            );
        }
        // A panel fully shown fades out over the menus' 120 ms.
        let (_, alphas) = play(PanelFade::Shown.closing_from());
        assert!((alphas[0] - 1.0).abs() < 1e-6);
        assert!(
            (14..=16).contains(&(alphas.len() - 1)),
            "{} frames",
            alphas.len() - 1
        );
    }

    pub(in crate::glass_panels) fn sample_control_center() -> ControlCenterState {
        ControlCenterState {
            wifi_enabled: true,
            wifi_label: "Ethernet Conectado".into(),
            wifi_supported: true,
            ethernet_connected: false,
            bluetooth_available: true,
            bluetooth_enabled: false,
            dnd_enabled: false,
            brightness: Some(72),
            volume: 64,
            muted: false,
            audio_devices: vec![AudioDevice {
                id: "spk".into(),
                name: "Alto-falantes (G06-BT)".into(),
                is_default: true,
            }],
            media: MediaPlaybackState {
                active: true,
                playing: true,
                title: "10 Hours Soothing Rain on a Tin Roof".into(),
                artist: "Soothing Rain".into(),
                thumbnail: None,
            },
            ..ControlCenterState::default()
        }
    }

    /// Steps the panel's animations a frame at a time until they settle; the frames it took.
    pub(in crate::glass_panels) fn settle(panel: &mut dyn GlassPanelController) -> usize {
        for frame in 1..=600 {
            panel.animate(FRAME);
            if !panel.is_animating() {
                return frame;
            }
        }
        panic!("the panel never settled");
    }

    #[test]
    fn a_flow_curve_overshoots_a_little_and_lands_exactly() {
        for params in [
            ControlCenterPanel::FLOW_HEIGHT,
            ControlCenterPanel::FLOW_WIDTH,
        ] {
            let samples: Vec<f32> = (0..=650)
                .map(|ms| flow_curve(ms as f32 / 1000.0, params))
                .collect();
            assert_eq!(samples[0], 0.0);
            let peak = samples.iter().copied().fold(0.0f32, f32::max);
            assert!((1.01..1.04).contains(&peak), "{params:?} peaks at {peak}");
            assert_eq!(flow_curve(ControlCenterPanel::FLOW_SETTLE, params), 1.0);
            let worst = samples
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 0.02, "{params:?} jumps {worst} in 1 ms");
        }
    }

    #[test]
    fn a_panel_gathering_stays_opaque_then_fades_out_with_its_motion() {
        let (end, alphas) = play(PanelFade::Gathering {
            elapsed: 0.0,
            duration: ControlCenterPanel::GATHER,
            fades: true,
        });
        assert!(!end.is_running());
        assert_eq!(alphas[0], 1.0);
        assert_eq!(*alphas.last().unwrap(), 0.0);
        let half = alphas.len() / 2;
        assert!(alphas[..half].iter().all(|&a| a == 1.0), "{alphas:?}");
        assert!(
            alphas.windows(2).all(|pair| pair[1] <= pair[0]),
            "{alphas:?}"
        );
    }

    #[test]
    fn the_clock_ticks_once_a_second_just_past_its_turn() {
        assert_eq!(ms_to_next_second(0), 1000 + SECOND_SLACK_MS);
        assert_eq!(ms_to_next_second(990), 10 + SECOND_SLACK_MS);
        // A reading a touch early (the timer fired just before the turn) waits only a moment.
        assert_eq!(ms_to_next_second(999), 1 + SECOND_SLACK_MS);
        assert_eq!(ms_to_next_second(1500), 1 + SECOND_SLACK_MS);
    }

    /// `panel` drawn at 1x with the pointer at `pointer`: its pixels, and the boxes it asked
    /// about the pointer being over.
    /// Renders a compact `264×158` pill confirmation alert on CPU (zero GPU) into premul BGRA.
    pub(crate) fn render_compact_alert_cpu_bgra(
        title: &str,
        body: &str,
        confirm_label: &str,
        cancel_label: &str,
        confirm_rgb: (u8, u8, u8),
        scale: f32,
        dark: bool,
    ) -> (usize, usize, Vec<u32>) {
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        let mut panel = ConfirmPanel {
            title: title.to_string(),
            body: body.to_string(),
            confirm_label: confirm_label.to_string(),
            cancel_label: cancel_label.to_string(),
            destructive: false,
            confirm_rgb_override: Some(confirm_rgb),
            compact_pill: true,
            other_label: String::new(),
            confirmed: false,
            other: false,
            focus_idx: 1,
            pressed: None,
            ok_btn: zero,
            cancel_btn: zero,
            other_btn: zero,
        };
        let (dw, dh) = panel.size_dip();
        let (w, h) = ((dw * scale).round() as usize, (dh * scale).round() as usize);
        let mut buf = vec![0u32; w * h];
        let r = mako_ui::geom::RectF::new(0.0, 0.0, w as f32, h as f32);
        let rad = 26.0 * scale;
        let bg = if dark { 0xEC_242428 } else { 0xEE_F4F4F8 };
        let mut bg_canvas = mako_ui::Canvas::new(&mut buf, w, h);
        bg_canvas.fill_rounded_rect(r, rad, bg);
        bg_canvas.stroke_rounded_rect_specular(
            r,
            rad,
            if dark { 0x48_FFFFFF } else { 0xC8_FFFFFF },
            if dark { 0x18_FFFFFF } else { 0x20_000000 },
        );
        let mut fonts = PanelFonts::new(scale);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            scale,
            dark,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip: None,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, None);
        (w, h, buf)
    }

    fn drawn_with_pointer(
        panel: &mut dyn GlassPanelController,
        pointer: Option<(f32, f32)>,
    ) -> (Vec<u32>, Vec<UiRect>) {
        let (dw, dh) = panel.size_dip();
        let (w, h) = (dw.round() as usize, dh.round() as usize);
        let mut buf = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(1.0);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            scale: 1.0,
            dark: true,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip: None,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, pointer);
        let hot = canvas.hot;
        (buf, hot)
    }

    #[test]
    fn a_pointer_moving_over_the_same_things_changes_nothing_a_panel_drew() {
        let centre = |r: &UiRect| (r.cx(), r.cy());
        let mut panels: Vec<Box<dyn GlassPanelController>> = vec![
            Box::new(BatteryPanel::new(
                BatteryStatus::default(),
                Language::default(),
            )),
            Box::new(NetworkPanel::new(
                NetworkStatus::default(),
                Language::default(),
            )),
        ];
        for panel in &mut panels {
            let panel = panel.as_mut();
            let (away, zones) = drawn_with_pointer(panel, None);
            assert!(!zones.is_empty(), "the panel shows the pointer somewhere");
            // Clear of every box, wherever: the same drawing, and known to be without drawing.
            let (dw, dh) = panel.size_dip();
            let clear: Vec<(f32, f32)> = [(0.5, 0.5), (dw - 0.5, 0.5), (0.5, dh - 0.5)]
                .into_iter()
                .filter(|&(x, y)| zones.iter().all(|r| !r.contains(x, y)))
                .collect();
            assert!(!clear.is_empty());
            for &at in &clear {
                assert!(hover_draws_alike(&zones, None, Some(at)));
                assert!(drawn_with_pointer(panel, Some(at)).0 == away);
            }
            // Onto a box and about inside it: one new drawing, then the same one again.
            let zone = zones[zones.len() - 1];
            let (cx, cy) = centre(&zone);
            assert!(!hover_draws_alike(&zones, None, Some((cx, cy))));
            let (over, over_zones) = drawn_with_pointer(panel, Some((cx, cy)));
            assert!(over != away, "the pointer shows over the box");
            let nearby = (cx + 1.0, cy + 1.0);
            assert!(hover_draws_alike(&over_zones, Some((cx, cy)), Some(nearby)));
            assert!(drawn_with_pointer(panel, Some(nearby)).0 == over);
        }
    }

    #[test]
    fn scrubbing_finds_the_bar_item_under_the_pointer_but_not_the_open_one() {
        use shell_core::menu_bar::TopBarSystemItem;
        let battery = TopBarItemId::Right(TopBarSystemItem::Battery);
        let network = TopBarItemId::Right(TopBarSystemItem::Network);
        let targets = [
            BarScrubTarget {
                item_id: battery,
                screen_rect: ScreenRect::new(100, 0, 40, 24),
            },
            BarScrubTarget {
                item_id: network,
                screen_rect: ScreenRect::new(140, 0, 40, 24),
            },
        ];
        assert_eq!(
            scrub_target_at(&targets, Some(battery), (150, 10)),
            Some(network)
        );
        assert_eq!(scrub_target_at(&targets, Some(battery), (110, 10)), None);
        assert_eq!(scrub_target_at(&targets, Some(battery), (150, 40)), None);
    }

    #[test]
    fn scrub_capable_panels_request_no_idle_timer() {
        let battery = BatteryPanel::new(BatteryStatus::default(), Language::default());
        assert!(battery.supports_scrub());
        assert_eq!(battery.wants_timer_ms(), None);

        let network = NetworkPanel::new(NetworkStatus::default(), Language::default());
        assert!(network.supports_scrub());
        assert_eq!(network.wants_timer_ms(), None);
    }

    #[test]
    fn a_critically_damped_spring_never_overshoots() {
        let mut spring = Spring::at(0.0);
        spring.target = 1.0;
        for _ in 0..240 {
            spring.step(FRAME, 420.0, 1.0);
            assert!(spring.value <= 1.0 + 1e-4, "{}", spring.value);
        }
        assert!(!spring.is_moving());
        assert_eq!(spring.value, 1.0);
    }

    #[test]
    fn network_panel_on_a_wired_pc_has_no_wifi_switch() {
        let status = NetworkStatus {
            kind: NetworkKind::Ethernet,
            ..NetworkStatus::default()
        };
        assert!(!status.wifi_supported);
        let panel = NetworkPanel::new(status, Language::default());
        assert_eq!(panel.size_dip(), (300.0, 116.0));
    }

    /// A desktop-like backdrop `w` x `h`: a sunset wallpaper above, a dark and a white window
    /// with lines of text below.
    pub(in crate::glass_panels) fn desktop_backdrop(w: u32, h: u32) -> Vec<u32> {
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = if v < 0.45 {
                        // A wallpaper: a sunset sweep with a bright blob.
                        let blob = (-((u - 0.7).powi(2) + (v - 0.2).powi(2)) * 18.0).exp();
                        (
                            (70.0 + 170.0 * u + 40.0 * blob) as u32,
                            (60.0 + 60.0 * v + 120.0 * blob) as u32,
                            (190.0 - 120.0 * u + 30.0 * blob) as u32,
                        )
                    } else if u < 0.5 {
                        if line { (206, 210, 218) } else { (30, 31, 34) }
                    } else if line {
                        (32, 32, 32)
                    } else {
                        (255, 255, 255)
                    };
                    0xFF00_0000 | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
                })
            })
            .collect()
    }

    /// The clock reading `year`-`month`-`day` `hour`:`minute`:`second`, a Tuesday.
    fn clock_at(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> LocalClockNow {
        LocalClockNow {
            year,
            month,
            day,
            weekday_sun0: 2,
            hour,
            minute,
            second,
            millisecond: 0,
        }
    }

    /// The calendar at 09:41:07 on Tuesday 8 December 2026, at `scale`, opened from a clock
    /// `clock_x` DIPs across its card: the card sits at (1000, 40) on screen, 4 DIPs under the
    /// bar.
    fn calendar_from_clock(clock_x: f32, scale: f32, animated: bool) -> ClockCalendarPanel {
        let now = clock_at(2026, 12, 8, 9, 41, 7);
        let mut panel = ClockCalendarPanel::at(Language::default(), true, now);
        panel.scale = scale;
        let card = (1000, 40);
        panel.pour = CardPour::new(Some((
            card.0 + (clock_x * scale).round() as i32,
            card.1 - (4.0 * scale).round() as i32,
        )));
        panel.on_open(animated, card);
        panel
    }

    fn tile_bounds(t: &GlassTile) -> [f32; 4] {
        [
            t.center[0] - t.half_size[0],
            t.center[1] - t.half_size[1],
            t.center[0] + t.half_size[0],
            t.center[1] + t.half_size[1],
        ]
    }

    /// How opaque each of the calendar's rows is now, top to bottom.
    fn calendar_ink(panel: &ClockCalendarPanel) -> Vec<f32> {
        (0..ClockCalendarPanel::BANDS)
            .map(|band| {
                let order = band as f32 / (ClockCalendarPanel::BANDS - 1) as f32;
                panel.pour.content(order, panel.scale).0
            })
            .collect()
    }

    #[test]
    fn calendar_pours_out_of_the_clock_and_lands_on_its_card() {
        let scale = 1.5;
        let mut panel = calendar_from_clock(250.0, scale, true);
        let rest = panel.rest();
        let (w, h) = (rest.half_size[0] * 2.0, rest.half_size[1] * 2.0);
        assert!(panel.is_animating());
        let first = panel.glass_body().expect("the glass pours out");
        let drop = ControlCenterPanel::DROP * 0.5 * scale;
        assert!(
            (first.center[0] - 250.0 * scale).abs() < 1.0,
            "under the clock: {first:?}"
        );
        assert!(
            first.center[1] < 8.0 * scale,
            "at the bar's edge: {first:?}"
        );
        assert!(
            (first.half_size[0] - drop).abs() < 0.01 && (first.half_size[1] - drop).abs() < 0.01,
            "a droplet: {first:?}"
        );
        // Nothing shows before the glass has room for it.
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 0.0));
        // The window leaves room around the card for its shadow, which the overshoot stays in.
        let room = 28.0 * scale;
        let mut last = first;
        let mut frames = 0;
        let mut tall_first = false;
        let mut top_first = false;
        while let Some(body) = panel.glass_body() {
            let [l, t, r, b] = tile_bounds(&body);
            assert!(
                l >= -room && t >= -room && r <= w + room && b <= h + room,
                "leaves the window: {body:?}"
            );
            assert!(body.radius <= body.half_size[0].min(body.half_size[1]) + 0.01);
            let moved = tile_bounds(&body)
                .iter()
                .zip(tile_bounds(&last))
                .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(moved < 40.0 * scale, "jumps {moved} px in one frame");
            tall_first |=
                body.half_size[1] / rest.half_size[1] > body.half_size[0] / rest.half_size[0] + 0.2;
            let ink = calendar_ink(&panel);
            top_first |= ink[0] > 0.5 && ink[ClockCalendarPanel::BANDS - 1] == 0.0;
            last = body;
            panel.animate(FRAME);
            frames += 1;
            assert!(frames < 600, "never lands");
        }
        assert!(tall_first, "grows tall before it grows wide");
        assert!(top_first, "its rows appear from the top");
        // It lands where the window draws the card: nothing jumps as it takes over.
        let landed = tile_bounds(&last);
        for (a, b) in landed.iter().zip([0.0, 0.0, w, h]) {
            assert!((a - b).abs() < 1.0, "lands at {landed:?}, rests at {w}x{h}");
        }
        assert!((last.radius - rest.radius).abs() < 1.0, "{last:?}");
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 1.0));
        assert_eq!(panel.pour.content(1.0, scale), (1.0, 0.0));
        // Today's mark popped as its row came in; then everything rests.
        assert!(panel.today_shown);
        settle(&mut panel);
        assert!(panel.glass_body().is_none());
        assert!(!panel.is_animating());
    }

    #[test]
    fn calendar_opened_by_scrubbing_shows_at_once() {
        let panel = calendar_from_clock(250.0, 1.5, false);
        assert!(!panel.is_animating());
        assert!(panel.glass_body().is_none());
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 1.0));
    }

    /// How far apart two points (or two sizes) are.
    fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    #[test]
    fn calendar_gathers_back_into_the_clock_without_a_jump() {
        let scale = 1.5;
        // Closed at rest, and halfway out.
        for opened_frames in [None, Some(30)] {
            let mut panel = calendar_from_clock(250.0, scale, true);
            match opened_frames {
                None => {
                    settle(&mut panel);
                }
                Some(frames) => (0..frames).for_each(|_| panel.animate(FRAME)),
            }
            let before = panel.pour.shape(panel.rest(), scale);
            let duration = panel.on_close().expect("the calendar gathers back");
            assert_eq!(duration, ControlCenterPanel::GATHER);
            let body = panel.glass_body().expect("its glass gathers");
            assert!(
                distance(body.center, before.center) < 0.01
                    && distance(body.half_size, before.half_size) < 0.01,
                "jumps as it closes ({opened_frames:?}): {body:?} from {before:?}"
            );
            let mut ink = calendar_ink(&panel);
            let mut elapsed = 0.0;
            while elapsed < duration {
                panel.animate(FRAME);
                elapsed += FRAME;
                let now = calendar_ink(&panel);
                for (band, (a, b)) in now.iter().zip(&ink).enumerate() {
                    assert!(a <= b, "row {band} comes back as it closes");
                }
                ink = now;
            }
            // A droplet under the clock, which the top bar takes in, its content gone.
            let end = panel.glass_body().expect("still glass as it ends");
            let drop_end = ControlCenterPanel::DROP_END * 0.5 * scale;
            assert!(
                (end.half_size[0] - drop_end).abs() < 0.01
                    && (end.half_size[1] - drop_end).abs() < 0.01,
                "{end:?}"
            );
            assert!((end.center[0] - 250.0 * scale).abs() < 1.0, "{end:?}");
            assert!(end.center[1] < 10.0 * scale, "{end:?}");
            assert!(ink.iter().all(|&ink| ink == 0.0), "{ink:?}");
            assert!(!panel.is_animating());
        }
    }

    #[test]
    fn calendar_months_slide_and_settle_on_one_page() {
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        let pages = |p: &ClockCalendarPanel| {
            p.pages
                .iter()
                .map(|page| (page.year, page.month))
                .collect::<Vec<_>>()
        };
        assert_eq!(pages(&panel), [(2026, 12)]);
        // On, over the year's end: December leaves to the left as January comes from the right.
        assert!(matches!(panel.on_key(VK_NEXT.0), PanelAction::Redraw));
        assert_eq!((panel.view_year, panel.view_month), (2027, 1));
        assert_eq!(pages(&panel), [(2026, 12), (2027, 1)]);
        assert_eq!(
            (panel.pages[0].slide.target, panel.pages[1].slide.value),
            (-1.0, 1.0)
        );
        let frames = settle(&mut panel);
        assert!(frames < 120, "turns in {frames} frames");
        assert_eq!(pages(&panel), [(2027, 1)]);
        assert_eq!(panel.pages[0].slide.value, 0.0);
        // Back, then on again before it lands: January comes back from where it is.
        assert!(matches!(panel.on_key(VK_PRIOR.0), PanelAction::Redraw));
        assert_eq!(pages(&panel), [(2027, 1), (2026, 12)]);
        assert_eq!(panel.pages[1].slide.value, -1.0);
        (0..8).for_each(|_| panel.animate(FRAME));
        let january = panel.pages[0].slide;
        assert!(
            january.value > 0.05 && january.value < 0.95,
            "January leaving to the right: {january:?}"
        );
        panel.on_key(VK_NEXT.0);
        let back = *panel.pages.last().unwrap();
        assert_eq!((back.year, back.month), (2027, 1));
        assert_eq!((back.slide.value, back.slide.target), (january.value, 0.0));
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2027, 1)]);
        // Turning fast, no more than three months slide at once; it lands on the last.
        for _ in 0..6 {
            panel.on_key(VK_NEXT.0);
            panel.animate(FRAME);
            assert!(panel.pages.len() <= 3);
        }
        assert_eq!((panel.view_year, panel.view_month), (2027, 7));
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2027, 7)]);
        // Home comes back to this month, from the left, and pops today's mark.
        assert!(matches!(panel.on_key(VK_HOME.0), PanelAction::Redraw));
        assert_eq!(panel.pages.last().unwrap().slide.value, -1.0);
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2026, 12)]);
        // Already there, it only pops.
        panel.on_key(VK_HOME.0);
        assert_eq!(pages(&panel), [(2026, 12)]);
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        // Escape closes; the arrows do nothing, the calendar opening only on a click.
        assert!(!panel.supports_scrub());
        assert!(matches!(
            panel.on_key(VK_ESCAPE.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert!(matches!(panel.on_key(VK_LEFT.0), PanelAction::None));
        assert!(matches!(panel.on_key(VK_RIGHT.0), PanelAction::None));
    }

    #[test]
    fn calendar_clock_rolls_its_changed_digits_and_settles() {
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        // The same second read again changes nothing, and draws nothing.
        let mut same = clock_at(2026, 12, 8, 9, 41, 7);
        same.millisecond = 400;
        assert!(!panel.tick(same));
        assert!(!panel.is_animating());
        assert!(panel.tick(clock_at(2026, 12, 8, 9, 41, 8)));
        assert_eq!(
            (panel.time_from.as_str(), panel.time_text.as_str()),
            ("09:41:07", "09:41:08")
        );
        assert_eq!(panel.roll, 0.0);
        // It draws only while the digit rolls: under a third of each second at 120 Hz.
        let frames = settle(&mut panel);
        assert!(frames <= 30, "rolls in {frames} frames");
        assert_eq!(panel.roll, ClockCalendarPanel::ROLL_TIME);
        // Midnight: today's mark moves on with a pop.
        assert!(panel.tick(clock_at(2026, 12, 9, 0, 0, 0)));
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        // A 12-hour clock changing length rolls as a whole.
        let ten = clock_at(2026, 12, 8, 9, 59, 59);
        let mut twelve = ClockCalendarPanel::at(Language::default(), false, ten);
        assert!(twelve.tick(clock_at(2026, 12, 8, 10, 0, 0)));
        assert_eq!(
            (twelve.time_from.as_str(), twelve.time_text.as_str()),
            ("9:59:59 AM", "10:00:00 AM")
        );
    }

    #[test]
    fn calendar_buttons_sit_apart_light_up_and_settle() {
        for scale in [1.0, 1.5, 2.0] {
            let panel = calendar_from_clock(250.0, scale, false);
            let (w, h) = (
                ClockCalendarPanel::WIDTH * scale,
                ClockCalendarPanel::HEIGHT * scale,
            );
            for (i, a) in CalButton::ALL.into_iter().enumerate() {
                let r = panel.button_rect(a);
                assert!(
                    r.x >= 0.0 && r.y >= 0.0 && r.right() <= w && r.bottom() <= h,
                    "{a:?} leaves the card at {scale}x"
                );
                assert_eq!(panel.button_at(r.cx(), r.cy()), Some(a));
                for b in CalButton::ALL.into_iter().skip(i + 1) {
                    let o = panel.button_rect(b);
                    assert!(
                        r.right() <= o.x
                            || o.right() <= r.x
                            || r.bottom() <= o.y
                            || o.bottom() <= r.y,
                        "{a:?} overlaps {b:?} at {scale}x"
                    );
                }
            }
            // The six weeks end above the footer.
            let grid_bottom =
                (ClockCalendarPanel::GRID_Y + 6.0 * ClockCalendarPanel::ROW_H) * scale;
            assert!(grid_bottom <= panel.button_rect(CalButton::Notifications).y);
        }
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        let today = panel.button_rect(CalButton::Today);
        panel.on_hover(Some((today.cx(), today.cy())));
        assert_eq!(panel.buttons[CalButton::Today as usize].hover.target, 1.0);
        assert!(panel.is_animating());
        assert!(matches!(
            panel.on_click(today.cx(), today.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.buttons[CalButton::Today as usize].press.target, 1.0);
        assert!(panel.today_pop.is_moving());
        // The arrows kick the way they turn.
        let next = panel.button_rect(CalButton::Next);
        panel.on_click(next.cx(), next.cy());
        assert!(panel.buttons[CalButton::Next as usize].pop.velocity > 0.0);
        panel.on_drag_end();
        panel.on_hover(None);
        settle(&mut panel);
        assert!(
            panel
                .buttons
                .iter()
                .all(|m| m.hover.value == 0.0 && m.press.value == 0.0 && m.pop.value == 0.0)
        );
        // Between the buttons, a click does nothing.
        assert!(matches!(panel.on_click(1.0, 1.0), PanelAction::None));
    }

    #[test]
    fn calendar_draws_in_every_state() {
        // Opening, a month sliding, the seconds rolling and closing, at 1x and 1.5x, in light
        // and dark: drawn offscreen, never a window.
        for scale in [1.0, 1.5] {
            for dark in [false, true] {
                let mut panel = calendar_from_clock(250.0, scale, true);
                for _ in 0..30 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
                settle(&mut panel);
                panel.on_key(VK_NEXT.0);
                panel.tick(clock_at(2026, 12, 8, 9, 41, 8));
                for _ in 0..6 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
                settle(&mut panel);
                panel.on_close();
                for _ in 0..12 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
            }
        }
    }

    /// `panel` as it is now at `scale`, drawn through the real glass shader over `backdrop`
    /// as its window draws it: its card `margin` pixels in from the top-left, or the shape its
    /// glass pours out or gathers back as, at `alpha` opacity; as RGB.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::glass_panels) fn render_panel_glass(
        gpu: &crate::glass_menu::gpu::tests::HeadlessMenuGpu,
        panel: &mut dyn GlassPanelController,
        scale: f32,
        theme: &DockTheme,
        (w, h): (u32, u32),
        margin: f32,
        backdrop: &[u32],
        standard: f32,
        alpha: f32,
    ) -> Vec<u8> {
        let (dw, dh) = panel.size_dip();
        let (cw, ch) = ((dw * scale).round(), (dh * scale).round());
        let shaped = panel.glass_body();
        let mut body = shaped.unwrap_or(GlassTile {
            center: [cw * 0.5, ch * 0.5],
            half_size: [cw * 0.5, ch * 0.5],
            radius: (panel.corner_radius_dip() * scale).round(),
            lift: 0.0,
        });
        let mut alpha = alpha;
        if let Some(shrink) = panel.glass_shrink() {
            body = shrink.body(body);
            alpha *= shrink.alpha;
        }
        body.center = body.center.map(|at| at + margin);
        let area = [margin, margin, cw, ch];
        let reach = reach_of(panel);
        let (ink, behind) =
            crate::launcher::snapshots::behind_in(backdrop, (w, h), area, theme, reach);
        let mut foreground = vec![0u32; (w * h) as usize];
        let mut fonts = PanelFonts::new(scale);
        {
            let mut canvas = PanelCanvas {
                buf: &mut foreground,
                w: w as usize,
                h: h as usize,
                ox: margin,
                oy: margin,
                scale,
                dark: ink.light_text,
                fonts: &mut fonts,
                accent: xrgb_to_rgb(MenuPalette::for_dock_theme(theme).accent),
                ink: 1.0,
                // Content shows only inside the glass while it pours out or gathers back.
                clip: shaped.map(|_| tile_bounds(&body)),
                hot: Vec::new(),
            };
            panel.draw(&mut canvas, None);
        }
        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let count = panel.glass_tiles(&mut tiles).min(MAX_GLASS_TILES);
        for tile in &mut tiles[..count] {
            tile.center[0] += margin;
            tile.center[1] += margin;
        }
        let frame = compute_fade_morph_frame(
            body.center[0],
            body.center[1],
            body.half_size[0] * 2.0,
            body.half_size[1] * 2.0,
            body.radius.min(body.half_size[0]).min(body.half_size[1]),
            alpha,
        );
        let palette = MenuPalette::for_dock_theme(theme);
        let mut morph_fx = frame.morph_fx;
        morph_fx[3] = standard;
        let material = MenuMaterial::new(
            frame.body,
            frame.meniscus,
            morph_fx,
            frame.bead,
            [0.0; 4],
            [0.0, 0.0],
            scale,
            theme,
            &palette,
        )
        .with_tiles(&tiles[..count])
        .with_tile_flow(panel.glass_flow());
        let shade = f32::from(u8::from(ink.light_text));
        let text = GlassText {
            light: ink.light_text,
            shade,
            busy: behind.busy(),
            moving: false,
        };
        let material = material.with_text(text, theme);
        let material = match panel.glass_dye() {
            Some((index, dye)) => material.with_dye(index, dye),
            None => material,
        };
        let material = Extras::of(panel, [margin; 2], [cw, ch]).on(material);
        let out = gpu.render((w, h), backdrop, &foreground, material).unwrap();
        out.iter()
            .zip(backdrop)
            .flat_map(|(&px, &bg)| {
                let a = (px >> 24) as f32 / 255.0;
                [16u32, 8, 0].map(|shift| {
                    let fg = ((px >> shift) & 0xFF) as f32;
                    let under = ((bg >> shift) & 0xFF) as f32;
                    (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                })
            })
            .collect()
    }

    /// Renders the calendar pouring out of the clock, a month turning on and back before it
    /// lands, the seconds rolling and the glass gathering back, at 2x through the real glass
    /// shader (headless, no window), every second frame at 120 Hz while it moves, as
    /// `cal-{light,dark}-NNN.png`:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows calendar_flow_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn calendar_flow_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 2.0f32;
        let margin = (28.0 * scale).round();
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            let mut panel = calendar_from_clock(250.0, scale, true);
            let (dw, dh) = panel.size_dip();
            let (w, h) = (
                ((dw * scale).round() + margin * 2.0) as u32,
                ((dh * scale).round() + margin * 2.0) as u32,
            );
            let backdrop = desktop_backdrop(w, h);
            let mut frame = 0;
            let mut write = |panel: &mut ClockCalendarPanel, alpha: f32| {
                let rgb = render_panel_glass(
                    &gpu,
                    panel,
                    scale,
                    &theme,
                    (w, h),
                    margin,
                    &backdrop,
                    0.0,
                    alpha,
                );
                std::fs::write(
                    dir.join(format!("cal-{theme_name}-{frame:03}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
                frame += 1;
            };
            let play =
                |panel: &mut ClockCalendarPanel,
                 frames: usize,
                 write: &mut dyn FnMut(&mut ClockCalendarPanel, f32)| {
                    let mut n = 0;
                    while panel.is_animating() && n < frames {
                        panel.animate(FRAME);
                        n += 1;
                        if n % 2 == 0 {
                            write(panel, 1.0);
                        }
                    }
                };
            write(&mut panel, 1.0);
            play(&mut panel, usize::MAX, &mut write);
            write(&mut panel, 1.0);
            // A month on, hovered, then back before it lands.
            let next = panel.button_rect(CalButton::Next);
            panel.on_hover(Some((next.cx(), next.cy())));
            panel.on_click(next.cx(), next.cy());
            panel.on_drag_end();
            play(&mut panel, 14, &mut write);
            let prev = panel.button_rect(CalButton::Previous);
            panel.on_hover(Some((prev.cx(), prev.cy())));
            panel.on_click(prev.cx(), prev.cy());
            panel.on_drag_end();
            panel.on_hover(None);
            play(&mut panel, usize::MAX, &mut write);
            // The seconds rolling.
            panel.tick(clock_at(2026, 12, 8, 9, 41, 8));
            play(&mut panel, usize::MAX, &mut write);
            write(&mut panel, 1.0);
            // Gathering back into the clock.
            let mut fade = PanelFade::Gathering {
                elapsed: 0.0,
                duration: panel.on_close().unwrap(),
                fades: true,
            };
            while fade.is_running() {
                fade = fade.advanced(FRAME);
                panel.animate(FRAME);
                write(&mut panel, fade.alpha());
            }
        }
    }

    /// Draws `panel` offscreen over a stand-in for the blurred desktop and its glass, as RGB.
    fn render(panel: &mut dyn GlassPanelController, dark: bool, scale: f32) -> (u32, u32, Vec<u8>) {
        let (dw, dh) = panel.size_dip();
        let margin = 24.0 * scale;
        let (cw, ch) = (dw * scale, dh * scale);
        let w = (cw + margin * 2.0).round() as usize;
        let h = (ch + margin * 2.0).round() as usize;
        let mut buf = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(scale);
        {
            let mut canvas = PanelCanvas {
                buf: &mut buf,
                w,
                h,
                ox: margin,
                oy: margin,
                scale,
                dark,
                fonts: &mut fonts,
                accent: xrgb_to_rgb(ThemeTokens::new(dark).blue),
                ink: 1.0,
                clip: None,
                hot: Vec::new(),
            };
            panel.draw(&mut canvas, None);
        }
        let radius = 18.0 * scale;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                // A colorful wallpaper, then the panel's frosted glass, then its content.
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let mut c = if dark {
                    [40.0 + 60.0 * u, 30.0 + 40.0 * v, 70.0 + 50.0 * (1.0 - u)]
                } else {
                    [150.0 + 80.0 * u, 120.0 + 90.0 * v, 200.0 + 40.0 * (1.0 - u)]
                };
                let d = sd_rounded_box(
                    x as f32 + 0.5 - w as f32 * 0.5,
                    y as f32 + 0.5 - h as f32 * 0.5,
                    cw * 0.5,
                    ch * 0.5,
                    radius,
                );
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let (glass, glass_a) = if dark { (28.0, 0.74) } else { (242.0, 0.70) };
                for ch in &mut c {
                    *ch += (glass - *ch) * glass_a * cov;
                }
                let px = buf[y * w + x];
                let a = (px >> 24) as f32 / 255.0;
                for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                    let fg = ((px >> shift) & 0xFF) as f32;
                    rgb.push((fg + c[i] * (1.0 - a)).round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        (w as u32, h as u32, rgb)
    }

    #[test]
    fn panel_canvas_tokens_follow_live_accent_in_both_themes() {
        let mut buf = vec![0u32; 16];
        let mut fonts = PanelFonts::new(1.0);
        for dark in [false, true] {
            let mode = if dark {
                DockThemeMode::Dark
            } else {
                DockThemeMode::Light
            };
            let mut theme = DockTheme::from_mode(mode);
            theme.accent = shell_core::AccentColor::Purple;
            let accent = xrgb_to_rgb(MenuPalette::for_dock_theme(&theme).accent);
            let canvas = PanelCanvas {
                buf: &mut buf,
                w: 4,
                h: 4,
                ox: 0.0,
                oy: 0.0,
                scale: 1.0,
                dark,
                fonts: &mut fonts,
                accent,
                ink: 1.0,
                clip: None,
                hot: Vec::new(),
            };
            let tokens = canvas.tokens();
            assert_eq!(canvas.accent_rgb(), accent);
            assert_eq!(xrgb_to_rgb(tokens.blue), accent);
            assert_ne!(tokens.blue_hover, tokens.blue);
            assert_ne!(tokens.blue, ThemeTokens::new(dark).blue);
        }
    }

    #[test]
    fn tray_panel_keyboard_pin_scroll_and_idle_settling() {
        let make = |id: &str, title: &str| TrayIconEntry {
            id: id.into(),
            title: title.into(),
            tooltip: title.into(),
            uia_name: title.into(),
            exe_path: None,
            icon: None,
            is_overflow: true,
            is_pinned: false,
        };
        let items: Vec<TrayIconEntry> = (0..10)
            .map(|i| make(&format!("app{i}"), &format!("App {i}")))
            .collect();
        let mut panel = TrayPanel::new(items, Vec::new(), Language::EnUs, 1.0, None);
        assert!(!panel.is_animating(), "starts settled at 0% GPU idle");

        // Down arrow focuses row 0, 'P' pins it live.
        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(0));
        assert!(matches!(panel.on_key(b'P' as u16), PanelAction::Redraw));
        assert!(panel.items[0].is_pinned);
        assert_eq!(panel.pinned_keys, vec!["app0".to_string()]);

        // 'P' again unpins it.
        assert!(matches!(panel.on_key(b'P' as u16), PanelAction::Redraw));
        assert!(!panel.items[0].is_pinned);
        assert!(panel.pinned_keys.is_empty());

        // End jumps to last item and scrolls; stepping animation settles to 0% idle.
        assert!(matches!(panel.on_key(VK_END.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(9));
        assert!(panel.scroll_target > 0.0);
        for _ in 0..120 {
            panel.animate(1.0 / 60.0);
        }
        assert!(
            !panel.is_animating(),
            "scroll and pill springs must settle to idle"
        );
    }

    /// Renders the top bar's panels offscreen to PNGs for visual review (no window is created):
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows panel_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn panel_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let lang = Language::default();
        for (theme, dark) in [("light", false), ("dark", true)] {
            for scale in [1.0f32, 2.0] {
                let mode = if dark {
                    DockThemeMode::Dark
                } else {
                    DockThemeMode::Light
                };
                let mut panels: Vec<(&str, Box<dyn GlassPanelController>)> = vec![
                    (
                        "control-center",
                        Box::new(ControlCenterPanel::new(
                            sample_control_center(),
                            mode,
                            0,
                            lang,
                        )),
                    ),
                    (
                        "battery",
                        Box::new(BatteryPanel::new(BatteryStatus::default(), lang)),
                    ),
                    (
                        "about",
                        Box::new(AboutMakoPanel {
                            info: SystemInfoSnapshot {
                                version: env!("CARGO_PKG_VERSION"),
                                os_name: "Windows 11 Pro".into(),
                                cpu_summary: "AMD Ryzen 5 · 12 threads".into(),
                                ram_summary: "16 GB".into(),
                                display_summary: "16 GB".into(),
                                render_backend: "16 GB".into(),
                            },
                            lang,
                            close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
                            pressed: false,
                            focused: false,
                        }),
                    ),
                    (
                        "network",
                        Box::new(NetworkPanel::new(NetworkStatus::default(), lang)),
                    ),
                    (
                        "network-wired",
                        Box::new(NetworkPanel::new(
                            NetworkStatus {
                                kind: NetworkKind::Ethernet,
                                ..NetworkStatus::default()
                            },
                            lang,
                        )),
                    ),
                    ("clock", Box::new(ClockCalendarPanel::new(lang, true))),
                    (
                        "tray",
                        Box::new(TrayPanel::new(
                            vec![
                                TrayIconEntry {
                                    id: "discord".into(),
                                    title: "Discord".into(),
                                    tooltip: "Discord".into(),
                                    uia_name: "Discord".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: false,
                                    is_pinned: true,
                                },
                                TrayIconEntry {
                                    id: "obs64".into(),
                                    title: "OBS Studio".into(),
                                    tooltip: "OBS Studio · Recording".into(),
                                    uia_name: "OBS Studio".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: true,
                                    is_pinned: false,
                                },
                                TrayIconEntry {
                                    id: "steam".into(),
                                    title: "Steam".into(),
                                    tooltip: "Steam".into(),
                                    uia_name: "Steam".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: true,
                                    is_pinned: false,
                                },
                            ],
                            vec!["discord".into()],
                            lang,
                            scale,
                            None,
                        )),
                    ),
                    (
                        "tray-empty",
                        Box::new(TrayPanel::new(Vec::new(), Vec::new(), lang, scale, None)),
                    ),
                    (
                        "custom-icon-error",
                        Box::new(custom_icon_error(Language::EnUs)),
                    ),
                    (
                        "custom-icon-error-pt",
                        Box::new(custom_icon_error(Language::PtBr)),
                    ),
                    ("allow-tools", Box::new(ConfirmPanel::allow_tools(Language::EnUs))),
                    ("allow-tools-pt", Box::new(ConfirmPanel::allow_tools(Language::PtBr))),
                ];
                for (name, panel) in &mut panels {
                    let (w, h, rgb) = render(panel.as_mut(), dark, scale);
                    std::fs::write(
                        dir.join(format!("panel-{name}-{theme}-{scale}x.png")),
                        crate::test_png::encode_png(w, h, &rgb),
                    )
                    .unwrap();
                }
            }
        }
    }

    #[test]
    fn the_third_answer_has_the_focus_and_each_is_reached_with_the_arrows() {
        let ask = || ConfirmPanel::choice("Replace?", "It is there.", ["Replace", "Stop", "Keep Both"]);
        let given = |keys: &[u16]| {
            let mut panel = ask();
            for key in keys {
                let _ = panel.on_key(*key);
            }
            (panel.confirmed, panel.other)
        };
        assert_eq!(given(&[VK_RETURN.0]), (false, true));
        assert_eq!(given(&[VK_RIGHT.0, VK_RETURN.0]), (false, false));
        assert_eq!(given(&[VK_RIGHT.0, VK_RIGHT.0, VK_RETURN.0]), (true, false));
        assert_eq!(given(&[VK_LEFT.0, VK_RETURN.0]), (true, false));
        assert_eq!(given(&[VK_TAB.0, VK_TAB.0, VK_TAB.0, VK_SPACE.0]), (false, true));
        assert_eq!(given(&[VK_ESCAPE.0]), (false, false));
    }

    /// The glass error of a picture that cannot be an app's icon (`custom_icons`).
    fn custom_icon_error(lang: Language) -> ConfirmPanel {
        let s = shell_core::ui_strings(lang);
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        ConfirmPanel {
            // A long name, cut as the Dock cuts it.
            title: shell_core::i18n::fill(s.custom_icon_error_title, &[&"A Picture With A Long…"]),
            body: s.custom_icon_error_unreadable.into(),
            confirm_label: s.ok_btn.into(),
            cancel_label: String::new(),
            other_label: String::new(),
            other: false,
            other_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            destructive: false,
            confirm_rgb_override: None,
            compact_pill: false,
            confirmed: false,
            focus_idx: 0,
            pressed: None,
            ok_btn: zero,
            cancel_btn: zero,
        }
    }

    /// A wallpaper of stars over a dark blue, with a bright orange cloud low on the left.
    fn night_sky(u: f32, v: f32, (x, y): (u32, u32)) -> u32 {
        let cloud = ((v - 0.62 - 0.22 * u + 0.05 * (u * 17.0).sin()) * 9.0).clamp(0.0, 1.0)
            * (1.0 - u * 0.75);
        let (cx, cy) = (x / 34, y / 34);
        let seed = (cx * 73 + cy * 151 + cx * cy * 7) % 97;
        let star = [(seed * 13 % 30 + 2) as f32, (seed * 29 % 30 + 2) as f32];
        let far = ((x % 34) as f32 - star[0]).hypot((y % 34) as f32 - star[1]);
        let glow = (1.0 - far / (1.2 + (seed % 5) as f32 * 0.7)).max(0.0);
        let parts = [(14.0, 224.0), (22.0, 132.0), (44.0, 84.0)];
        let [r, g, b] = parts.map(|(sky, dust)| {
            let base: f32 = sky + (dust - sky) * cloud;
            (base + (255.0 - base) * glow) as u32
        });
        0xFF00_0000 | r << 16 | g << 8 | b
    }

    /// Every panel through the real glass, at next to no tone and at the theme's own, over a dark
    /// app and a light page: `panels-<theme>-<page>-<tone>-<panel>.png`.
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows every_panel_tone_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn every_panel_tone_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let lang = Language::PtBr;
        let margin = 28.0f32;
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for tone in [0.01f32, theme.mode.default_tint_level()] {
                let theme = theme.clone().with_tint_level(Some(tone));
                let pages = [
                    ("app", 0xFF17_181Cu32, 0xFFC8_CCD4u32),
                    ("page", 0xFFFF_FFFF, 0xFF20_2226),
                    ("sky", 0, 0),
                ];
                for (page, paper, ink) in pages {
                    let mut media = sample_control_center().media;
                    media.thumbnail = Some(IconBitmap::new(64, 64, vec![0xFFE0_5A30; 64 * 64]));
                    let mut spotlight = SpotlightPanel::new(
                        Arc::from(["Spotify", "Steam", "Settings"].map(|title| SpotlightItem {
                            kind: SpotlightItemKind::App,
                            title: title.into(),
                            subtitle: "Apps".into(),
                            target: title.into(),
                        })),
                        CalendarData::default(),
                        Runtime::default(),
                        Date::new(2026, 12, 15).at(15, 0),
                        2_000_000,
                        lang,
                        true,
                        true,
                    );
                    let _ = spotlight.on_char('s');
                    let panels: Vec<(&str, Box<dyn GlassPanelController>)> = vec![
                        ("spotlight", Box::new(spotlight)),
                        (
                            "battery",
                            Box::new(BatteryPanel::new(BatteryStatus::default(), lang)),
                        ),
                        (
                            "network",
                            Box::new(NetworkPanel::new(NetworkStatus::default(), lang)),
                        ),
                        ("clock", Box::new(ClockCalendarPanel::new(lang, true))),
                        ("playing", Box::new(NowPlayingPanel::new(media, lang))),
                        (
                            "tray",
                            Box::new(TrayPanel::new(Vec::new(), Vec::new(), lang, 1.0, None)),
                        ),
                    ];
                    for (name, mut panel) in panels {
                        let (dw, dh) = panel.size_dip();
                        let (w, h) = ((dw + margin * 2.0) as u32, (dh + margin * 2.0) as u32);
                        let backdrop: Vec<u32> = (0..w * h)
                            .map(|i| {
                                let (x, y) = (i % w, i / w);
                                if page == "sky" {
                                    return night_sky(
                                        x as f32 / w as f32,
                                        y as f32 / h as f32,
                                        (x, y),
                                    );
                                }
                                let letter = y % 22 < 9 && (x * 7 + y / 22 * 31) % 23 < 15;
                                if letter { ink } else { paper }
                            })
                            .collect();
                        let rgb = render_panel_glass(
                            &gpu,
                            panel.as_mut(),
                            1.0,
                            &theme,
                            (w, h),
                            margin,
                            &backdrop,
                            0.0,
                            1.0,
                        );
                        let of = if tone < 0.02 { "clear" } else { "own" };
                        std::fs::write(
                            dir.join(format!("panels-{theme_name}-{page}-{of}-{name}.png")),
                            crate::test_png::encode_png(w, h, &rgb),
                        )
                        .unwrap();
                    }
                }
            }
        }
    }

    /// Text turning from dark to light goes evenly through every shade between, opaque all along,
    /// and what does not change (an icon, marked in its lowest bits) is left as it is to the bit.
    #[test]
    fn text_melts_from_one_colour_into_the_other() {
        let since = Instant::now();
        let turn = InkTurn {
            from: vec![0xFF10_1214, 0x0000_0000, 0xFF33_2211, 0x8010_1010],
            since,
        };
        let to = [
            0xFFF0_F2F4u32,
            0x80FF_0000 & 0x8080_0000,
            0xFF33_2211,
            0x8080_8080,
        ];
        assert_eq!(turn.at(since), 0.0);
        assert_eq!(
            turn.at(since + Duration::from_secs_f32(InkTurn::SECONDS)),
            1.0
        );
        let (mut out, mut last) = (Vec::new(), 0);
        for step in 0..=16 {
            turn.melt(&to, step as f32 / 16.0, &mut out);
            let red = (out[0] >> 16) & 0xFF;
            assert!(
                out[0] >> 24 == 0xFF && (step == 0 || (10..=18).contains(&(red - last))),
                "{step}: {:08X}",
                out[0]
            );
            assert_eq!(out[2], 0xFF33_2211);
            assert_eq!(out[3] >> 24, 0x80);
            last = red;
        }
        assert_eq!(out, to);
        turn.melt(&to, 0.0, &mut out);
        assert_eq!(out, turn.from);
    }

    /// Helper that draws a panel offscreen into a `w x h` buffer with optional card-local partial
    /// dirty-rect clear + clip (mirroring `PanelRuntime::draw_content_region` on the shader path).
    pub(in crate::glass_panels) fn draw_panel_offscreen(
        panel: &mut dyn GlassPanelController,
        buf: &mut [u32],
        (w, h): (usize, usize),
        (ox, oy): (f32, f32),
        scale: f32,
        dark: bool,
        dirty: Option<UiRect>,
    ) {
        let mut fonts = PanelFonts::new(scale);
        let clip = if let Some(r) = dirty {
            let x0 = ((ox + r.x).floor() as i32).clamp(0, w as i32);
            let y0 = ((oy + r.y).floor() as i32).clamp(0, h as i32);
            let x1 = ((ox + r.right()).ceil() as i32).clamp(0, w as i32);
            let y1 = ((oy + r.bottom()).ceil() as i32).clamp(0, h as i32);
            for py in y0 as usize..y1 as usize {
                buf[py * w + x0 as usize..py * w + x1 as usize].fill(0);
            }
            Some([x0 as f32, y0 as f32, x1 as f32, y1 as f32])
        } else {
            buf.fill(0);
            None
        };
        let mut canvas = PanelCanvas {
            buf,
            w,
            h,
            ox,
            oy,
            scale,
            dark,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, None);
    }

    #[test]
    fn clock_calendar_rolling_second_partial_redraw_matches_full_redraw_pixel_for_pixel() {
        let scale = 1.5f32;
        // Opening droplet with `ink == 0` skips CPU draw.
        let mut opening = calendar_from_clock(250.0, scale, true);
        assert_eq!(opening.animate_dirty(FRAME), ContentDirty::None);

        // At rest, rolling 1 second dirties only Band 0 (clock line) and matches full redraw exactly.
        let mut panel = calendar_from_clock(250.0, scale, false);
        let (dw, dh) = panel.size_dip();
        let pad = (28.0 * scale).round();
        let w = (dw * scale).round() as usize + pad as usize * 2;
        let h = (dh * scale).round() as usize + pad as usize * 2;
        let mut partial_buf = vec![0u32; w * h];
        let mut full_buf = vec![0u32; w * h];

        draw_panel_offscreen(
            &mut panel,
            &mut partial_buf,
            (w, h),
            (pad, pad),
            scale,
            false,
            None,
        );
        assert!(panel.tick(clock_at(2026, 12, 8, 9, 41, 8)));

        for _ in 0..4 {
            let dirty = panel.animate_dirty(FRAME);
            let ContentDirty::Rect(rect) = dirty else {
                panic!("expected clock-band partial dirty rect, got {dirty:?}");
            };
            assert!(
                rect.w * rect.h < (dw * scale) * (dh * scale) * 0.15,
                "rolling second dirty rect should stay tiny: {rect:?}"
            );
            draw_panel_offscreen(
                &mut panel,
                &mut partial_buf,
                (w, h),
                (pad, pad),
                scale,
                false,
                Some(rect),
            );
            draw_panel_offscreen(
                &mut panel,
                &mut full_buf,
                (w, h),
                (pad, pad),
                scale,
                false,
                None,
            );
            assert_eq!(
                partial_buf, full_buf,
                "partial clock-roll redraw must match full calendar redraw pixel-for-pixel"
            );
        }
    }

    #[test]
    fn prebaked_cover_art_rounds_corners_and_respects_ink_alpha() {
        let src = IconBitmap::new(160, 160, vec![premul_argb(200, 120, 80, 255); 160 * 160]);
        let baked = prebake_rounded_bitmap(&src, 69, 69, 16.5);
        assert_eq!(baked.len(), 69 * 69);
        // Corner pixel is clipped transparent; center pixel is opaque.
        assert_eq!(baked[0] >> 24, 0);
        assert_eq!(baked[34 * 69 + 34] >> 24, 255);

        let mut buf = vec![0u32; 80 * 80];
        let mut fonts = PanelFonts::new(1.0);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w: 80,
            h: 80,
            ox: 5.0,
            oy: 5.0,
            scale: 1.0,
            dark: true,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 0.5,
            clip: None,
            hot: Vec::new(),
        };
        canvas.blit_premul_rect(&baked, 69, 69, UiRect::new(0.0, 0.0, 69.0, 69.0));
        let center_a = buf[(5 + 34) * 80 + (5 + 34)] >> 24;
        assert!(
            (126..=129).contains(&center_a),
            "expected ~50% alpha at ink=0.5, got {center_a}"
        );
    }

    #[test]
    fn spotlight_panel_handles_press_release_keyboard_wheel_and_quick_commands() {
        let mut cal = CalendarData::default();
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 2_000_000;
        let timer_id = cal.start_quick_timer(300_000, "Coffee".into(), now_ms);
        let catalog: Arc<[SpotlightItem]> = Arc::from([
            SpotlightItem {
                kind: SpotlightItemKind::App,
                title: "Firefox".into(),
                subtitle: "Applications".into(),
                target: "firefox.exe".into(),
            },
            SpotlightItem {
                kind: SpotlightItemKind::Folder,
                title: "Downloads".into(),
                subtitle: "Folders".into(),
                target: r"C:\Users\Test\Downloads".into(),
            },
        ]);
        let mut panel = SpotlightPanel::new(
            catalog,
            cal,
            Runtime::default(),
            now,
            now_ms + 1_000,
            Language::EnUs,
            true,
            true,
        );
        // Zero idle animations or background timers.
        assert!(!panel.is_animating());
        assert_eq!(panel.wants_timer_ms(), None);

        // Draw offscreen once to populate `row_rects` (and verify hover changes pixels cleanly).
        let (away, _) = drawn_with_pointer(&mut panel, None);
        assert!(panel.row_rects.len() >= 3);
        let row1 = panel.row_rects[1];
        let (hovered, _) = drawn_with_pointer(&mut panel, Some((row1.cx(), row1.cy())));
        assert!(hovered != away, "hover on unselected row must be visible");

        // Press on row 0 and release outside cancels without activating.
        assert!(matches!(
            panel.on_click(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));

        // Press and release on row 0 activates the live timer pause action.
        assert!(matches!(
            panel.on_click(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::PauseTimer {
                timer_id: id
            })) if id == timer_id
        ));

        // Wheel and keyboard navigation move selection smoothly.
        assert!(panel.on_wheel(-3.0));
        assert_eq!(panel.selected, 1);
        assert!(matches!(panel.on_key(VK_PRIOR.0), PanelAction::Redraw));
        assert_eq!(panel.selected, 0);
        assert!(matches!(panel.on_key(VK_NEXT.0), PanelAction::Redraw));
        assert_eq!(panel.selected, panel.results.len() - 1);

        // Typing a quick timer command ("5m tea") immediately elevates StartTimer to row 0.
        for ch in "5m tea".chars() {
            assert!(panel.on_char(ch));
        }
        assert_eq!(panel.selected, 0);
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::StartTimer {
                duration_ms: 300_000,
                ref label
            })) if label == "tea"
        ));
    }

    #[test]
    fn live_agenda_timer_panel_supports_presets_pause_add_remove_events_and_zero_idle() {
        let mut cal = CalendarData::default();
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 5_000_000;
        let event_id = cal.create_quick_event(
            "Design Sync".into(),
            now.date.at(10, 30),
            45,
            Language::EnUs,
        );
        let mut panel = LiveAgendaTimerPanel::new(
            cal,
            Runtime::default(),
            now,
            now_ms,
            Language::EnUs,
            true,
            false,
        );
        // Idle when no timer runs -> 0% GPU/CPU.
        assert_eq!(panel.wants_timer_ms(), None);
        let (away, _) = drawn_with_pointer(&mut panel, None);

        // Press-and-release 5m preset starts a live timer.
        let preset5 = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::Preset(5))
            .unwrap()
            .0;
        let (hovered, _) = drawn_with_pointer(&mut panel, Some((preset5.cx(), preset5.cy())));
        assert!(hovered != away, "hover over quick preset must be visible");

        // Release outside cancels without starting a timer.
        assert!(matches!(
            panel.on_click(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));
        assert!(panel.timers.is_empty());

        // Press & release inside starts a 5m timer -> wants_timer_ms becomes Some.
        assert!(matches!(
            panel.on_click(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.timers.len(), 1);
        let timer_id = panel.timers[0].id;
        assert!(panel.wants_timer_ms().is_some());

        // Redraw to pick up timer control hit boxes, then +1m, Pause (returns to 0% idle), Remove.
        let _ = drawn_with_pointer(&mut panel, None);
        let add_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerAddMin(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(add_btn.cx(), add_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(add_btn.cx(), add_btn.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.timers[0].remaining_ms, 360_000);

        let tog_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerToggle(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(tog_btn.cx(), tog_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(tog_btn.cx(), tog_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(panel.timers[0].is_paused());
        assert_eq!(
            panel.wants_timer_ms(),
            None,
            "paused timer must stay 0% idle"
        );

        let rm_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerRemove(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(rm_btn.cx(), rm_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(rm_btn.cx(), rm_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(panel.timers.is_empty());

        // Keyboard focus reaches the upcoming event row and Enter opens it in Calendar.
        panel.focused = Some(LiveHit::Event(event_id, now.date));
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarEvent { event_id: id, .. }
            )) if id == event_id
        ));
    }

    #[test]
    fn welcome_panel_renders_supports_keyboard_and_clicks_at_zero_idle() {
        let mut panel = WelcomePanel {
            lang: Language::PtBr,
            spotlight_hotkey: "Alt + Espaço".to_string(),
            open_settings_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            start_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            focus_idx: 0,
            pressed: None,
            outcome: WelcomeOutcome::Dismissed,
        };
        assert!(!panel.is_animating());
        assert_eq!(panel.wants_timer_ms(), None);

        let (pixels, _) = drawn_with_pointer(&mut panel, None);
        assert!(pixels.iter().any(|&p| p != 0));
        assert!(panel.open_settings_btn.w > 80.0 && panel.start_btn.w > 80.0);

        // Tab switches focus to Open Settings (drawing a distinct focus ring), Enter activates it.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert_eq!(panel.focus_idx, 1);
        let (focused_settings, _) = drawn_with_pointer(&mut panel, None);
        assert!(focused_settings != pixels);
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert_eq!(panel.outcome, WelcomeOutcome::OpenSettings);

        // Press and release outside does not dismiss; release on Get Started dismisses cleanly.
        assert!(matches!(
            panel.on_click(panel.start_btn.cx(), panel.start_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));
        assert_eq!(panel.outcome, WelcomeOutcome::OpenSettings);

        assert!(matches!(
            panel.on_click(panel.start_btn.cx(), panel.start_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(panel.start_btn.cx(), panel.start_btn.cy()),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert_eq!(panel.outcome, WelcomeOutcome::Dismissed);
    }

    #[test]
    fn confirm_panel_supports_hover_tab_focus_and_release_to_confirm() {
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        let mut panel = ConfirmPanel {
            title: "Restart".into(),
            body: "Are you sure?".into(),
            confirm_label: "Restart".into(),
            cancel_label: "Cancel".into(),
            other_label: String::new(),
            other: false,
            other_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            destructive: true,
            confirm_rgb_override: None,
            compact_pill: false,
            confirmed: false,
            focus_idx: 0,
            pressed: None,
            ok_btn: zero,
            cancel_btn: zero,
        };
        let (rest, _) = drawn_with_pointer(&mut panel, None);
        let ok_pt = (panel.ok_btn.cx(), panel.ok_btn.cy());
        let (hovered_ok, _) = drawn_with_pointer(&mut panel, Some(ok_pt));
        assert!(hovered_ok != rest, "Confirm button must react to hover");

        // Tab moves focus to Cancel, Space closes with confirmed = false.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert_eq!(panel.focus_idx, 1);
        assert!(matches!(
            panel.on_key(VK_SPACE.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert!(!panel.confirmed);

        // Press on Confirm + release outside cancels; press + release on Confirm sets confirmed = true.
        assert!(matches!(
            panel.on_click(panel.ok_btn.cx(), panel.ok_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(2.0, 2.0), PanelAction::Redraw));
        assert!(!panel.confirmed);

        assert!(matches!(
            panel.on_click(panel.ok_btn.cx(), panel.ok_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(panel.ok_btn.cx(), panel.ok_btn.cy()),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert!(panel.confirmed);
    }

    /// What the user says yes to is all there to be read, in every language and at every scale.
    #[test]
    fn letting_tools_in_is_explained_in_full() {
        for lang in Language::ALL {
            for scale in [1.0f32, 1.25, 1.5, 2.0] {
                let mut fonts = PanelFonts::new(scale);
                let canvas = PanelCanvas {
                    buf: &mut [],
                    w: 0,
                    h: 0,
                    ox: 0.0,
                    oy: 0.0,
                    scale,
                    dark: true,
                    fonts: &mut fonts,
                    accent: (10, 132, 255),
                    ink: 1.0,
                    clip: None,
                    hot: Vec::new(),
                };
                let panel = ConfirmPanel::allow_tools(lang);
                let lines = ConfirmPanel::body_lines(&canvas, &panel.body, 320.0 * scale);
                assert_eq!(lines.join(" "), panel.body, "{lang:?} at {scale}");
                let fits = |text: &str, role, width: f32| {
                    canvas.measure_text_w(text, role) <= width * scale
                };
                assert!(fits(&panel.title, FontRole::Title, 320.0), "{lang:?} at {scale}");
                assert!(fits(&panel.confirm_label, FontRole::Semibold, 116.0));
                assert!(fits(&panel.cancel_label, FontRole::Regular, 98.0));
            }
        }
    }

    /// What the Finder asks before it deletes for good is read to the end: that it cannot be undone.
    #[test]
    fn what_the_finder_asks_is_explained_in_full() {
        use shell_core::i18n::{fill, finder_strings, with_language};
        let name = "W".repeat(finder_core::format::SHORT_NAME / 2) + &"e".repeat(finder_core::format::SHORT_NAME / 2);
        for lang in Language::ALL {
            let t = with_language(lang, finder_strings);
            let bodies = [t.empty_trash_body.into(), fill(t.delete_one_body, &[&name]), fill(t.delete_many_body, &[&12_345])];
            for scale in [1.0f32, 1.25, 1.5, 2.0] {
                let mut fonts = PanelFonts::new(scale);
                let canvas = PanelCanvas {
                    buf: &mut [],
                    w: 0,
                    h: 0,
                    ox: 0.0,
                    oy: 0.0,
                    scale,
                    dark: true,
                    fonts: &mut fonts,
                    accent: (10, 132, 255),
                    ink: 1.0,
                    clip: None,
                    hot: Vec::new(),
                };
                for body in &bodies {
                    let lines = ConfirmPanel::body_lines(&canvas, body, 320.0 * scale);
                    assert_eq!(lines.join(" "), *body, "{lang:?} at {scale}");
                }
                let fits = |text: &str, role, width: f32| canvas.measure_text_w(text, role) <= width * scale;
                for body in [fill(t.clash_one, &[&name, &name]), fill(t.clash_many, &[&12_345, &name])] {
                    let lines = ConfirmPanel::body_lines(&canvas, &body, 372.0 * scale);
                    assert_eq!(lines.join(" "), body, "{lang:?} at {scale}");
                }
                for title in [t.clash_title, t.clash_title_many] {
                    assert!(fits(title, FontRole::Title, 372.0), "{title} at {scale}");
                }
                assert!(fits(t.replace_word, FontRole::Semibold, 108.0), "{} at {scale}", t.replace_word);
                assert!(fits(t.stop_word, FontRole::Regular, 90.0), "{} at {scale}", t.stop_word);
                assert!(fits(t.keep_both, FontRole::Regular, 124.0), "{} at {scale}", t.keep_both);
                for title in [t.empty_trash_question, t.delete_question] {
                    assert!(fits(title, FontRole::Title, 320.0), "{title} at {scale}");
                }
                for confirm in [t.empty, t.delete_word] {
                    assert!(fits(confirm, FontRole::Semibold, 116.0), "{confirm} at {scale}");
                }
            }
        }
    }

    /// A key meant for the app that was in front does not let anybody in.
    #[test]
    fn letting_tools_in_takes_more_than_a_stray_key() {
        for key in [VK_RETURN.0, VK_SPACE.0, VK_ESCAPE.0] {
            let mut panel = ConfirmPanel::allow_tools(Language::EnUs);
            assert!(matches!(panel.on_key(key), PanelAction::Close(PanelOutcome::Closed)));
            assert!(!panel.confirmed);
        }
        let mut panel = ConfirmPanel::allow_tools(Language::EnUs);
        let _ = panel.on_key(VK_TAB.0);
        let _ = panel.on_key(VK_RETURN.0);
        assert!(panel.confirmed);
    }

    #[test]
    fn force_quit_panel_scrolls_beyond_six_apps_and_supports_keyboard_focus() {
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        let apps = (1..=10)
            .map(|i| ForceQuitAppEntry {
                pid: 1000 + i,
                name: format!("App {i}"),
                app_id: format!("app-{i}"),
                window_count: 1,
            })
            .collect();
        let mut panel = ForceQuitPanel {
            apps,
            selected: 0,
            scroll_offset: 0,
            focus: ForceQuitFocus::List,
            pressed: None,
            lang: Language::EnUs,
            row_rects: Vec::new(),
            quit_btn: zero,
            cancel_btn: zero,
        };
        assert!(!panel.is_animating());

        let (initial, _) = drawn_with_pointer(&mut panel, None);
        assert_eq!(panel.row_rects.len(), FORCE_QUIT_VISIBLE_ROWS);
        assert_eq!(panel.row_rects[0].0, 0);

        // End jumps to the 10th app and scrolls the viewport so it is rendered.
        assert!(matches!(panel.on_key(VK_END.0), PanelAction::Redraw));
        assert_eq!(panel.selected, 9);
        assert_eq!(panel.scroll_offset, 4);
        let (scrolled, _) = drawn_with_pointer(&mut panel, None);
        assert!(scrolled != initial);
        assert_eq!(panel.row_rects.last().unwrap().0, 9);

        // Wheel up scrolls back by one row.
        assert!(panel.on_wheel(1.0));
        assert_eq!(panel.scroll_offset, 3);

        // Tab cycles List -> Cancel; Enter on Cancel closes cleanly without terminating.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert_eq!(panel.focus, ForceQuitFocus::Cancel);
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
    }

    #[test]
    fn tray_panel_registers_hot_zones_and_draws_scrollbar_when_overflowing() {
        let items: Vec<TrayIconEntry> = (0..10)
            .map(|i| TrayIconEntry {
                id: format!("app-{i}"),
                title: format!("Tray App {i}"),
                tooltip: format!("Status {i}"),
                uia_name: format!("Tray App {i}"),
                exe_path: None,
                icon: None,
                is_overflow: false,
                is_pinned: i == 0,
            })
            .collect();
        let mut panel = TrayPanel::new(items, vec!["app-0".into()], Language::EnUs, 1.0, None);
        let (_, hot) = drawn_with_pointer(&mut panel, None);
        assert!(hot.iter().any(|r| r.contains(panel.refresh_rect.cx(), panel.refresh_rect.cy())));
        assert!(hot.iter().any(|r| r.contains(panel.footer_rect.cx(), panel.footer_rect.cy())));
        let (_, _, pin_btn, menu_btn) = panel.row_rects[0];
        assert!(hot.iter().any(|r| r.contains(pin_btn.cx(), pin_btn.cy())));
        assert!(hot.iter().any(|r| r.contains(menu_btn.cx(), menu_btn.cy())));
        assert!(panel.max_scroll_px(1.0) > 0.5);
    }

    #[test]
    fn spotlight_input_supports_click_to_caret_and_horizontal_scroll() {
        let mut panel = SpotlightPanel::new(
            Arc::from(Vec::new()),
            CalendarData::default(),
            Runtime::default(),
            Date::new(2026, 12, 13).at(10, 0),
            5_000_000,
            Language::EnUs,
            true,
            true,
        );
        let long_query = "a very long spotlight query string that overflows the horizontal input width easily";
        for ch in long_query.chars() {
            assert!(panel.on_char(ch));
        }
        let _ = drawn_with_pointer(&mut panel, None);
        assert!(
            panel.input_scroll_x > 0.0,
            "long query must scroll horizontally to keep caret visible"
        );
        // Click near the left edge of the input bar moves the caret backward.
        let before = panel.query.cursor();
        assert!(matches!(
            panel.on_click(panel.input_rect.x + 12.0, panel.input_rect.cy()),
            PanelAction::Redraw
        ));
        assert!(panel.query.cursor() < before);
    }

    #[test]
    fn battery_panel_supports_release_to_confirm_and_keyboard_navigation() {
        let status = BatteryStatus {
            power_mode: PowerMode::Balanced,
            ..BatteryStatus::default()
        };
        let mut panel = BatteryPanel::new(status, Language::EnUs);
        let _ = drawn_with_pointer(&mut panel, None);

        // Before Tab focus is visible, Left/Right stay unhandled so top-bar scrub works.
        assert!(matches!(panel.on_key(VK_RIGHT.0), PanelAction::None));

        // Tab makes focus visible on Balanced (idx 1); Right moves to HighPerformance; Space applies.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert!(panel.keyboard_focus_visible);
        assert_eq!(panel.focused, 1);
        assert!(matches!(panel.on_key(VK_RIGHT.0), PanelAction::Redraw));
        assert_eq!(panel.focused, 2);
        let _ = drawn_with_pointer(&mut panel, None);
        assert!(matches!(panel.on_key(VK_SPACE.0), PanelAction::Redraw));
        assert_eq!(panel.status.power_mode, PowerMode::HighPerformance);

        // Press on PowerSaver, drag off to Balanced, release: must cancel cleanly.
        let r0 = panel.mode_rects[0].0;
        let r1 = panel.mode_rects[1].0;
        assert!(matches!(panel.on_click(r0.cx(), r0.cy()), PanelAction::Redraw));
        assert_eq!(panel.status.power_mode, PowerMode::HighPerformance);
        assert!(matches!(panel.on_release(r1.cx(), r1.cy()), PanelAction::Redraw));
        assert_eq!(panel.status.power_mode, PowerMode::HighPerformance);

        // Press & release on PowerSaver applies PowerSaver.
        assert!(matches!(panel.on_click(r0.cx(), r0.cy()), PanelAction::Redraw));
        assert!(matches!(panel.on_release(r0.cx(), r0.cy()), PanelAction::Redraw));
        assert_eq!(panel.status.power_mode, PowerMode::PowerSaver);
        assert!(!panel.is_animating());
    }

    #[test]
    fn network_panel_supports_release_to_confirm_and_keyboard_navigation() {
        let status = NetworkStatus {
            wifi_supported: true,
            wifi_enabled: true,
            kind: NetworkKind::Wifi {
                ssid: "MakoLab".into(),
                signal_pct: 92,
            },
            available_networks: vec![
                shell_core::WifiNetwork {
                    ssid: "MakoLab".into(),
                    signal_pct: 92,
                    secured: true,
                    connected: true,
                },
                shell_core::WifiNetwork {
                    ssid: "GuestNet".into(),
                    signal_pct: 64,
                    secured: false,
                    connected: false,
                },
            ],
        };
        let mut panel = NetworkPanel::new(status, Language::EnUs);
        let _ = drawn_with_pointer(&mut panel, None);

        // Press on toggle and drag off cancels without flipping Wi-Fi.
        let sw = panel.toggle_rect;
        let srect = panel.settings_rect;
        assert!(matches!(panel.on_click(sw.cx(), sw.cy()), PanelAction::Redraw));
        assert!(panel.status.wifi_enabled);
        assert!(matches!(panel.on_release(srect.cx(), srect.cy()), PanelAction::Redraw));
        assert!(panel.status.wifi_enabled);

        // Press & release on toggle flips Wi-Fi.
        assert!(matches!(panel.on_click(sw.cx(), sw.cy()), PanelAction::Redraw));
        assert!(matches!(panel.on_release(sw.cx(), sw.cy()), PanelAction::Redraw));
        assert!(!panel.status.wifi_enabled);

        // Keyboard Tab/Down cycles Toggle -> Network(0) -> Network(1) -> Settings.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(NetworkControl::Toggle));
        assert!(matches!(panel.on_key(VK_SPACE.0), PanelAction::Redraw));
        assert!(panel.status.wifi_enabled);

        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(NetworkControl::Network(0)));
        let _ = drawn_with_pointer(&mut panel, None);

        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(NetworkControl::Network(1)));
        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(NetworkControl::Settings));
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert!(!panel.is_animating());
    }

    #[test]
    fn now_playing_release_activates_before_drag_end_clears_pressed() {
        let mut media = sample_control_center().media;
        media.active = true;
        media.playing = false;
        media.title = "Song".into();
        media.artist = "Artist".into();
        media.thumbnail = None;
        let mut panel = NowPlayingPanel::new(media, Language::EnUs);
        let _ = drawn_with_pointer(&mut panel, None);
        let rect = panel.button_rect(NpButton::PlayPause);

        // Mirrors `panel_wnd_proc` WM_LBUTTONUP order: `on_release` BEFORE `on_drag_end`.
        assert!(matches!(panel.on_click(rect.cx(), rect.cy()), PanelAction::Redraw));
        assert_eq!(panel.pressed, Some(NpButton::PlayPause));
        assert!(matches!(
            panel.on_release(rect.cx(), rect.cy()),
            PanelAction::Redraw
        ));
        panel.on_drag_end();
        assert!(panel.media.playing, "PlayPause click must toggle playback");
        assert!(panel.pressed.is_none());

        // Dragging off cancels cleanly without toggling again.
        assert!(matches!(panel.on_click(rect.cx(), rect.cy()), PanelAction::Redraw));
        assert!(matches!(panel.on_release(0.0, 0.0), PanelAction::Redraw));
        panel.on_drag_end();
        assert!(panel.media.playing);
    }

    #[test]
    fn live_agenda_timer_panel_on_timer_refreshes_and_redraws() {
        let mut calendar = CalendarData::default();
        let runtime = Runtime::default();
        let now = Date::new(2026, 6, 1).at(9, 0);
        let now_ms = 1_000;
        let _id = calendar.start_quick_timer(60_000, "Tea".into(), now_ms);

        let mut panel = LiveAgendaTimerPanel::new(
            calendar,
            runtime,
            now,
            now_ms,
            Language::EnUs,
            true,
            false,
        );
        assert!(panel.wants_timer_ms().is_some());
        assert!(panel.on_timer());
    }

    #[test]
    fn a_panel_goes_with_its_own_menu_when_left_from_it() {
        // Alt+Tab, a click on an app or on the Dock, or the screen locked: the panel goes too.
        for front in [Front::App, Front::Dock, Front::Nobody] {
            assert!(left_from_menu(GlassMenuOutcome::LostFront, front), "{front:?}");
        }
        // A click on the panel, or on another popup of Mako's.
        assert!(!left_from_menu(GlassMenuOutcome::LostFront, Front::Popup));
        // Closed by a key or by a choice, whatever window Windows gave the front to next.
        for front in [Front::Popup, Front::App, Front::Nobody] {
            assert!(!left_from_menu(GlassMenuOutcome::Dismissed, front), "{front:?}");
            assert!(!left_from_menu(GlassMenuOutcome::Selected(1), front), "{front:?}");
        }
    }
