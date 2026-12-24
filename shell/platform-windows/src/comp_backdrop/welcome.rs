//! A panel of glass over a window whose pages slide into one another: Sonari's welcome screen.
//! The shade, the glass, the panel's body, its two pages and its foot are visuals of their own, so
//! the compositor moves a page while the foot stays. Nothing is drawn for a step but the new page.

use super::*;
use windows::Foundation::TimeSpan;
use windows::UI::Composition::{CompositionObject, Visual};
use windows_numerics::Vector3;

use mako_ui::geom::RectF;

/// The panel, in the window's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WelcomePanel {
    pub rect: RectF,
    pub radius: f32,
    /// How far past the panel its body's picture goes, for the shadow.
    pub pad: f32,
    pub window: (f32, f32),
    /// How much black goes over the window behind it (0..1).
    pub shade: f32,
    pub scale: f32,
}

/// Which way a page comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slide {
    /// It is there already, or takes the place of the last at once.
    Stay,
    Forward,
    Back,
}

/// How much the panel blurs what is behind it, in DIPs.
const BLUR: f32 = 20.0;
/// How large it is as it comes in and goes out.
const NEAR: f32 = 0.95;
/// How far a page goes as it fades, of the panel's width.
const REACH: f32 = 0.30;
const COMING: i64 = 3_400_000;
const GOING: i64 = 2_000_000;
const SLIDING: i64 = 4_200_000;

struct Page {
    visual: SpriteVisual,
    picture: Option<(SizeInt32, DrawingSurface)>,
}

impl Page {
    fn new(compositor: &Compositor) -> Result<Self> {
        Ok(Self { visual: compositor.CreateSpriteVisual()?, picture: None })
    }

    /// Puts `pixels`, `width` by `height`, on it.
    fn paint(&mut self, compositor: &Compositor, graphics: &CompositionGraphicsDevice, (width, height): (usize, usize), pixels: &[u32]) -> Result<()> {
        if width == 0 || height == 0 || pixels.len() < width * height {
            return Err(E_INVALIDARG.into());
        }
        let size = SizeInt32 { Width: width as i32, Height: height as i32 };
        if self.picture.as_ref().is_none_or(|(now, _)| *now != size) {
            let surface = DrawingSurface::new(graphics, size)?;
            self.visual.SetBrush(&surface.brush(compositor)?)?;
            self.visual.SetSize(Vector2::new(width as f32, height as f32))?;
            self.picture = Some((size, surface));
        }
        self.picture.as_ref().map_or(Ok(()), |(_, surface)| surface.upload(size, pixels))
    }
}

pub(crate) struct WelcomeLayer {
    compositor: Compositor,
    graphics: CompositionGraphicsDevice,
    stage: ContainerVisual,
    shade: SpriteVisual,
    glass: SpriteVisual,
    blur: CompositionEffectBrush,
    body: Page,
    /// What clips the pages to the panel.
    frame: ContainerVisual,
    pages: [Page; 2],
    front: usize,
    foot: Page,
    panel: Option<WelcomePanel>,
    animated: bool,
}

const BLUR_NAME: &str = "Behind";
const BLUR_AMOUNT: &str = "Behind.BlurAmount";

impl HostBackdrop {
    /// A layer for the welcome screen: above everything the window shows, but under `over`, so a
    /// question asked meanwhile is seen.
    pub(crate) fn add_welcome_layer(&self, over: Option<&TopLayer>) -> Result<WelcomeLayer> {
        let compositor = self.compositor.clone();
        let stage = compositor.CreateContainerVisual()?;
        stage.SetIsVisible(false)?;
        let shade = compositor.CreateSpriteVisual()?;
        shade.SetBrush(&compositor.CreateColorBrushWithColor(Color { A: 255, R: 0, G: 0, B: 0 })?)?;

        let source = HSTRING::from("Window");
        let behind = effect(
            CLSID_D2D1GaussianBlur,
            vec![
                EffectProperty::Float(BLUR),
                EffectProperty::UInt(D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32),
                EffectProperty::UInt(D2D1_BORDER_MODE_HARD.0 as u32),
            ],
            vec![EffectSource::Backdrop(CompositionEffectSourceParameter::Create(&source)?)],
        );
        *behind.name.lock().unwrap_or_else(|e| e.into_inner()) = HSTRING::from(BLUR_NAME);
        let rich = effect(CLSID_D2D1Saturation, vec![EffectProperty::Float(1.5)], vec![EffectSource::Effect(behind)]).into_interface::<IGraphicsEffect>();
        let moves: windows::Foundation::Collections::IIterable<HSTRING> = vec![HSTRING::from(BLUR_AMOUNT)].into();
        let blur = compositor.CreateEffectFactoryWithProperties(&rich, &moves)?.CreateBrush()?;
        blur.SetSourceParameter(&source, &compositor.CreateBackdropBrush()?)?;
        let glass = compositor.CreateSpriteVisual()?;
        glass.SetBrush(&blur)?;

        let frame = compositor.CreateContainerVisual()?;
        let pages = [Page::new(&compositor)?, Page::new(&compositor)?];
        for page in &pages {
            frame.Children()?.InsertAtTop(&page.visual)?;
        }
        let (body, foot) = (Page::new(&compositor)?, Page::new(&compositor)?);
        for visual in [shade.cast::<Visual>()?, glass.cast()?, body.visual.cast()?, frame.cast()?, foot.visual.cast()?] {
            stage.Children()?.InsertAtTop(&visual)?;
        }
        let children = self.root.Children()?;
        match over {
            Some(layer) => children.InsertBelow(&stage, layer.glass.as_ref().unwrap_or(&layer.visual))?,
            None => children.InsertAtTop(&stage)?,
        }
        Ok(WelcomeLayer {
            compositor,
            graphics: self.graphics.clone(),
            stage,
            shade,
            glass,
            blur,
            body,
            frame,
            pages,
            front: 0,
            foot,
            panel: None,
            animated: true,
        })
    }
}

