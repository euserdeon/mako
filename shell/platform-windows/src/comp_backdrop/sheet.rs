//! A sheet over a window, coming and going as Apple's do. Its shape, its shadow and what is on it
//! are visuals of their own, so the shape can turn from a popover into the sheet with nothing on
//! it stretched: the corners stay round, the contents keep their proportions and come into focus.
//! The compositor moves it all; nothing is drawn for it.

use super::*;
use mako_ui::geom::RectF;
use std::time::Instant;
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{CompositionColorBrush, CompositionObject, LinearEasingFunction};
use windows_numerics::Vector3;

/// A sheet, in the window's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub rect: RectF,
    pub radius: f32,
    /// The popover it turns from. Without one it comes in where it stays.
    pub from: Option<RectF>,
    /// The button it goes back into, when it came from its popover.
    pub home: Option<RectF>,
    pub window: (f32, f32),
    /// How much black goes over the window behind it (0..1).
    pub shade: f32,
    pub fill: u32,
    pub scale: f32,
}

/// What goes round the sheet at any size: a square picture with the sheet's corners, its sides
/// drawn out from `grid` pixels in.
pub(crate) struct Edge {
    pub side: u32,
    /// How far in the picture the sheet begins.
    pub pad: f32,
    pub grid: f32,
    /// The shadow, with the shape itself over it: its corners are Mako's, a little fuller than
    /// the arcs the compositor cuts.
    pub shadow: Vec<u32>,
    /// The line of light round it, over what it shows.
    pub rim: Option<Vec<u32>>,
}

/// How the sheet looks at a moment of its way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    rect: RectF,
    radius: f32,
    body: f32,
    shadow: f32,
    contents: f32,
    blur: f32,
    shade: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// Out of a popover, and back into its button.
    Turn,
    Return,
    /// Where it stays.
    Appear,
    Vanish,
}

/// When things happen on a way, in seconds.
struct Times {
    long: f32,
    /// The time the spring takes to answer, when it is let go, and how much later the width
    /// follows the height.
    spring: f32,
    wait: f32,
    lag: f32,
    body: (f32, f32),
    shadow: (f32, f32),
    contents: (f32, f32),
    blur: (f32, f32),
    shade: (f32, f32),
}

impl Way {
    const fn times(self) -> Times {
        match self {
            Self::Turn => Times {
                long: 0.60,
                spring: 0.42,
                // The popover turns the sheet's colour before it moves off.
                wait: 0.03,
                lag: 0.015,
                body: (0.0, 0.045),
                shadow: (0.0, 0.07),
                contents: (0.04, 0.21),
                blur: (0.05, 0.36),
                shade: (0.0, 0.34),
            },
            Self::Return => Times {
                long: 0.38,
                spring: 0.38,
                wait: 0.0,
                lag: 0.0,
                // It is gone before it is small: never an empty shape on its way.
                body: (0.07, 0.21),
                shadow: (0.0, 0.12),
                contents: (0.05, 0.20),
                blur: (0.0, 0.20),
                shade: (0.0, 0.26),
            },
            Self::Appear => Times {
                long: 0.44,
                spring: 0.34,
                wait: 0.0,
                lag: 0.0,
                body: (0.0, 0.14),
                shadow: (0.0, 0.18),
                contents: (0.0, 0.16),
                blur: (0.0, 0.24),
                shade: (0.0, 0.28),
            },
            Self::Vanish => Times {
                long: 0.24,
                spring: 0.30,
                wait: 0.0,
                lag: 0.0,
                body: (0.02, 0.18),
                shadow: (0.0, 0.14),
                contents: (0.0, 0.16),
                blur: (0.0, 0.18),
                shade: (0.0, 0.20),
            },
        }
    }
}

/// How far out of focus the contents start and end, in DIPs.
const BLUR: f32 = 11.0;
/// How large it is where it comes in and goes out without a popover.
const NEAR: f32 = 0.93;
const FAR: f32 = 0.96;

