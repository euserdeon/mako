use super::*;

pub(super) enum PanelAction {
    None,
    Redraw,
    Close(PanelOutcome),
    /// Switch the theme to this mode at once (the panel's own glass and the shell's), the
    /// panel staying open.
    SetTheme(DockThemeMode),
    /// Open a shared Liquid Glass context menu at card-local `(x, y)` outside `DispatchMessageW`,
    /// keeping the panel open while the menu runs and delivering any picked ID to `on_context_menu`.
    ContextMenu {
        x: f32,
        y: f32,
        entries: Vec<GlassMenuEntry>,
    },
}

/// Builds a standard enabled `GlassMenuEntry::Item` for panel context menus.
pub(super) fn menu_item(
    id: u32,
    label: &str,
    icon: GlassMenuIcon,
    destructive: bool,
) -> GlassMenuEntry {
    GlassMenuEntry::Item {
        id,
        label: label.to_string(),
        icon,
        shortcut_text: None,
        checked: false,
        destructive,
        enabled: true,
    }
}

pub(super) enum PanelPresenter {
    Shader {
        shader: Box<MenuShader>,
        pixels: Vec<u32>,
    },
    Layered {
        dib: DibSurface,
        pixels: Vec<u32>,
    },
}

impl PanelPresenter {
    /// As `MenuShader::take_turn`; always where there is no swap chain.
    fn take_turn(&self) -> bool {
        match self {
            Self::Shader { shader, .. } => shader.take_turn(),
            Self::Layered { .. } => true,
        }
    }

    /// As `MenuShader::turn_came`.
    fn turn_came(&self) -> bool {
        match self {
            Self::Shader { shader, .. } => shader.turn_came(),
            Self::Layered { .. } => true,
        }
    }
}

/// The text of a panel turning from dark to light or back as what is behind it changes: what the
/// panel looked like until then melts into what it looks like now.
pub(super) struct InkTurn {
    pub(super) from: Vec<u32>,
    pub(super) since: Instant,
}

impl InkTurn {
    pub(super) const SECONDS: f32 = 0.38;

    /// How far it is at `now`, `0..=1`.
    pub(super) fn at(&self, now: Instant) -> f32 {
        smoothstep(
            0.0,
            Self::SECONDS,
            now.duration_since(self.since).as_secs_f32(),
        )
    }

    /// The pixels `t` of the way to `to` (both premultiplied), into `out`. What is the same in both
    /// stays as it is to the bit: icons are marked in theirs (`as_picture`).
    pub(super) fn melt(&self, to: &[u32], t: f32, out: &mut Vec<u32>) {
        let t = (t * 256.0).round() as u32;
        out.clear();
        out.extend(self.from.iter().zip(to).map(|(&a, &b)| {
            if a == b {
                return a;
            }
            // Two channels at a time, eight bits apart.
            const TWO: u32 = 0x00FF_00FF;
            let mix = |a: u32, b: u32| (a & TWO) * (256 - t) + (b & TWO) * t;
            (mix(a >> 8, b >> 8) & !TWO) | ((mix(a, b) >> 8) & TWO)
        }));
    }
}

/// How the glass of a panel takes on light for its text.
pub(super) fn reach_of(panel: &dyn GlassPanelController) -> Reach {
    if panel.glass_fuse().is_some() {
        SHEET
    } else if panel.glass_tiles(&mut [GlassTile::default(); MAX_GLASS_TILES]) > 0 {
        TILES
    } else if panel.is_popover() {
        POPOVER
    } else {
        MENU
    }
}

pub(super) struct PanelRuntime<'a> {
    pub(super) hwnd: HWND,
    pub(super) win_rect: ScreenRect,
    pub(super) cap_x: f32,
    pub(super) cap_y: f32,
    pub(super) cap_w: f32,
    pub(super) cap_h: f32,
    pub(super) corner_r: f32,
    pub(super) scale: f32,
    pub(super) theme: DockTheme,
    pub(super) palette: MenuPalette,
    pub(super) fonts: PanelFonts,
    pub(super) presenter: PanelPresenter,
    pub(super) controller: &'a mut dyn GlassPanelController,
    /// Applies a theme the panel picks to the shell (`PanelAction::SetTheme`).
    pub(super) on_theme: Option<&'a dyn Fn(DockThemeMode)>,
    pub(super) scrub_targets: &'a [BarScrubTarget],
    pub(super) scrub_current: Option<TopBarItemId>,
    /// The text on the Dock's clear glass (`glass_fuse`), which follows what is behind.
    pub(super) ink: GlassInk,
    /// How much there is to see behind it (`Behind::busy`), and how that is on its way there.
    pub(super) busy: f32,
    pub(super) busy_easing: Easing,
    /// How bright it is behind (`GlassInk::ambient`), on its way there too.
    pub(super) ambient: f32,
    pub(super) ambient_easing: Easing,
    /// Its text on its way from dark to light or back, and the pixels shown in between.
    pub(super) turn: Option<InkTurn>,
    pub(super) turning: Vec<u32>,
    pub(super) hover_pt: Option<(f32, f32)>,
    /// The boxes the last drawing asked about the pointer being over (`PanelCanvas::over`).
    pub(super) hover_zones: Vec<UiRect>,
    pub(super) last_hover_render: Instant,
    pub(super) dragging: bool,
    pub(super) outcome: PanelOutcome,
    pub(super) done: Arc<AtomicBool>,
    pub(super) opened_at: Instant,
    /// The Dock's clear glass (see `GlassBackdropContext::dock_material`).
    pub(super) dock_material: bool,
    /// What the page turned away from last looked like.
    pub(super) page_gone: PagePicture,
    /// Where the panel's fade in or out stands.
    pub(super) fade: PanelFade,
    /// A frame loop (`run_frames`) is drawing: redraws wait for its next frame.
    pub(super) in_frames: bool,
    /// The content changed and the frame loop has not drawn it yet.
    pub(super) dirty: ContentDirty,
    /// `WM_MOUSELEAVE` is requested for the pointer's current visit.
    pub(super) tracking_leave: bool,
    /// Asked to close at once (`WM_APP_DISMISS_POPUP`): something opens in its place, with no
    /// wait.
    pub(super) dismissed: bool,
    /// Deferred context menu requested by a panel controller, shown outside `DispatchMessageW`.
    pub(super) pending_context_menu: Option<(f32, f32, Vec<GlassMenuEntry>)>,
    /// True while a child `glass_menu` popup is open so focus loss does not dismiss the panel.
    pub(super) context_menu_open: bool,
    /// The first half of a character that comes in two (`whole_character`).
    pub(super) half_typed: u16,
}

/// A card on its way out, shrunk towards a point, or on its way in from there
/// (`GlassPanelController::glass_shrink`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shrink {
    /// In pixels from the card's top-left.
    pub(super) to: [f32; 2],
    pub(super) zoom: f32,
    pub(super) alpha: f32,
    /// How much further than its content the glass itself reaches, across and down.
    pub(super) stretch: [f32; 2],
    /// How much of a drop it still is: its corners as round as they can be at 1.
    pub(super) drop: f32,
}