impl WelcomeLayer {
    /// Off, the panel and its pages are there and gone at once.
    pub(crate) fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }

    /// Shows the panel with `body` for its shadow, fill and rim; the first time it comes in.
    pub(crate) fn show(&mut self, panel: WelcomePanel, size: (usize, usize), body: &[u32]) -> Result<()> {
        self.body.paint(&self.compositor, &self.graphics, size, body)?;
        let coming = self.panel.replace(panel).is_none();
        let r = panel.rect;
        self.shade.SetSize(Vector2::new(panel.window.0, panel.window.1))?;
        self.glass.SetOffset(Vector3::new(r.x, r.y, 0.0))?;
        self.glass.SetSize(Vector2::new(r.width, r.height))?;
        self.frame.SetOffset(Vector3::new(r.x, r.y, 0.0))?;
        self.frame.SetSize(Vector2::new(r.width, r.height))?;
        for visual in [self.glass.cast::<Visual>()?, self.frame.cast()?] {
            let shape = self.compositor.CreateRoundedRectangleGeometry()?;
            shape.SetSize(Vector2::new(r.width, r.height))?;
            shape.SetCornerRadius(Vector2::new(panel.radius, panel.radius))?;
            visual.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&shape)?)?;
        }
        self.body.visual.SetOffset(Vector3::new(r.x - panel.pad, r.y - panel.pad, 0.0))?;
        self.blur.Properties()?.InsertScalar(&HSTRING::from(BLUR_AMOUNT), BLUR * panel.scale)?;
        // Each grows from the panel's middle, wherever it is itself.
        let middle = |x: f32, y: f32| Vector3::new(r.center_x() - x, r.center_y() - y, 0.0);
        self.glass.SetCenterPoint(middle(r.x, r.y))?;
        self.frame.SetCenterPoint(middle(r.x, r.y))?;
        self.body.visual.SetCenterPoint(middle(r.x - panel.pad, r.y - panel.pad))?;
        if coming {
            stop(&self.stage.cast()?, "IsVisible");
            self.stage.SetIsVisible(true)?;
            self.come(panel.shade)?;
        } else {
            stop(&self.shade.cast()?, "Opacity");
            self.shade.SetOpacity(panel.shade)?;
        }
        Ok(())
    }

    /// Puts `pixels` on the page in front or, with a way to slide, on the other, which takes its
    /// place.
    pub(crate) fn page(&mut self, size: (usize, usize), pixels: &[u32], slide: Slide) -> Result<()> {
        if slide == Slide::Stay {
            return self.pages[self.front].paint(&self.compositor, &self.graphics, size, pixels);
        }
        let old = self.front;
        self.front = 1 - old;
        self.pages[self.front].paint(&self.compositor, &self.graphics, size, pixels)?;
        let (new, old) = (self.pages[self.front].visual.cast::<Visual>()?, self.pages[old].visual.cast::<Visual>()?);
        let still = Vector3::new(0.0, 0.0, 0.0);
        if !self.animated {
            for (visual, seen) in [(&new, 1.0), (&old, 0.0)] {
                stop(&visual.cast()?, "Offset");
                stop(&visual.cast()?, "Opacity");
                visual.SetOffset(still)?;
                visual.SetOpacity(seen)?;
            }
            return Ok(());
        }
        let reach = size.0 as f32 * if slide == Slide::Forward { REACH } else { -REACH };
        self.slide(&new, Some(Vector3::new(reach, 0.0, 0.0)), still)?;
        self.fade(&new, Some(0.0), 1.0, SLIDING)?;
        self.slide(&old, None, Vector3::new(-reach, 0.0, 0.0))?;
        self.fade(&old, None, 0.0, SLIDING / 2)
    }

    /// Puts `pixels` on the foot, at `(x, y)` of the panel.
    pub(crate) fn foot(&mut self, (x, y): (f32, f32), size: (usize, usize), pixels: &[u32]) -> Result<()> {
        self.foot.paint(&self.compositor, &self.graphics, size, pixels)?;
        let Some(r) = self.panel.map(|p| p.rect) else {
            return Ok(());
        };
        let visual = &self.foot.visual;
        visual.SetOffset(Vector3::new(r.x + x, r.y + y, 0.0))?;
        visual.SetCenterPoint(Vector3::new(r.width * 0.5 - x, r.height * 0.5 - y, 0.0))
    }

    /// Takes the panel away.
    pub(crate) fn hide(&mut self) {
        if self.panel.take().is_none() {
            return;
        }
        if !self.animated || self.go().is_err() {
            let _ = self.stage.SetIsVisible(false);
        }
    }

    /// What grows and fades with the panel.
    fn parts(&self) -> Result<[Visual; 4]> {
        Ok([self.glass.cast()?, self.body.visual.cast()?, self.frame.cast()?, self.foot.visual.cast()?])
    }

    fn come(&self, shade: f32) -> Result<()> {
        let dark = self.shade.cast::<Visual>()?;
        let one = Vector3::new(1.0, 1.0, 1.0);
        if !self.animated {
            for visual in self.parts()? {
                stop(&visual.cast()?, "Opacity");
                stop(&visual.cast()?, "Scale");
                visual.SetOpacity(1.0)?;
                visual.SetScale(one)?;
            }
            stop(&dark.cast()?, "Opacity");
            return dark.SetOpacity(shade);
        }
        self.fade(&dark, Some(0.0), shade, COMING)?;
        for visual in self.parts()? {
            self.fade(&visual, Some(0.0), 1.0, COMING / 2)?;
            self.vector(&visual, "Scale", Some(Vector3::new(NEAR, NEAR, 1.0)), one, COMING)?;
        }
        Ok(())
    }

    fn go(&self) -> Result<()> {
        self.fade(&self.shade.cast()?, None, 0.0, GOING)?;
        for visual in self.parts()? {
            self.fade(&visual, None, 0.0, GOING)?;
            self.vector(&visual, "Scale", None, Vector3::new(NEAR, NEAR, 1.0), GOING)?;
        }
        // The compositor stops looking at it once it is gone. Not every Windows lets this one
        // move: then it stays, with nothing on it to see.
        let end = self.compositor.CreateBooleanKeyFrameAnimation()?;
        end.InsertKeyFrame(0.0, true)?;
        end.InsertKeyFrame(1.0, false)?;
        end.SetDuration(TimeSpan { duration: GOING })?;
        let _ = self.stage.StartAnimation(&HSTRING::from("IsVisible"), &end);
        Ok(())
    }

    fn slide(&self, visual: &Visual, from: Option<Vector3>, to: Vector3) -> Result<()> {
        self.vector(visual, "Offset", from, to, SLIDING)
    }

    fn vector(&self, visual: &Visual, name: &str, from: Option<Vector3>, to: Vector3, time: i64) -> Result<()> {
        let ease = self.compositor.CreateCubicBezierEasingFunction(Vector2::new(0.2, 0.85), Vector2::new(0.25, 1.0))?;
        let keys = self.compositor.CreateVector3KeyFrameAnimation()?;
        if let Some(from) = from {
            keys.InsertKeyFrame(0.0, from)?;
        }
        keys.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
        keys.SetDuration(TimeSpan { duration: time })?;
        visual.StartAnimation(&HSTRING::from(name), &keys)
    }

    fn fade(&self, visual: &Visual, from: Option<f32>, to: f32, time: i64) -> Result<()> {
        let keys = self.compositor.CreateScalarKeyFrameAnimation()?;
        if let Some(from) = from {
            keys.InsertKeyFrame(0.0, from)?;
        }
        keys.InsertKeyFrameWithEasingFunction(1.0, to, &self.compositor.CreateLinearEasingFunction()?)?;
        keys.SetDuration(TimeSpan { duration: time })?;
        visual.StartAnimation(&HSTRING::from("Opacity"), &keys)
    }
}

impl Drop for WelcomeLayer {
    fn drop(&mut self) {
        if let Ok(root) = self.stage.Parent()
            && let Ok(children) = root.Children()
        {
            let _ = children.Remove(&self.stage);
        }
    }
}

fn stop(object: &CompositionObject, name: &str) {
    let _ = object.StopAnimation(&HSTRING::from(name));
}