/// Where a spring let go at 0 is after `t` seconds on its way to 1: heavy, so it goes no more
/// than a pixel or two past a window's width. At `long` it is there.
fn spring(t: f32, answer: f32, long: f32) -> f32 {
    const DAMP: f32 = 0.88;
    if t <= 0.0 {
        return 0.0;
    }
    if t >= long {
        return 1.0;
    }
    let fast = std::f32::consts::TAU / answer;
    let wave = fast * (1.0 - DAMP * DAMP).sqrt();
    let at = 1.0 - (-DAMP * fast * t).exp() * ((wave * t).cos() + DAMP * fast / wave * (wave * t).sin());
    at + (1.0 - at) * (t / long).powi(8)
}

/// From 0 before `span` to 1 after it, slow at both ends.
fn over(t: f32, span: (f32, f32)) -> f32 {
    let at = ((t - span.0) / (span.1 - span.0)).clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

/// Whether what goes round a sheet has room round `rect`, from 0 (its corners would meet) to 1.
fn room(rect: &RectF, pad: f32, grid: f32) -> f32 {
    let spare = rect.width.min(rect.height) + (pad - grid) * 2.0;
    (spare / (grid - pad).max(1.0) * 4.0).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
struct Motion {
    way: Way,
    from: Pose,
    to: Pose,
}

impl Motion {
    fn at(&self, t: f32) -> Pose {
        let times = self.way.times();
        let mix = |a: f32, b: f32, at: f32| a + (b - a) * at;
        let after = |late: f32| spring(t - late, times.spring, times.long - late);
        let (tall, wide) = (after(times.wait), after(times.wait + times.lag));
        let (a, b) = (&self.from, &self.to);
        let width = mix(a.rect.width, b.rect.width, wide).max(1.0);
        let height = mix(a.rect.height, b.rect.height, tall).max(1.0);
        let middle = mix(a.rect.center_x(), b.rect.center_x(), wide);
        Pose {
            rect: RectF::new(middle - width * 0.5, mix(a.rect.y, b.rect.y, tall), width, height),
            radius: mix(a.radius, b.radius, tall).min(width.min(height) * 0.5),
            body: mix(a.body, b.body, over(t, times.body)),
            shadow: mix(a.shadow, b.shadow, over(t, times.shadow)),
            contents: mix(a.contents, b.contents, over(t, times.contents)),
            blur: mix(a.blur, b.blur, over(t, times.blur)),
            shade: mix(a.shade, b.shade, over(t, times.shade)),
        }
    }
}

impl Sheet {
    fn rest(&self) -> Pose {
        Pose { rect: self.rect, radius: self.radius, body: 1.0, shadow: 1.0, contents: 1.0, blur: 0.0, shade: self.shade }
    }

    /// Nothing seen, in `rect`.
    fn gone(&self, rect: RectF) -> Pose {
        Pose {
            rect,
            radius: self.radius.min(rect.width.min(rect.height) * 0.5),
            body: 0.0,
            shadow: 0.0,
            contents: 0.0,
            blur: BLUR * self.scale,
            shade: 0.0,
        }
    }

    fn sized(&self, by: f32) -> RectF {
        let (w, h) = (self.rect.width * by, self.rect.height * by);
        RectF::new(self.rect.center_x() - w * 0.5, self.rect.center_y() - h * 0.5, w, h)
    }

    fn coming(&self) -> Motion {
        let (way, start) = self.from.map_or_else(|| (Way::Appear, self.sized(NEAR)), |popover| (Way::Turn, popover));
        Motion { way, from: self.gone(start), to: self.rest() }
    }

    fn going(&self, now: Pose) -> Motion {
        let home = self.home.filter(|_| self.from.is_some());
        let (way, end) = home.map_or_else(|| (Way::Vanish, self.sized(FAR)), |button| (Way::Return, button));
        Motion { way, from: now, to: self.gone(end) }
    }
}

/// The layer a sheet shows in, above everything else in its window.
pub(crate) struct SheetLayer {
    compositor: Compositor,
    graphics: CompositionGraphicsDevice,
    stage: ContainerVisual,
    shade: SpriteVisual,
    shadow: SpriteVisual,
    /// The shape: what clips the fill and the contents.
    shape: CompositionRoundedRectangleGeometry,
    fill: SpriteVisual,
    paint: CompositionColorBrush,
    contents: SpriteVisual,
    focus: CompositionEffectBrush,
    rim: SpriteVisual,
    picture: Option<(SizeInt32, DrawingSurface)>,
    pad: f32,
    grid: f32,
    sheet: Option<Sheet>,
    motion: Option<(Instant, Motion)>,
    animated: bool,
    /// Its edges are to be drawn again (`lose_pictures`).
    bare: bool,
}

const FOCUS: &str = "Focus.BlurAmount";

impl HostBackdrop {
    /// A layer for a sheet, above everything the window shows now.
    pub(crate) fn add_sheet_layer(&self) -> Result<SheetLayer> {
        let compositor = self.compositor.clone();
        let stage = compositor.CreateContainerVisual()?;
        stage.SetIsVisible(false)?;
        let sprite = || compositor.CreateSpriteVisual();
        let (shade, shadow, fill, contents, rim) = (sprite()?, sprite()?, sprite()?, sprite()?, sprite()?);
        shade.SetBrush(&compositor.CreateColorBrushWithColor(Color { A: 255, R: 0, G: 0, B: 0 })?)?;
        let paint = compositor.CreateColorBrush()?;
        fill.SetBrush(&paint)?;
        let shape = compositor.CreateRoundedRectangleGeometry()?;
        let body = compositor.CreateContainerVisual()?;
        body.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
        body.Children()?.InsertAtTop(&fill)?;
        body.Children()?.InsertAtTop(&contents)?;

        let source = HSTRING::from("Picture");
        let picture = CompositionEffectSourceParameter::Create(&source)?;
        let blur = effect(
            CLSID_D2D1GaussianBlur,
            vec![
                EffectProperty::Float(0.0),
                EffectProperty::UInt(D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32),
                EffectProperty::UInt(D2D1_BORDER_MODE_HARD.0 as u32),
            ],
            vec![EffectSource::Backdrop(picture)],
        )
        .into_interface::<IGraphicsEffect>();
        blur.SetName(&HSTRING::from("Focus"))?;
        let moves: windows::Foundation::Collections::IIterable<HSTRING> = vec![HSTRING::from(FOCUS)].into();
        let focus = compositor.CreateEffectFactoryWithProperties(&blur, &moves)?.CreateBrush()?;
        contents.SetBrush(&focus)?;

        for visual in [shade.cast::<windows::UI::Composition::Visual>()?, shadow.cast()?, body.cast()?, rim.cast()?] {
            stage.Children()?.InsertAtTop(&visual)?;
        }
        self.root.Children()?.InsertAtTop(&stage)?;
        Ok(SheetLayer {
            compositor,
            graphics: self.graphics.clone(),
            stage,
            shade,
            shadow,
            shape,
            fill,
            paint,
            contents,
            focus,
            rim,
            picture: None,
            pad: 0.0,
            grid: 0.0,
            sheet: None,
            motion: None,
            animated: true,
            bare: false,
        })
    }
}

impl SheetLayer {
    /// Off, sheets are there and gone at once.
    pub(crate) fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }

    /// The device its pictures were made with is gone ([`HostBackdrop::renew`]): the next
    /// [`show`](Self::show) draws all of them.
    pub(crate) fn lose_pictures(&mut self) {
        self.bare = true;
    }

    /// Shows `sheet` with `pixels` on it, which cover it whole; the first time it comes in.
    /// `edge` draws what goes round it.
    pub(crate) fn show(&mut self, sheet: Sheet, pixels: &[u32], edge: impl FnOnce() -> Edge) -> Result<()> {
        let size = SizeInt32 { Width: sheet.rect.width as i32, Height: sheet.rect.height as i32 };
        self.upload(size, pixels)?;
        let before = self.sheet.replace(sheet);
        let bare = std::mem::take(&mut self.bare);
        if bare || before.is_none_or(|b| (b.fill, b.scale) != (sheet.fill, sheet.scale)) {
            self.dress(&sheet, &edge())?;
        }
        if before.is_none_or(|b| b.window != sheet.window) {
            let whole = Vector2::new(sheet.window.0, sheet.window.1);
            self.shade.SetSize(whole)?;
            self.fill.SetSize(whole)?;
        }
        match before {
            None => {
                let _ = self.stage.StopAnimation(&HSTRING::from("IsVisible"));
                self.stage.SetIsVisible(true)?;
                if self.animated {
                    return self.go(sheet.coming());
                }
                self.place(&sheet.rest())
            }
            // The window changed size under it: it is in its new place at once.
            Some(b) if b.rect != sheet.rect || b.window != sheet.window || b.shade != sheet.shade => self.place(&sheet.rest()),
            Some(_) => Ok(()),
        }
    }

    /// Takes the sheet away, from wherever it is on its way.
    pub(crate) fn hide(&mut self) {
        let Some(sheet) = self.sheet.take() else {
            return;
        };
        let now = self.motion.as_ref().map_or_else(|| sheet.rest(), |(began, motion)| motion.at(began.elapsed().as_secs_f32()));
        let gone = self.animated.then(|| self.go(sheet.going(now)).and_then(|()| self.leave()));
        if !matches!(gone, Some(Ok(()))) {
            let _ = self.stage.SetIsVisible(false);
        }
    }

    fn upload(&mut self, size: SizeInt32, pixels: &[u32]) -> Result<()> {
        if self.picture.as_ref().is_none_or(|(now, _)| *now != size) {
            let surface = DrawingSurface::new(&self.graphics, size)?;
            self.focus.SetSourceParameter(&HSTRING::from("Picture"), &surface.brush(&self.compositor)?)?;
            self.contents.SetSize(Vector2::new(size.Width as f32, size.Height as f32))?;
            self.picture = Some((size, surface));
        }
        self.picture.as_ref().map_or(Ok(()), |(_, surface)| surface.upload(size, pixels))
    }

    /// The colour and the edges of `sheet`.
    fn dress(&mut self, sheet: &Sheet, edge: &Edge) -> Result<()> {
        let part = |shift: u32| (sheet.fill >> shift) as u8;
        self.paint.SetColor(Color { A: part(24), R: part(16), G: part(8), B: part(0) })?;
        (self.pad, self.grid) = (edge.pad, edge.grid);
        let side = SizeInt32 { Width: edge.side as i32, Height: edge.side as i32 };
        for (visual, pixels) in [(&self.shadow, Some(&edge.shadow)), (&self.rim, edge.rim.as_ref())] {
            visual.SetIsVisible(pixels.is_some())?;
            let Some(pixels) = pixels else {
                continue;
            };
            let surface = DrawingSurface::new(&self.graphics, side)?;
            surface.upload(side, pixels)?;
            let picture = self.compositor.CreateSurfaceBrushWithSurface(&surface.surface)?;
            picture.SetStretch(CompositionStretch::Fill)?;
            let grid = self.compositor.CreateNineGridBrush()?;
            grid.SetSource(&picture)?;
            grid.SetInsets(edge.grid)?;
            grid.SetIsCenterHollow(true)?;
            visual.SetBrush(&grid)?;
        }
        Ok(())
    }

    /// Where the shadow and the light round `rect` go, and how large they are.
    fn round(&self, rect: &RectF) -> (Vector3, Vector2) {
        let pad = self.pad;
        (Vector3::new(rect.x - pad, rect.y - pad, 0.0), Vector2::new(rect.width + pad * 2.0, rect.height + pad * 2.0))
    }

    /// How much of the shadow shows: none while the shape is smaller than its corners.
    fn shadowed(&self, pose: &Pose) -> f32 {
        pose.shadow * room(&pose.rect, self.pad, self.grid)
    }

    /// How large the contents are in `rect`: as wide as it, in their own proportions.
    fn fitted(&self, rect: &RectF) -> Vector3 {
        let width = self.picture.as_ref().map_or(1.0, |(size, _)| size.Width as f32);
        let by = rect.width / width.max(1.0);
        Vector3::new(by, by, 1.0)
    }

    /// Everything as `pose` has it, still.
    fn place(&mut self, pose: &Pose) -> Result<()> {
        self.motion = None;
        let stop = |object: &CompositionObject, names: &[&str]| {
            for name in names {
                let _ = object.StopAnimation(&HSTRING::from(*name));
            }
        };
        let (at, size) = self.round(&pose.rect);
        let opacity = self.shadowed(pose);
        for visual in [&self.shadow, &self.rim] {
            stop(&visual.cast()?, &["Offset", "Size", "Opacity"]);
            visual.SetOffset(at)?;
            visual.SetSize(size)?;
            visual.SetOpacity(opacity)?;
        }
        stop(&self.shape.cast()?, &["Offset", "Size", "CornerRadius"]);
        self.shape.SetOffset(Vector2::new(pose.rect.x, pose.rect.y))?;
        self.shape.SetSize(Vector2::new(pose.rect.width, pose.rect.height))?;
        self.shape.SetCornerRadius(Vector2::new(pose.radius, pose.radius))?;
        stop(&self.contents.cast()?, &["Offset", "Scale", "Opacity"]);
        self.contents.SetOffset(Vector3::new(pose.rect.x, pose.rect.y, 0.0))?;
        self.contents.SetScale(self.fitted(&pose.rect))?;
        self.contents.SetOpacity(pose.contents)?;
        stop(&self.fill.cast()?, &["Opacity"]);
        self.fill.SetOpacity(pose.body)?;
        stop(&self.shade.cast()?, &["Opacity"]);
        self.shade.SetOpacity(pose.shade)?;
        let focus = self.focus.Properties()?;
        stop(&focus.cast()?, &[FOCUS]);
        focus.InsertScalar(&HSTRING::from(FOCUS), pose.blur)
    }

    /// Hands the compositor the whole way at once.
    fn go(&mut self, motion: Motion) -> Result<()> {
        let long = motion.way.times().long;
        // As many poses as a fast monitor shows frames; between them it goes straight.
        let steps = (long * 144.0).ceil() as usize;
        let way = Reel {
            straight: self.compositor.CreateLinearEasingFunction()?,
            compositor: &self.compositor,
            long,
            poses: (0..=steps).map(|n| motion.at(long * n as f32 / steps as f32)).collect(),
        };
        for visual in [&self.shadow, &self.rim] {
            let visual = visual.cast()?;
            way.point(&visual, "Offset", |p| self.round(&p.rect).0)?;
            way.pair(&visual, "Size", |p| self.round(&p.rect).1)?;
            way.number(&visual, "Opacity", |p| self.shadowed(p))?;
        }
        let shape = self.shape.cast()?;
        way.pair(&shape, "Offset", |p| Vector2::new(p.rect.x, p.rect.y))?;
        way.pair(&shape, "Size", |p| Vector2::new(p.rect.width, p.rect.height))?;
        way.pair(&shape, "CornerRadius", |p| Vector2::new(p.radius, p.radius))?;
        let contents = self.contents.cast()?;
        way.point(&contents, "Offset", |p| Vector3::new(p.rect.x, p.rect.y, 0.0))?;
        way.point(&contents, "Scale", |p| self.fitted(&p.rect))?;
        way.number(&contents, "Opacity", |p| p.contents)?;
        way.number(&self.fill.cast()?, "Opacity", |p| p.body)?;
        way.number(&self.shade.cast()?, "Opacity", |p| p.shade)?;
        way.number(&self.focus.Properties()?.cast()?, FOCUS, |p| p.blur)?;
        self.motion = Some((Instant::now(), motion));
        Ok(())
    }

    /// Has the compositor stop looking at the layer once the sheet is gone.
    fn leave(&self) -> Result<()> {
        let Some((_, motion)) = &self.motion else {
            return Ok(());
        };
        let end = self.compositor.CreateBooleanKeyFrameAnimation()?;
        end.InsertKeyFrame(0.0, true)?;
        end.InsertKeyFrame(1.0, false)?;
        end.SetDuration(span(motion.way.times().long))?;
        // Not every Windows lets this one move: then it stays, with nothing on it to see.
        let _ = self.stage.StartAnimation(&HSTRING::from("IsVisible"), &end);
        Ok(())
    }
}

fn span(seconds: f32) -> TimeSpan {
    TimeSpan { duration: (f64::from(seconds) * 1e7) as i64 }
}

/// A way as the compositor takes it: every pose, for each thing that moves.
struct Reel<'a> {
    compositor: &'a Compositor,
    straight: LinearEasingFunction,
    long: f32,
    poses: Vec<Pose>,
}