impl Shrink {
    /// Where `at` has gone.
    pub(super) fn place(&self, at: [f32; 2]) -> [f32; 2] {
        [0, 1].map(|i| self.to[i] + (at[i] - self.to[i]) * self.zoom * self.stretch[i])
    }

    /// What the glass of the whole card has become.
    pub(super) fn body(&self, mut body: GlassTile) -> GlassTile {
        body.center = self.place(body.center);
        for (half, stretch) in body.half_size.iter_mut().zip(self.stretch) {
            *half *= self.zoom * stretch;
        }
        body.radius *= self.zoom;
        let round = body.half_size[0].min(body.half_size[1]);
        body.radius += (round - body.radius).max(0.0) * self.drop;
        body
    }
}

/// What a card has besides its glass, in the window's pixels: its arrow, content past its edge,
/// and all of it smaller as it opens and closes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Extras {
    arrow: Option<GlassArrow>,
    zoom: Option<([f32; 2], f32)>,
    loose: Option<[f32; 4]>,
    popover: bool,
}

impl Extras {
    /// Of `panel`, whose card is `size` and at `at` of its window.
    pub(super) fn of(panel: &dyn GlassPanelController, at: [f32; 2], size: [f32; 2]) -> Self {
        let shrink = panel.glass_shrink();
        let arrow = panel.glass_arrow().map(|mut arrow| {
            if let Some(shrink) = shrink {
                arrow.center = shrink.place(arrow.center);
                arrow.half *= shrink.zoom;
                arrow.radius *= shrink.zoom;
                arrow.blend *= shrink.zoom;
            }
            arrow.center = [arrow.center[0] + at[0], arrow.center[1] + at[1]];
            arrow
        });
        // What is on the card goes to that point too, however far the glass itself is.
        let middle = |shrink: Shrink| {
            [0, 1].map(|i| {
                let from = shrink.to[i];
                at[i] + from + (size[i] * 0.5 - from) * shrink.stretch[i]
            })
        };
        let loose = panel.loose_part().filter(|_| shrink.is_none());
        Self {
            arrow,
            zoom: shrink.map(|shrink| (middle(shrink), shrink.zoom.max(0.001))),
            loose: loose.map(|r| {
                [
                    r.x + at[0],
                    r.y + at[1],
                    r.right() + at[0],
                    r.bottom() + at[1],
                ]
            }),
            popover: panel.is_popover(),
        }
    }

    pub(super) const fn on(&self, mut material: MenuMaterial) -> MenuMaterial {
        if let Some(arrow) = self.arrow {
            material = material.with_arrow(arrow);
        }
        if let Some((middle, zoom)) = self.zoom {
            material = material.with_zoom(middle, zoom);
        }
        if let Some(part) = self.loose {
            material = material.with_loose(part);
        }
        if self.popover {
            material = material.as_popover();
        }
        material
    }
}

/// A panel fades in as it opens and out as it closes, as the menus do.
#[derive(Clone, Copy)]
pub(super) enum PanelFade {
    /// Fading in, this many seconds since it began.
    Opening(f32),
    Shown,
    /// Fading out, this many seconds since it began.
    Closing(f32),
    /// The panel's own closing motion (`GlassPanelController::on_close`), `elapsed` seconds of
    /// `duration` in: fully opaque at first, fading out over its end.
    Gathering {
        elapsed: f32,
        duration: f32,
        fades: bool,
    },
}

impl PanelFade {
    /// The part of a `Gathering` the panel stays fully opaque for.
    pub(super) const GATHER_OPAQUE: f32 = 0.55;

    pub(super) fn alpha(self) -> f32 {
        match self {
            Self::Opening(elapsed) => open_fade_alpha(elapsed),
            Self::Shown => 1.0,
            Self::Closing(elapsed) => close_fade_alpha(elapsed),
            Self::Gathering { fades: false, .. } => 1.0,
            Self::Gathering {
                elapsed, duration, ..
            } => 1.0 - smoothstep(Self::GATHER_OPAQUE, 1.0, elapsed / duration.max(1e-3)),
        }
    }

    /// The fade `dt` seconds later: a fade in ends shown, a fade out stays at its end.
    pub(super) fn advanced(self, dt: f32) -> Self {
        match self {
            Self::Opening(elapsed) if elapsed + dt < OPEN_FADE_DURATION => {
                Self::Opening(elapsed + dt)
            }
            Self::Opening(_) | Self::Shown => Self::Shown,
            Self::Closing(elapsed) => Self::Closing((elapsed + dt).min(CLOSE_FADE_DURATION)),
            Self::Gathering {
                elapsed,
                duration,
                fades,
            } => Self::Gathering {
                elapsed: (elapsed + dt).min(duration),
                duration,
                fades,
            },
        }
    }

    /// Whether the fade still needs frames.
    pub(super) fn is_running(self) -> bool {
        match self {
            Self::Opening(_) => true,
            Self::Shown => false,
            Self::Closing(elapsed) => elapsed < CLOSE_FADE_DURATION,
            Self::Gathering {
                elapsed, duration, ..
            } => elapsed < duration,
        }
    }

    /// The fade out, started from wherever the fade in got to, so the panel never jumps.
    pub(super) fn closing_from(self) -> Self {
        let alpha = self.alpha().clamp(0.0, 1.0);
        // `close_fade_alpha` is `(1 - t / CLOSE_FADE_DURATION)^3`.
        Self::Closing((1.0 - alpha.cbrt()) * CLOSE_FADE_DURATION)
    }
}