impl Reel<'_> {
    fn keys(&self) -> impl Iterator<Item = (f32, &Pose)> {
        let last = (self.poses.len() - 1).max(1) as f32;
        self.poses.iter().enumerate().map(move |(n, pose)| (n as f32 / last, pose))
    }

    fn number(&self, object: &CompositionObject, name: &str, of: impl Fn(&Pose) -> f32) -> Result<()> {
        let keys = self.compositor.CreateScalarKeyFrameAnimation()?;
        for (at, pose) in self.keys() {
            keys.InsertKeyFrameWithEasingFunction(at, of(pose), &self.straight)?;
        }
        keys.SetDuration(span(self.long))?;
        object.StartAnimation(&HSTRING::from(name), &keys)
    }

    fn pair(&self, object: &CompositionObject, name: &str, of: impl Fn(&Pose) -> Vector2) -> Result<()> {
        let keys = self.compositor.CreateVector2KeyFrameAnimation()?;
        for (at, pose) in self.keys() {
            keys.InsertKeyFrameWithEasingFunction(at, of(pose), &self.straight)?;
        }
        keys.SetDuration(span(self.long))?;
        object.StartAnimation(&HSTRING::from(name), &keys)
    }

    fn point(&self, object: &CompositionObject, name: &str, of: impl Fn(&Pose) -> Vector3) -> Result<()> {
        let keys = self.compositor.CreateVector3KeyFrameAnimation()?;
        for (at, pose) in self.keys() {
            keys.InsertKeyFrameWithEasingFunction(at, of(pose), &self.straight)?;
        }
        keys.SetDuration(span(self.long))?;
        object.StartAnimation(&HSTRING::from(name), &keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(from: Option<RectF>) -> Sheet {
        Sheet {
            rect: RectF::new(262.0, 48.0, 766.0, 605.0),
            radius: 28.0,
            from,
            home: Some(RectF::new(281.0, 9.0, 34.0, 34.0)),
            window: (1290.0, 700.0),
            shade: 0.22,
            fill: 0xFF_F2F3F7,
            scale: 1.0,
        }
    }

    fn frames(motion: &Motion) -> Vec<Pose> {
        (0..=60).map(|n| motion.at(motion.way.times().long * n as f32 / 60.0)).collect()
    }

    #[test]
    fn it_turns_from_the_popover_into_the_sheet_and_rests_there() {
        let popover = RectF::new(138.0, 58.0, 320.0, 295.0);
        let sheet = sheet(Some(popover));
        let way = frames(&sheet.coming());
        assert_eq!(way[0].rect, popover);
        assert_eq!(*way.last().unwrap(), sheet.rest());
        // Heavy: it grows all the way and goes no more than a hair past.
        for pair in way.windows(2) {
            assert!(pair[1].rect.width > pair[0].rect.width - 0.5 && pair[1].rect.height > pair[0].rect.height - 0.5);
        }
        assert!(way.iter().all(|p| p.rect.width < sheet.rect.width + 3.0 && p.radius == 28.0));
        // The shape is there before what is on it, and that is out of focus until it is large.
        let first = way.iter().find(|p| p.contents > 0.1).unwrap();
        assert!(first.body > 0.99 && first.blur > 8.0);
    }

    #[test]
    fn it_goes_back_into_the_button_from_wherever_it_is() {
        let sheet = sheet(Some(RectF::new(138.0, 58.0, 320.0, 295.0)));
        for now in [sheet.rest(), sheet.coming().at(0.12)] {
            let way = frames(&sheet.going(now));
            assert_eq!(way[0], now, "nothing jumps");
            let end = way.last().unwrap();
            assert_eq!((end.rect, end.radius), (sheet.home.unwrap(), 17.0), "as round as the button");
            assert_eq!((end.body, end.shadow, end.contents, end.shade), (0.0, 0.0, 0.0, 0.0));
        }
    }

    #[test]
    fn its_shadow_waits_for_the_shape_to_hold_it() {
        let of = |w: f32, h: f32| room(&RectF::new(0.0, 0.0, w, h), 44.0, 118.0);
        assert_eq!((of(320.0, 80.0), of(320.0, 148.0)), (0.0, 0.0), "a low popover's corners would meet");
        assert_eq!((of(320.0, 295.0), of(766.0, 605.0)), (1.0, 1.0));
    }

    #[test]
    fn without_a_popover_it_comes_and_goes_in_its_place() {
        let sheet = sheet(None);
        for way in [frames(&sheet.coming()), frames(&sheet.going(sheet.rest()))] {
            for pose in way {
                assert!((pose.rect.center_x() - sheet.rect.center_x()).abs() < 0.1);
                assert!((pose.rect.width / pose.rect.height - 766.0 / 605.0).abs() < 0.01, "never stretched");
            }
        }
    }
}