/// 0 below `edge0`, 1 above `edge1`, and a smooth S-curve between.
pub(super) fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl PanelRuntime<'_> {
    /// Draws the content and presents it on the glass's current shape.
    pub(super) fn render_and_present(&mut self) {
        self.draw_content();
        self.present_dirty(true, None, false);
    }

    /// Shows changed content: at once, or on the frame loop's next frame while one runs.
    pub(super) fn redraw(&mut self) {
        self.redraw_dirty(ContentDirty::All);
    }

    /// Shows a specific changed region (`ContentDirty::Rect` or `ContentDirty::All`).
    pub(super) fn redraw_dirty(&mut self, dirty: ContentDirty) {
        if !dirty.is_dirty() {
            return;
        }
        if self.in_frames {
            self.dirty = self.dirty.merge(dirty);
        } else {
            match dirty {
                ContentDirty::None => {}
                ContentDirty::Rect(r) => {
                    let upload_rect = self.draw_content_region(Some(r));
                    self.present_dirty(true, upload_rect, false);
                }
                ContentDirty::All => self.render_and_present(),
            }
        }
    }

    /// Switches the panel to `mode` at once, its glass and content with it, and has the shell
    /// follow (the Dock, the bars and Settings), the panel staying open.
    pub(super) fn set_theme(&mut self, mode: DockThemeMode) {
        self.theme = self.theme.with_mode(mode);
        self.palette = MenuPalette::for_dock_theme(&self.theme);
        self.ink = GlassInk::of_reach(&self.theme, reach_of(&*self.controller));
        self.turn = None;
        if let Some(on_theme) = self.on_theme {
            on_theme(mode);
        }
        self.redraw();
    }

    /// The panel's glass pieces, in the window's pixels; empty when it is one card.
    pub(super) fn window_tiles(&self, out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        let count = self.controller.glass_tiles(out).min(MAX_GLASS_TILES);
        for tile in &mut out[..count] {
            tile.center[0] += self.cap_x;
            tile.center[1] += self.cap_y;
        }
        count
    }

    /// The card's glass now, in the window's pixels: the rounded card, or the shape it pours
    /// out or gathers back as (`GlassPanelController::glass_body`).
    pub(super) fn body(&self) -> GlassTile {
        let mut body = self.controller.glass_body().unwrap_or(GlassTile {
            center: [self.cap_w * 0.5, self.cap_h * 0.5],
            half_size: [self.cap_w * 0.5, self.cap_h * 0.5],
            radius: self.corner_r,
            lift: 0.0,
        });
        if let Some(shrink) = self.controller.glass_shrink() {
            body = shrink.body(body);
        }
        body.center = [body.center[0] + self.cap_x, body.center[1] + self.cap_y];
        body
    }

    /// How opaque the panel is now.
    fn alpha(&self) -> f32 {
        self.fade.alpha()
            * self
                .controller
                .glass_shrink()
                .map_or(1.0, |shrink| shrink.alpha)
    }

    /// The glass now: the panel's card, as it is shaped now, at the fade's opacity.
    pub(super) fn morph_frame(&self) -> LiquidMorphFrame {
        let body = self.body();
        compute_fade_morph_frame(
            body.center[0],
            body.center[1],
            body.half_size[0] * 2.0,
            body.half_size[1] * 2.0,
            body.radius.min(body.half_size[0]).min(body.half_size[1]),
            self.alpha(),
        )
    }

    /// Advances the fade by `dt`; `false` once it is over (shown, or faded out).
    pub(super) fn step_fade(&mut self, dt: f32) -> bool {
        self.fade = self.fade.advanced(dt);
        self.fade.is_running()
    }

    /// Presents the content on the glass at the fade's opacity. `upload` sends newly drawn
    /// content (full surface when `dirty_rect` is `None`, or just `dirty_rect` via `D3D11_BOX`);
    /// `vsync` queues the frame on the display's next refresh, which paces the fade.
    pub(super) fn present_dirty(
        &mut self,
        upload: bool,
        dirty_rect: Option<ScreenRect>,
        vsync: bool,
    ) {
        let frame = self.morph_frame();
        let alpha = self.alpha();
        let extras = Extras::of(
            &*self.controller,
            [self.cap_x, self.cap_y],
            [self.cap_w, self.cap_h],
        );
        let w = self.win_rect.width as usize;
        let h = self.win_rect.height as usize;

        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let tile_count = self.window_tiles(&mut tiles);
        let turned = self.turn.as_ref().map(|turn| turn.at(Instant::now()));
        let shade = match (self.ink.light_text, turned.unwrap_or(1.0)) {
            (true, t) => t,
            (false, t) => 1.0 - t,
        };
        match &mut self.presenter {
            PanelPresenter::Shader { shader, pixels } => {
                // All of it changes with each frame of a turn, and with the one that ends it.
                let (pixels, upload, dirty_rect) = match (&self.turn, turned) {
                    (Some(turn), Some(t)) if t < 1.0 => {
                        turn.melt(pixels, t, &mut self.turning);
                        (&self.turning, true, None)
                    }
                    (Some(_), _) => (&*pixels, true, None),
                    (None, _) => (&*pixels, upload, dirty_rect),
                };
                let mut morph_fx = frame.morph_fx;
                morph_fx[3] = if self.dock_material { 0.0 } else { 1.0 };
                let material = MenuMaterial::new(
                    frame.body,
                    frame.meniscus,
                    morph_fx,
                    frame.bead,
                    [0.0; 4],
                    [0.0, 0.0],
                    self.scale,
                    &self.theme,
                    &self.palette,
                )
                .with_tiles(&tiles[..tile_count])
                .with_tile_flow(self.controller.glass_flow());
                let material = match self.controller.glass_dye() {
                    Some((index, dye)) => material.with_dye(index, dye),
                    None => material,
                };
                let material = match self.controller.glass_fuse() {
                    Some(fuse) => {
                        let mut fuse = fuse.moved([self.cap_x, self.cap_y]);
                        fuse.light_text = self.ink.light_text;
                        let fused = material
                            .with_dock_pill(&self.theme, self.scale)
                            .with_ambient(self.ambient)
                            .with_fuse(fuse);
                        match self.controller.glass_face() {
                            Some(face) => {
                                let face = face.moved([self.cap_x, self.cap_y]);
                                fused.with_face(&face, self.scale, &self.theme)
                            }
                            None => fused,
                        }
                    }
                    None => {
                        let text = GlassText {
                            light: self.ink.light_text,
                            shade,
                            busy: self.busy,
                            moving: false,
                        };
                        extras.on(material.with_text(text, &self.theme))
                    }
                };
                let _ = shader.present_region(
                    upload.then_some((pixels.as_slice(), dirty_rect)),
                    material.with_shade(shade),
                    vsync,
                );
                if turned.is_some_and(|t| t >= 1.0) {
                    self.turn = None;
                }
            }
            PanelPresenter::Layered { dib, pixels } => {
                let len = w * h;
                dib.pixels_mut()[..len].copy_from_slice(&pixels[..len]);
                let pt_src = POINT { x: 0, y: 0 };
                let pt_dst = POINT {
                    x: self.win_rect.x,
                    y: self.win_rect.y,
                };
                let size = SIZE {
                    cx: self.win_rect.width,
                    cy: self.win_rect.height,
                };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let screen_dc = unsafe { GetDC(None) };
                let _ = unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        Some(screen_dc),
                        Some(&pt_dst),
                        Some(&size),
                        Some(dib.mem_dc()),
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                };
                let _ = unsafe { ReleaseDC(None, screen_dc) };
            }
        }
    }

    /// Whether the content is drawn as on dark glass, its text light: as the theme is, or on the
    /// Dock's glass set clearer than that as what is behind it asks.
    pub(super) fn dark_content(&self) -> bool {
        if matches!(self.presenter, PanelPresenter::Shader { .. }) {
            self.ink.light_text
        } else {
            self.theme.mode.is_dark()
        }
    }

    /// Has the text on clear glass follow what is behind it. What is read comes a
    /// little after it is asked for: from the next frame, or from a timer with none to come.
    pub(super) fn follow_ink(&mut self) {
        let fused = self.controller.glass_fuse().is_some();
        let PanelPresenter::Shader { shader, pixels } = &mut self.presenter else {
            return;
        };
        let card = [
            self.cap_x + self.cap_w * 0.5,
            self.cap_y + self.cap_h * 0.5,
            self.cap_w * 0.5,
            self.cap_h * 0.5,
        ];
        let (behind, more) = shader.read_behind(card);
        let (busy, moving) = behind.map_or((0.0, false), |behind| {
            self.busy_easing.toward(behind.busy(), Instant::now())
        });
        let dynamic = self.theme.mode.is_dynamic();
        let dimming = dynamic && (self.ambient - self.ink.ambient).abs() > 0.01;
        if (more || (moving && !fused) || dimming) && !self.in_frames {
            // SAFETY: This thread's own window; the timer ends with it.
            let _ = unsafe { SetTimer(Some(self.hwnd), INK_TIMER_ID, INK_TIMER_MS, None) };
        }
        if let Some(behind) = behind {
            let was = self.ink;
            let reach = reach_of(&*self.controller);
            self.ink = was.following(&behind, &self.theme, reach);
            if self.turn.is_some() {
                // One turn at a time: a backdrop that flashes does not have it flicker.
                self.ink.light_text = was.light_text;
            }
            let busy = std::mem::replace(&mut self.busy, busy);
            let ambient = self
                .ambient_easing
                .toward(self.ink.ambient, Instant::now())
                .0;
            let dynamic = dynamic && std::mem::replace(&mut self.ambient, ambient) != ambient;
            if was.light_text != self.ink.light_text {
                // With the first colours read as it opens there is nothing to turn from yet.
                if was.ambient > 0.0 {
                    self.turn = Some(InkTurn {
                        from: pixels.clone(),
                        since: Instant::now(),
                    });
                }
                self.redraw();
            } else if (dynamic || (!fused && busy != self.busy)) && !self.in_frames {
                self.present_dirty(false, None, false);
            }
        }
    }

    /// Keeps the picture of a page the panel has turned away from, which is still in its pixels.
    pub(super) fn take_page_left(&mut self) {
        let Some(left) = self.controller.page_left() else {
            return;
        };
        let PanelPresenter::Shader { shader, pixels } = &mut self.presenter else {
            return;
        };
        let size = (self.win_rect.width as usize, self.win_rect.height as usize);
        let gone = picture_of(
            pixels,
            size,
            (self.cap_x, self.cap_y),
            &left,
            &self.page_gone,
        );
        let _ = shader.set_going(gone.at, &gone.pixels);
        self.page_gone = gone;
    }

    /// Draws the panel's full content into the presenter's pixels.
    pub(super) fn draw_content(&mut self) {
        let _ = self.draw_content_region(None);
    }

    /// Draws either the full panel (`dirty == None`) or only the card-local rectangle
    /// `dirty == Some(r)` (on the GPU shader path), returning the window-local `ScreenRect`
    /// to upload via `D3D11_BOX` (`None` = upload full texture).
    pub(super) fn draw_content_region(&mut self, dirty: Option<UiRect>) -> Option<ScreenRect> {
        let w = self.win_rect.width as usize;
        let h = self.win_rect.height as usize;
        let is_shader = matches!(self.presenter, PanelPresenter::Shader { .. });
        let dark = self.dark_content();
        self.take_page_left();

        if is_shader && let Some(card_rect) = dirty {
            let x0 = ((self.cap_x + card_rect.x).floor() as i32).clamp(0, w as i32);
            let y0 = ((self.cap_y + card_rect.y).floor() as i32).clamp(0, h as i32);
            let x1 = ((self.cap_x + card_rect.right()).ceil() as i32).clamp(0, w as i32);
            let y1 = ((self.cap_y + card_rect.bottom()).ceil() as i32).clamp(0, h as i32);
            if x1 <= x0 || y1 <= y0 {
                return Some(ScreenRect::new(0, 0, 0, 0));
            }
            let dst = match &mut self.presenter {
                PanelPresenter::Shader { pixels, .. } | PanelPresenter::Layered { pixels, .. } => {
                    pixels.as_mut_slice()
                }
            };
            let (ux0, ux1) = (x0 as usize, x1 as usize);
            for py in y0 as usize..y1 as usize {
                dst[py * w + ux0..py * w + ux1].fill(0);
            }
            let mut clip = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
            if self.controller.clips_to_body()
                && let Some(b) = self.controller.glass_body()
            {
                let (cx, cy) = (b.center[0] + self.cap_x, b.center[1] + self.cap_y);
                let [hw, hh] = b.half_size;
                clip = [
                    clip[0].max(cx - hw),
                    clip[1].max(cy - hh),
                    clip[2].min(cx + hw),
                    clip[3].min(cy + hh),
                ];
            }
            let mut canvas = PanelCanvas {
                buf: dst,
                w,
                h,
                ox: self.cap_x,
                oy: self.cap_y,
                scale: self.scale,
                dark,
                fonts: &mut self.fonts,
                accent: xrgb_to_rgb(self.palette.accent),
                ink: 1.0,
                clip: Some(clip),
                // Preserve full-panel `self.hover_zones` on partial redraws.
                hot: Vec::new(),
            };
            self.controller.draw(&mut canvas, self.hover_pt);
            return Some(ScreenRect::new(x0, y0, x1 - x0, y1 - y0));
        }

        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let tile_count = if is_shader {
            0
        } else {
            self.window_tiles(&mut tiles)
        };
        let card = self.body();
        let dst = match &mut self.presenter {
            PanelPresenter::Shader { pixels, .. } | PanelPresenter::Layered { pixels, .. } => {
                pixels.as_mut_slice()
            }
        };
        dst.fill(0);

        if !is_shader {
            // Draw translucent glass card directly for CPU fallback.
            let dark = self.theme.mode.is_dark();
            let card_rgb = if dark { (28, 32, 42) } else { (246, 249, 254) };
            let card_a = if dark { 0.90 } else { 0.92 };
            let pieces = if tile_count > 0 {
                &tiles[..tile_count]
            } else {
                std::slice::from_ref(&card)
            };
            for py in 0..h {
                for px in 0..w {
                    let d = pieces.iter().fold(f32::MAX, |d, t| {
                        d.min(sd_rounded_box(
                            px as f32 + 0.5 - t.center[0],
                            py as f32 + 0.5 - t.center[1],
                            t.half_size[0],
                            t.half_size[1],
                            t.radius,
                        ))
                    });
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.005 {
                        dst[py * w + px] = premul_argb(
                            card_rgb.0,
                            card_rgb.1,
                            card_rgb.2,
                            (cov * card_a * 255.0) as u8,
                        );
                    }
                }
            }
        }

        {
            // Content shows only inside the glass while it pours out or gathers back.
            let clips = !is_shader || self.controller.clips_to_body();
            let clip = self.controller.glass_body().filter(|_| clips).map(|b| {
                let (cx, cy) = (b.center[0] + self.cap_x, b.center[1] + self.cap_y);
                let [hw, hh] = b.half_size;
                [cx - hw, cy - hh, cx + hw, cy + hh]
            });
            let mut canvas = PanelCanvas {
                buf: dst,
                w,
                h,
                ox: self.cap_x,
                oy: self.cap_y,
                scale: self.scale,
                dark,
                fonts: &mut self.fonts,
                accent: xrgb_to_rgb(self.palette.accent),
                ink: 1.0,
                clip,
                hot: {
                    let mut hot = std::mem::take(&mut self.hover_zones);
                    hot.clear();
                    hot
                },
            };
            self.controller.draw(&mut canvas, self.hover_pt);
            self.hover_zones = canvas.hot;
        }
        None
    }

    pub(super) fn inside_card(&self, lx: f32, ly: f32) -> bool {
        lx >= 0.0 && lx <= self.cap_w && ly >= 0.0 && ly <= self.cap_h
    }

    pub(super) fn apply_action(&mut self, action: PanelAction) {
        match action {
            PanelAction::None => {}
            PanelAction::Redraw => self.redraw(),
            PanelAction::SetTheme(mode) => self.set_theme(mode),
            PanelAction::Close(outcome) => {
                self.outcome = outcome;
                self.done.store(true, Ordering::Release);
            }
            PanelAction::ContextMenu { x, y, entries } => {
                if !entries.is_empty() {
                    self.pending_context_menu = Some((x, y, entries));
                }
            }
        }
    }
}

/// Whether a drawing that asked about the pointer over `zones` comes out the same with the
/// pointer at `a` as at `b`: both over the same ones of them.
pub(super) fn hover_draws_alike(
    zones: &[UiRect],
    a: Option<(f32, f32)>,
    b: Option<(f32, f32)>,
) -> bool {
    let over = |pt: Option<(f32, f32)>, r: &UiRect| pt.is_some_and(|(x, y)| r.contains(x, y));
    zones.iter().all(|r| over(a, r) == over(b, r))
}

static PANEL_CLASS_REG: OnceLock<()> = OnceLock::new();
/// The longest a running animation goes without a frame, whatever its swap chain says.
const FRAME_STALL: Duration = Duration::from_millis(50);
/// `WM_MOUSELEAVE` (winuser.h), which the `windows` crate keeps in a feature this crate omits.
const WM_MOUSELEAVE: u32 = 0x02A3;
const PANEL_TIMER_ID: usize = 99;
/// Fetches what was read behind the panel (`PanelRuntime::follow_ink`) while it draws no frames.
const INK_TIMER_ID: usize = 100;
const INK_TIMER_MS: u32 = 40;
/// The one time a panel asked for (`GlassPanelController::alarm`).
const ALARM_TIMER_ID: usize = 101;
/// Posted to a panel by what it watches on another thread (`PanelWake`).
const WM_APP_PANEL_WAKE: u32 = 0x8000 + 48;

/// Wakes an open panel from another thread: its `on_wake` runs on the panel's own thread.
#[derive(Clone, Copy)]
pub(super) struct PanelWake(pub(super) isize);

impl PanelWake {
    pub(super) fn wake(self) {
        // SAFETY: Posting needs no ownership; a panel already gone just fails to take it.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.0 as *mut c_void)),
                WM_APP_PANEL_WAKE,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// The bar item under `(x, y)` on screen that scrubbing would switch to: not the one open.
pub(super) fn scrub_target_at(
    targets: &[BarScrubTarget],
    current: Option<TopBarItemId>,
    (x, y): (i32, i32),
) -> Option<TopBarItemId> {
    targets
        .iter()
        .find(|target| target.screen_rect.contains(x, y))
        .map(|target| target.item_id)
        .filter(|&item| Some(item) != current)
}

/// How far past the turn of a second the clock's timer aims, so it never wakes just before.
pub(super) const SECOND_SLACK_MS: u32 = 15;

/// How long from a reading `millisecond` into its second until just past the next one.
pub(super) fn ms_to_next_second(millisecond: u16) -> u32 {
    1000 - u32::from(millisecond.min(999)) + SECOND_SLACK_MS
}

/// Scrubbing along the top bar without polling the pointer: the bar's windows share this
/// thread, so the pointer's moves over them (and over the panel) come through the panel's own
/// message loop and are read here before they are dispatched. A move onto another bar item
/// closes the panel for that item's.
pub(super) fn scrub_on_move(rt: &mut PanelRuntime<'_>, msg: &MSG) {
    if msg.message != WM_MOUSEMOVE
        || rt.dragging
        || !rt.controller.supports_scrub()
        || rt.done.load(Ordering::Acquire)
    {
        return;
    }
    if let Some(item) = scrub_target_at(rt.scrub_targets, rt.scrub_current, (msg.pt.x, msg.pt.y)) {
        rt.outcome = PanelOutcome::ScrubTo(item);
        rt.done.store(true, Ordering::Release);
    }
}

/// Sets the alarm the panel wants after the message it was just given, if any.
fn set_alarm(rt: &mut PanelRuntime<'_>) {
    if let Some(ms) = rt.controller.alarm() {
        // SAFETY: This thread's own window; the timer ends with it.
        let _ = unsafe { SetTimer(Some(rt.hwnd), ALARM_TIMER_ID, ms, None) };
    }
}

/// Whether a panel was left from its own menu: the menu lost the front, and no window of the
/// panel's has it now. The panel, which had given it to the menu, is not told.
pub(super) fn left_from_menu(menu: GlassMenuOutcome, front: Front) -> bool {
    menu == GlassMenuOutcome::LostFront && !front.can_be_parked()
}

pub(super) fn ensure_panel_class() {
    PANEL_CLASS_REG.get_or_init(|| {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(panel_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: w!("MakoShellGlassPanel"),
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };
    });
}

unsafe extern "system" fn panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let rt = unsafe { &mut *(raw as *mut PanelRuntime<'_>) };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32 - rt.win_rect.x;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 - rt.win_rect.y;
            let (lx, ly) = (x as f32 - rt.cap_x, y as f32 - rt.cap_y);
            if !rt.inside_card(lx, ly) && rt.controller.passes_click(lx, ly) {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            if let PanelPresenter::Shader { shader, .. } = &mut rt.presenter {
                let _ = shader.present_backdrop();
            }
            rt.follow_ink();
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == INK_TIMER_ID {
                // SAFETY: This thread's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), INK_TIMER_ID) };
                rt.follow_ink();
            }
            if wparam.0 == ALARM_TIMER_ID {
                // SAFETY: This thread's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), ALARM_TIMER_ID) };
                if rt.controller.on_alarm() {
                    rt.redraw();
                }
            }
            if wparam.0 == PANEL_TIMER_ID {
                if rt.controller.on_timer() {
                    rt.redraw();
                }
                // The panel may time its next tick afresh.
                unsafe {
                    match rt.controller.wants_timer_ms() {
                        Some(ms) => {
                            let _ = SetTimer(Some(hwnd), PANEL_TIMER_ID, ms, None);
                        }
                        None => {
                            let _ = KillTimer(Some(hwnd), PANEL_TIMER_ID);
                        }
                    }
                }
            }
            return LRESULT(0);
        }
        WM_APP_PANEL_WAKE => {
            if rt.controller.on_wake() {
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.tracking_leave {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                rt.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
            }
            if rt.dragging {
                if rt.last_hover_render.elapsed() >= Duration::from_millis(8) {
                    let dirty = rt.controller.drag_dirty(lx, ly);
                    if dirty.is_dirty() {
                        rt.last_hover_render = Instant::now();
                        rt.redraw_dirty(dirty);
                    }
                }
                return LRESULT(0);
            }
            let next_hover = rt.inside_card(lx, ly).then_some((lx, ly));
            if next_hover == rt.hover_pt {
                return LRESULT(0);
            }
            if hover_draws_alike(&rt.hover_zones, rt.hover_pt, next_hover) {
                // Still over what it was over: the panel hears of the move (its springs may
                // follow the pointer), but nothing it drew has changed, so nothing is redrawn.
                rt.hover_pt = next_hover;
                rt.controller.on_hover(next_hover);
            } else if next_hover.is_none()
                || rt.in_frames
                || rt.last_hover_render.elapsed() >= Duration::from_millis(16)
            {
                rt.hover_pt = next_hover;
                rt.last_hover_render = Instant::now();
                rt.controller.on_hover(next_hover);
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            rt.tracking_leave = false;
            if rt.hover_pt.is_some() && !rt.dragging {
                let alike = hover_draws_alike(&rt.hover_zones, rt.hover_pt, None);
                rt.hover_pt = None;
                rt.controller.on_hover(None);
                if !alike {
                    rt.redraw();
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.inside_card(lx, ly) {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            rt.dragging = true;
            let action = rt.controller.on_click(lx, ly);
            rt.apply_action(action);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if rt.dragging {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let lx = x - rt.cap_x;
                let ly = y - rt.cap_y;
                rt.dragging = false;
                let action = rt.controller.on_release(lx, ly);
                rt.controller.on_drag_end();
                match action {
                    PanelAction::None => rt.redraw(),
                    other => rt.apply_action(other),
                }
            }
            return LRESULT(0);
        }
        WM_XBUTTONDOWN => {
            let btn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let delta = match btn {
                1 => -1,
                2 => 1,
                _ => 0,
            };
            if delta != 0 {
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(1);
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.inside_card(lx, ly) {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            let action = rt.controller.on_right_click(lx, ly);
            rt.apply_action(action);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if rt.dragging {
                return LRESULT(0);
            }
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            if rt.controller.on_wheel(delta * 3.0) {
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
                let delta = if vk == VK_LEFT.0 { -1 } else { 1 };
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(0);
            }
            // F10 comes as one of these: with Shift it is the menu key.
            if vk == VK_F10.0 {
                let action = rt.controller.on_key(vk);
                rt.apply_action(action);
                return LRESULT(0);
            }
            // Let system keys (Alt+F4, Alt+Space) keep their OS defaults.
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_BROWSER_BACK.0 || vk == VK_BROWSER_FORWARD.0 {
                let delta = if vk == VK_BROWSER_BACK.0 { -1 } else { 1 };
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(0);
            }
            let ctrl_down = current_ui_modifiers().ctrl;
            if ctrl_down && (vk == VK_OEM_4.0 || vk == VK_OEM_6.0) {
                let delta = if vk == VK_OEM_4.0 { -1 } else { 1 };
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(0);
            }
            if rt.controller.supports_scrub()
                && !rt.scrub_targets.is_empty()
                && (vk == VK_LEFT.0 || vk == VK_RIGHT.0)
            {
                let delta = if vk == VK_LEFT.0 { -1 } else { 1 };
                match rt.controller.on_key(vk) {
                    PanelAction::None => {
                        rt.outcome = PanelOutcome::NavigateHorizontal(delta);
                        rt.done.store(true, Ordering::Release);
                    }
                    other => rt.apply_action(other),
                }
                return LRESULT(0);
            }
            let action = rt.controller.on_key(vk);
            rt.apply_action(action);
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(ch) =
                crate::app_kit::input::whole_character(&mut rt.half_typed, wparam.0 as u32)
                && rt.controller.on_char(ch)
            {
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE
                && !rt.context_menu_open
                && rt.opened_at.elapsed() >= Duration::from_millis(80)
            {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        WM_APP_DISMISS_POPUP => {
            // A click on the Dock or the top bar closes the panel: at once when something opens
            // in its place, with its own closing motion when its item was clicked again.
            rt.outcome = PanelOutcome::Closed;
            rt.dismissed = wparam.0 == 0;
            rt.done.store(true, Ordering::Release);
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CANCELMODE | WM_CLOSE => {
            if msg == WM_CLOSE
                || (!rt.context_menu_open && rt.opened_at.elapsed() >= Duration::from_millis(80))
            {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Plays a panel's frames at the display's pace (its fade, and its own animations), then
/// returns once they have settled, so an idle panel draws nothing.
///
/// Input stays live meanwhile: messages are dispatched to the window procedure as usual, and a
/// redraw they ask for lands on the next frame. While open (`open_done` given), closing the panel
/// ends the frames at once. While closing (`None`), the panel no longer takes input and the
/// frames end with the fade out.
pub(super) fn run_frames(
    rt_ptr: *mut PanelRuntime<'_>,
    waitable: Option<HANDLE>,
    clock: Option<&DisplayClock>,
    open_done: Option<&AtomicBool>,
) {
    let started = Instant::now();
    let mut last = started;
    let mut frames = 0u32;
    let mut worst_gap = Duration::ZERO;
    // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
    let fading_at_start = unsafe {
        (*rt_ptr).in_frames = true;
        (*rt_ptr).fade.is_running()
    };
    // Each frame waits for the swap chain to take one (it wakes on the display's refresh after
    // a VSync present), as the menus do; input wakes the wait too and is dispatched first. On a
    // display that refreshes at a pace of its own, `clock` is waited for instead.
    let waitable = waitable.map(|chain| clock.map_or(chain, DisplayClock::handle));
    let mut frame_slot = waitable.is_none();
    let hr_timer = waitable.is_none().then(HighResTimer::new).flatten();
    let frame_period = primary_refresh_period();
    let mut next_frame_at = started;
    'frames: loop {
        // The window procedure only borrows the runtime within `DispatchMessageW`. A queue that
        // never empties (the pointer moving over the Dock) gives way to the frame in time.
        let pumped = pump_for_frame(|msg| {
            if open_done.is_some() {
                // SAFETY: Read before dispatching, outside the window procedure's borrow.
                scrub_on_move(unsafe { &mut *rt_ptr }, msg);
            }
            // SAFETY: Dispatches this thread's own message.
            unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            }
            if open_done.is_some() {
                // SAFETY: The window procedure's borrow has ended.
                set_alarm(unsafe { &mut *rt_ptr });
            }
            true
        });
        if pumped == Pump::Quit {
            if let Some(done) = open_done {
                done.store(true, Ordering::Release);
            }
            break 'frames;
        }
        if open_done.is_some_and(|done| done.load(Ordering::Acquire)) {
            break;
        }
        if open_done.is_some() && unsafe { (*rt_ptr).pending_context_menu.is_some() } {
            break;
        }
        if let Some(handle) = waitable
            && !frame_slot
        {
            // The swap chain is asked first, so queued messages never keep a ready frame
            // waiting, and a frame comes at least every `FRAME_STALL` whatever it says.
            if let Some(clock) = clock {
                clock.arm();
            }
            let ready = if clock.is_some() {
                // SAFETY: The clock owns `handle` for the panel's lifetime.
                unsafe { WaitForSingleObject(handle, 0) == WAIT_OBJECT_0 }
            } else {
                // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
                unsafe { (*rt_ptr).presenter.take_turn() }
            };
            frame_slot = ready || last.elapsed() >= FRAME_STALL;
            if !frame_slot {
                // SAFETY: The swap chain or the clock owns `handle` for the panel's lifetime.
                let wait = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(&[handle]),
                        100,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                };
                // A frame slot, or no wake-up within 100 ms (never stall the frames).
                frame_slot = wait == WAIT_TIMEOUT
                    || wait == WAIT_OBJECT_0
                        // SAFETY: As for `take_turn`.
                        && (clock.is_some() || unsafe { (*rt_ptr).presenter.turn_came() });
                continue;
            }
        } else if waitable.is_none() {
            // CPU fallback pacing via `HighResTimer` + `MsgWaitForMultipleObjectsEx` so input
            // messages wake immediately instead of blocking behind `std::thread::sleep`.
            let now = Instant::now();
            if now < next_frame_at {
                let remaining = next_frame_at - now;
                if let Some(handle) = hr_timer.as_ref().and_then(|timer| timer.arm(remaining)) {
                    // SAFETY: `handle` is owned by `hr_timer` for the duration of `run_frames`.
                    let _ = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            Some(&[handle]),
                            100,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                } else {
                    let wait_ms = (remaining.as_millis() as u32).clamp(1, 50);
                    // SAFETY: Message-aware wait with no kernel handles; wakes immediately on input.
                    let _ = unsafe {
                        MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                    };
                }
                continue;
            }
            next_frame_at = now + frame_period;
        }
        frame_slot = waitable.is_none();
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.025);
        worst_gap = worst_gap.max(now - last);
        last = now;
        // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
        let runtime = unsafe { &mut *rt_ptr };
        let fading = runtime.step_fade(dt);
        let animating = runtime.controller.is_animating();
        let anim_dirty = if animating {
            runtime.controller.animate_dirty(dt)
        } else {
            ContentDirty::None
        };
        let dirty = std::mem::replace(&mut runtime.dirty, ContentDirty::None).merge(anim_dirty);
        match dirty {
            ContentDirty::None => {
                runtime.present_dirty(false, None, true);
            }
            ContentDirty::Rect(r) => {
                let upload_rect = runtime.draw_content_region(Some(r));
                runtime.present_dirty(true, upload_rect, true);
            }
            ContentDirty::All => {
                runtime.draw_content();
                runtime.present_dirty(true, None, true);
            }
        }
        frames += 1;
        runtime.follow_ink();
        let settled = if open_done.is_some() {
            !fading
                && !runtime.controller.is_animating()
                && !runtime.dirty.is_dirty()
                && runtime.turn.is_none()
        } else {
            !fading
        };
        if settled {
            crate::probe_dwm_visual::capture_log(&format!(
                "panel_frames: {} in {frames} frames, {:.0} ms, worst gap {:.1} ms",
                match (open_done.is_some(), fading_at_start) {
                    (false, _) => "fade out",
                    (true, true) => "fade in",
                    (true, false) => "animation",
                },
                started.elapsed().as_secs_f32() * 1000.0,
                worst_gap.as_secs_f32() * 1000.0
            ));
            break;
        }
    }
    // SAFETY: As above; the loop's borrow has ended.
    let runtime = unsafe { &mut *rt_ptr };
    runtime.in_frames = false;
    if open_done.is_some() {
        runtime.follow_ink();
    }
    let trailing = std::mem::replace(&mut runtime.dirty, ContentDirty::None);
    if trailing.is_dirty() && open_done.is_some_and(|done| !done.load(Ordering::Acquire)) {
        runtime.redraw_dirty(trailing);
    }
}

/// `on_theme` applies a theme the panel picks to the shell while it stays open (Control
/// Center's Appearance switch); `None` for panels that pick none.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_glass_panel<'a>(
    anchor: (i32, i32),
    placement: AnchorPlacement,
    centered_in_monitor: bool,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &'a [BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    controller: &'a mut dyn GlassPanelController,
    on_theme: Option<&'a dyn Fn(DockThemeMode)>,
) -> PanelOutcome {
    ensure_panel_class();
    let hands_back_foreground = backdrop.hands_back_foreground;
    let scale = dpi_scale.clamp(1.0, 2.5);
    let (dip_w, dip_h) = controller.size_dip();
    let cap_w = (dip_w * scale).round() as i32;
    let cap_h = (dip_h * scale).round() as i32;
    let shadow_pad = (28.0 * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;

    let (cap_screen_x, cap_screen_y) = if let Some(origin) = controller.card_origin() {
        origin
    } else if centered_in_monitor {
        (
            monitor_rect.x + (monitor_rect.width - cap_w) / 2,
            monitor_rect.y + ((monitor_rect.height as f32) * 0.22).round() as i32,
        )
    } else {
        let (ox, oy, _) =
            compute_menu_origin(anchor, (cap_w, cap_h), monitor_rect, placement, margin, gap);
        (ox, oy)
    };

    let [pad_l, pad_t, pad_r, pad_b] = controller.window_pads().unwrap_or([shadow_pad; 4]);
    let win_w = cap_w + pad_l + pad_r;
    let win_h = cap_h + pad_t + pad_b;
    let win_rect = ScreenRect::new(cap_screen_x - pad_l, cap_screen_y - pad_t, win_w, win_h);
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let pixels_len = (win_w as usize) * (win_h as usize);

    // Prefer GPU `MenuShader` (exact same glass as Dock & menus) with automatic CPU fallback.
    let mut presenter_opt: Option<(HWND, PanelPresenter)> = None;
    if let Some(ctx) = backdrop.dcomp_ctx
        && let Ok(hwnd) = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("MakoShellGlassPanel"),
                w!("Mako Glass Panel"),
                WS_POPUP,
                win_rect.x,
                win_rect.y,
                win_rect.width,
                win_rect.height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
    {
        let uses_dwm = backdrop
            .capture_source
            .is_some_and(CaptureSource::uses_dwm_visual);
        let excluded = if uses_dwm {
            let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
            set_excluded_from_live_preview(hwnd, true)
        } else {
            unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
        };
        if excluded
            && let Ok(mut shader) = MenuShader::new(ctx, hwnd, win_rect, backdrop.capture_source)
        {
            // Redrawn at rest too (`redraw_dirty`), without waiting for a turn.
            shader.count_turns();
            if let Some(wh) = shader.waitable_handle() {
                let _ = unsafe { WaitForSingleObject(wh, 100) };
            }
            presenter_opt = Some((
                hwnd,
                PanelPresenter::Shader {
                    shader: Box::new(shader),
                    pixels: vec![0u32; pixels_len],
                },
            ));
        } else {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    let (hwnd, presenter) = if let Some(p) = presenter_opt {
        p
    } else {
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("MakoShellGlassPanel"),
                w!("Mako Glass Panel"),
                WS_POPUP,
                win_rect.x,
                win_rect.y,
                win_rect.width,
                win_rect.height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }) else {
            return PanelOutcome::Closed;
        };
        let Ok(dib) = DibSurface::new(win_w as u32, win_h as u32) else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return PanelOutcome::Closed;
        };
        (
            hwnd,
            PanelPresenter::Layered {
                dib,
                pixels: vec![0u32; pixels_len],
            },
        )
    };

    let disable: i32 = 1;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };

    let done = Arc::new(AtomicBool::new(false));
    // The same palette as the menus, so the user's glass settings reach the panels too.
    let palette = MenuPalette::for_dock_theme(theme);
    let corner_r = (controller.corner_radius_dip() * scale).round();
    let waitable = match &presenter {
        PanelPresenter::Shader { shader, .. } => shader.waitable_handle(),
        PanelPresenter::Layered { .. } => None,
    };
    let clock = DisplayClock::of(monitor_rect);
    // Scrubbing the top bar needs no timer: `scrub_on_move` reads the pointer's moves.
    let timer_ms = controller.wants_timer_ms();
    // A panel whose glass grows in by itself needs no fade in on top.
    let fades_in = !backdrop.instant_open && !controller.morphs_open();

    // Control Center's text is light from its first frame, not after a look behind.
    let first_ink = GlassInk::of_reach(theme, reach_of(&*controller));
    let mut runtime = PanelRuntime {
        hwnd,
        win_rect,
        cap_x: pad_l as f32,
        cap_y: pad_t as f32,
        cap_w: cap_w as f32,
        cap_h: cap_h as f32,
        corner_r,
        scale,
        theme: theme.clone(),
        palette,
        fonts: PanelFonts::new(scale),
        presenter,
        controller,
        on_theme,
        scrub_targets,
        scrub_current,
        ink: first_ink,
        busy: 0.0,
        busy_easing: Easing::default(),
        ambient: 0.0,
        ambient_easing: Easing::default(),
        turn: None,
        turning: Vec::new(),
        page_gone: PagePicture::default(),
        hover_pt: None,
        hover_zones: Vec::new(),
        last_hover_render: Instant::now(),
        dragging: false,
        outcome: PanelOutcome::Closed,
        done: Arc::clone(&done),
        opened_at: Instant::now(),
        dock_material: backdrop.dock_material,
        fade: if fades_in {
            PanelFade::Opening(0.0)
        } else {
            PanelFade::Shown
        },
        in_frames: false,
        dirty: ContentDirty::None,
        tracking_leave: false,
        dismissed: false,
        pending_context_menu: None,
        context_menu_open: false,
        half_typed: 0,
    };

    if matches!(runtime.presenter, PanelPresenter::Layered { .. }) {
        runtime.controller.without_gpu();
    }
    runtime.controller.wake_with(PanelWake(hwnd.0 as isize));
    runtime
        .controller
        .on_open(!backdrop.instant_open, (cap_screen_x, cap_screen_y));
    runtime.render_and_present();

    let controller_insists = runtime.controller.insists_on_foreground();
    let rt_ptr: *mut PanelRuntime<'_> = &mut runtime;
    // A test's window leaves the focus with what the user is at.
    let (show, stay) = if cfg!(test) {
        (SW_SHOWNOACTIVATE, SWP_NOACTIVATE)
    } else {
        (SW_SHOW, Default::default())
    };
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, rt_ptr as isize);
        let _ = ShowWindow(hwnd, show);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | stay,
        );
        if !cfg!(test) {
            let _ = SetForegroundWindow(hwnd);
            if controller_insists && GetForegroundWindow() != hwnd {
                crate::tracker::take_foreground(hwnd);
            }
        }
        (*rt_ptr).controller.on_shown();
        if !cfg!(test) {
            let _ = SetFocus(Some(hwnd));
        }
        if let Some(ms) = timer_ms {
            let _ = SetTimer(Some(hwnd), PANEL_TIMER_ID, ms, None);
        }
    }
    // Start the activation grace window only after first render + ShowWindow so GPU shader
    // initialization cannot eat into the grace period and cause premature focus-loss dismissal.
    runtime.opened_at = Instant::now();

    if fades_in {
        run_frames(rt_ptr, waitable, clock.as_ref(), Some(&done));
    }
    while !done.load(Ordering::Acquire) {
        // Run any deferred context menu outside `DispatchMessageW` so the panel window stays
        // alive and re-entrancy into `panel_wnd_proc` cannot occur.
        if let Some((lx, ly, entries)) = unsafe { (*rt_ptr).pending_context_menu.take() } {
            let menu_theme = unsafe {
                let rt = &mut *rt_ptr;
                rt.context_menu_open = true;
                rt.theme.clone()
            };
            let menu_anchor = (
                cap_screen_x + lx.round() as i32,
                cap_screen_y + ly.round() as i32,
            );
            let menu_backdrop = GlassBackdropContext {
                dcomp_ctx: backdrop.dcomp_ctx,
                capture_source: backdrop.capture_source,
                host_backdrop: backdrop.host_backdrop,
                liquid_droplet: false,
                dock_material: false,
                hands_back_foreground: false,
                instant_open: false,
            };
            let picked = show_glass_menu_with_scrub(
                menu_anchor,
                monitor_rect,
                AnchorPlacement::BelowLeft,
                &menu_theme,
                dpi_scale,
                &entries,
                menu_backdrop,
                &[],
                None,
            );
            let left = left_from_menu(picked, Front::now());
            unsafe {
                let rt = &mut *rt_ptr;
                rt.context_menu_open = false;
                if let GlassMenuOutcome::Selected(id) = picked {
                    let action = rt.controller.on_context_menu(id);
                    rt.apply_action(action);
                }
                if left {
                    rt.outcome = PanelOutcome::Closed;
                    done.store(true, Ordering::Release);
                }
                if !done.load(Ordering::Acquire) {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                    rt.redraw();
                }
            }
            continue;
        }
        // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
        if unsafe {
            (*rt_ptr).controller.is_animating()
                || (*rt_ptr).dirty.is_dirty()
                || (*rt_ptr).turn.is_some()
        } {
            // A hover, a press, a toggle or what is behind set the panel moving: play it, then idle again.
            run_frames(rt_ptr, waitable, clock.as_ref(), Some(&done));
            continue;
        }
        // Not `GetMessageW`: another window coming forward is told by a sent message, which that
        // answers without waking, and the panel would stand there, closed for all but the eye.
        let pumped = wait_and_pump(|msg| {
            // SAFETY: Read before dispatching, outside the window procedure's borrow.
            scrub_on_move(unsafe { &mut *rt_ptr }, msg);
            // SAFETY: Dispatches this thread's own message; the borrow has ended after it.
            unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
                set_alarm(&mut *rt_ptr);
            }
            !done.load(Ordering::Acquire)
        });
        if matches!(pumped, Pump::Quit | Pump::Stopped) {
            break;
        }
    }

    let outcome = runtime.outcome.clone();
    unsafe {
        let _ = KillTimer(Some(hwnd), PANEL_TIMER_ID);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    // Scrubbing swaps panels at once, as it swaps menus, and the Dock's menu takes the panel's
    // place at once; any other close plays the panel's own closing motion, or fades it out.
    if !runtime.dismissed
        && !matches!(
            outcome,
            PanelOutcome::ScrubTo(_) | PanelOutcome::NavigateHorizontal(_)
        )
    {
        runtime.fade = match runtime.controller.on_close() {
            Some(duration) => PanelFade::Gathering {
                elapsed: 0.0,
                duration,
                fades: runtime.controller.fades_closing(),
            },
            None => runtime.fade.closing_from(),
        };
        run_frames(&raw mut runtime, waitable, clock.as_ref(), None);
    }
    if hands_back_foreground {
        // A top-bar panel keeps the foreground in Mako as it closes: the next popup takes it
        // over, or the caller hands it back to the app.
        park_foreground_for_next_popup();
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    drop(runtime);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    outcome
}
