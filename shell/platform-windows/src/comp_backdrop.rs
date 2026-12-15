use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use shell_core::{DockThemeMode, GlassProfile, ScreenRect};
use windows::Foundation::{IPropertyValue, PropertyValue, TypedEventHandler};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::Graphics::SizeInt32;
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBitmapInterpolationMode, CompositionDrawingSurface,
    CompositionEffectBrush, CompositionEffectSourceParameter, CompositionGraphicsDevice,
    CompositionMaskBrush, CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1Composite, CLSID_D2D1Flood, CLSID_D2D1GammaTransfer, CLSID_D2D1GaussianBlur,
    CLSID_D2D1Saturation, D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED,
};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface, IDXGISurface2};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, TranslateMessage, WM_QUIT,
    WM_SETTINGCHANGE,
};
use windows::core::{ComObject, Error, GUID, HSTRING, Interface, PCWSTR, Result, implement};
use windows_numerics::Vector2;

struct RoInitGuard(PhantomData<Rc<()>>);

impl RoInitGuard {
    fn new() -> Result<Self> {
        crate::probe_dwm_visual::pin_com_runtime();
        // SAFETY: The window message loop owns this STA. Each success is balanced in Drop.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }?;
        Ok(Self(PhantomData))
    }
}

impl Drop for RoInitGuard {
    fn drop(&mut self) {
        // SAFETY: The non-Send guard is dropped in the apartment it initialized.
        unsafe { RoUninitialize() };
    }
}

struct DispatcherGuard(Option<DispatcherQueueController>);

impl DispatcherGuard {
    fn new() -> Result<Self> {
        if DispatcherQueue::GetForCurrentThread().is_ok() {
            return Ok(Self(None));
        }
        let options = DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        // SAFETY: The current STA owns and pumps this queue.
        Ok(Self(Some(unsafe {
            CreateDispatcherQueueController(options)
        }?)))
    }
}

impl Drop for DispatcherGuard {
    fn drop(&mut self) {
        let Some(queue) = self.0.as_ref() else {
            return;
        };
        let Ok(shutdown) = queue.ShutdownQueueAsync() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut msg = MSG::default();
        let mut quit = None;
        // WinRT's Started status is zero. Pump the owned queue while it shuts down.
        while shutdown.Status().is_ok_and(|status| status.0 == 0) && Instant::now() < deadline {
            // SAFETY: Standard message pump on the dispatcher queue's owner thread.
            unsafe {
                if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        quit = Some(msg.wParam.0 as i32);
                    } else {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                } else {
                    MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
        if let Some(code) = quit {
            unsafe { PostQuitMessage(code) };
        }
    }
}

struct TransparencySettings {
    settings: UISettings,
    cookie: Option<i64>,
}

impl TransparencySettings {
    fn new(hwnd: HWND) -> Result<Self> {
        let settings = UISettings::new()?;
        let hwnd_value = hwnd.0 as isize;
        let callback = TypedEventHandler::new(move |_, _| {
            // SAFETY: Posts a settings notification to the owning window's message loop.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd_value as _)),
                    WM_SETTINGCHANGE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            Ok(())
        });
        let cookie = settings.AdvancedEffectsEnabledChanged(&callback).ok();
        Ok(Self { settings, cookie })
    }

    fn enabled(&self) -> bool {
        self.settings.AdvancedEffectsEnabled().unwrap_or(true)
    }
}

impl Drop for TransparencySettings {
    fn drop(&mut self) {
        if let Some(cookie) = self.cookie {
            let _ = self.settings.RemoveAdvancedEffectsEnabledChanged(cookie);
        }
    }
}

pub struct HostBackdrop {
    // Drop the target and all brushes/surfaces before the Compositor, queue and apartment.
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    backdrop_visual: SpriteVisual,
    overlay_visual: SpriteVisual,
    mask_surface: DrawingSurface,
    /// The whole glass shows: its mask is one white pixel, stretched over it.
    solid: bool,
    /// Whether the mask of a solid glass was drawn: from the first frame on.
    mask_ready: bool,
    /// Whether all of the overlay was drawn in this size.
    overlay_ready: bool,
    /// How much of the window, from the left, has glass behind it; all of it when `None`.
    glass_width: Option<f32>,
    overlay_surface: DrawingSurface,
    mask_brush: CompositionMaskBrush,
    host_brush: CompositionBackdropBrush,
    settings: TransparencySettings,
    compositor: Compositor,
    _queue: DispatcherGuard,
    _apartment: RoInitGuard,
    size: SizeInt32,
    material: Material,
    /// Rounded clip on the root (backdrop and content together) for macOS-sized corners.
    corner: Option<(
        windows::UI::Composition::CompositionRoundedRectangleGeometry,
        f32,
    )>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BackdropToneCurve {
    pub amplitude: f32,
    pub exponent: f32,
    pub offset: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct Material {
    tint: [f32; 4],
    blur: f32,
    saturation: f32,
    mode: DockThemeMode,
    transparent: bool,
    tone_curve: Option<BackdropToneCurve>,
}

impl Material {
    fn apply(
        &self,
        compositor: &Compositor,
        target: &CompositionMaskBrush,
        host: &CompositionBackdropBrush,
    ) -> Result<()> {
        if self.transparent {
            target.SetSource(&create_glass_brush(
                compositor,
                host,
                self.tint,
                self.blur,
                self.saturation,
                self.tone_curve,
            )?)
        } else {
            let gray = match self.mode {
                DockThemeMode::Light | DockThemeMode::DynamicLight => 241,
                DockThemeMode::Dark | DockThemeMode::DynamicDark => 34,
            };
            target.SetSource(&compositor.CreateColorBrushWithColor(Color {
                A: 255,
                R: gray,
                G: gray,
                B: gray,
            })?)
        }
    }
}

impl HostBackdrop {
    fn finder_material(dark_mode: bool, transparent: bool, blur: f32) -> Material {
        if dark_mode {
            Material {
                tint: [0.10, 0.10, 0.13, 0.56],
                blur,
                saturation: 1.0,
                mode: DockThemeMode::Dark,
                transparent,
                tone_curve: Some(BackdropToneCurve {
                    amplitude: 0.72,
                    exponent: 1.05,
                    offset: 0.04,
                }),
            }
        } else {
            Material {
                tint: [0.95, 0.96, 0.98, 0.62],
                blur,
                saturation: 1.0,
                mode: DockThemeMode::Light,
                transparent,
                tone_curve: Some(BackdropToneCurve {
                    amplitude: 0.42,
                    exponent: 0.92,
                    offset: 0.48,
                }),
            }
        }
    }

    fn window_material(dark_mode: bool, transparent: bool, settings: bool, blur: f32) -> Material {
        let mut material = Self::finder_material(dark_mode, transparent, blur);
        if settings {
            // Vibrancy, like macOS: whatever is behind the sidebar lends it its colour (boosted
            // saturation) but not its brightness, which a tone curve squeezes into a narrow,
            // theme-safe band. All on the GPU, so it follows windows behind it too and costs
            // nothing at idle.
            material.tint[3] = if dark_mode { 0.12 } else { 0.24 };
            material.saturation = if dark_mode { 1.75 } else { 1.5 };
            material.tone_curve = Some(if dark_mode {
                BackdropToneCurve {
                    amplitude: 0.36,
                    exponent: 1.15,
                    offset: 0.05,
                }
            } else {
                BackdropToneCurve {
                    amplitude: 0.30,
                    exponent: 0.85,
                    offset: 0.64,
                }
            });
        }
        material
    }

    pub(crate) fn new_window(
        hwnd: HWND,
        rect: ScreenRect,
        dxgi: &IDXGIDevice,
        dark_mode: bool,
        settings: bool,
    ) -> Result<Self> {
        Self::create(hwnd, rect, dxgi, true, |transparent| {
            Self::window_material(dark_mode, transparent, settings, WINDOW_BLUR)
        })
    }

    pub(crate) fn set_window_theme(&mut self, dark_mode: bool, settings: bool) -> Result<()> {
        let transparent = self.settings.enabled();
        let blur = self.material.blur;
        self.update_material(Self::window_material(dark_mode, transparent, settings, blur))
    }

    /// Blurs what is behind a window as much as the Blur setting asks for.
    pub(crate) fn set_window_blur(&mut self, glass: GlassProfile, dark_mode: bool) -> Result<()> {
        let mode = if dark_mode { DockThemeMode::Dark } else { DockThemeMode::Light };
        // In whole pixels: every other blur is a brush of its own.
        let blur = glass.blurred(mode, WINDOW_BLUR).round();
        self.update_material(Material { blur, ..self.material })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_menu(
        hwnd: HWND,
        rect: ScreenRect,
        dxgi: &IDXGIDevice,
        mode: DockThemeMode,
        tint: [f32; 4],
        blur: f32,
        saturation: f32,
        tone_curve: BackdropToneCurve,
    ) -> Result<Self> {
        Self::create(hwnd, rect, dxgi, false, |transparent| Material {
            tint,
            blur,
            saturation,
            mode,
            transparent,
            tone_curve: Some(tone_curve),
        })
    }

    pub(crate) fn set_menu_theme(
        &mut self,
        mode: DockThemeMode,
        tint: [f32; 4],
        blur: f32,
        saturation: f32,
        tone_curve: BackdropToneCurve,
    ) -> Result<()> {
        self.update_material(Material {
            tint,
            blur,
            saturation,
            mode,
            transparent: self.settings.enabled(),
            tone_curve: Some(tone_curve),
        })
    }

    fn create(
        hwnd: HWND,
        rect: ScreenRect,
        dxgi: &IDXGIDevice,
        solid: bool,
        material: impl FnOnce(bool) -> Material,
    ) -> Result<Self> {
        let enabled = 1i32;
        // SAFETY: HWND belongs to this thread. The attribute is opt-in on supported Windows builds.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enabled).cast(),
                std::mem::size_of_val(&enabled) as u32,
            )
        }?;

        let apartment = RoInitGuard::new()?;
        let queue = DispatcherGuard::new()?;
        let compositor = Compositor::new()?;
        let settings = TransparencySettings::new(hwnd)?;
        let size = surface_size(rect);
        let interop = compositor.cast::<ICompositorInterop>()?;
        // SAFETY: Both rendering devices use the same BGRA-capable DXGI device.
        let graphics = unsafe { interop.CreateGraphicsDevice(dxgi) }?;

        // A menu's full canvas keeps the blur sampling region larger than the masked glass.
        let mask_size = if solid { ONE_PIXEL } else { size };
        let mask_surface = DrawingSurface::new(&graphics, mask_size)?;
        let overlay_surface = DrawingSurface::new(&graphics, size)?;
        let mask_brush = compositor.CreateMaskBrush()?;
        let mask = mask_surface.brush(&compositor)?;
        if solid {
            mask.SetStretch(CompositionStretch::Fill)?;
            mask.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::NearestNeighbor)?;
        }
        mask_brush.SetMask(&mask)?;
        let host_brush = compositor.CreateHostBackdropBrush()?;
        let material = material(settings.enabled());
        material.apply(&compositor, &mask_brush, &host_brush)?;

        let root = compositor.CreateContainerVisual()?;
        let backdrop_visual = compositor.CreateSpriteVisual()?;
        backdrop_visual.SetBrush(&mask_brush)?;
        let overlay_visual = compositor.CreateSpriteVisual()?;
        overlay_visual.SetBrush(&overlay_surface.brush(&compositor)?)?;
        root.Children()?.InsertAtTop(&backdrop_visual)?;
        root.Children()?.InsertAtTop(&overlay_visual)?;
        // SAFETY: This compositor attaches its root to the visual HWND on the owning STA.
        let target = unsafe {
            compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)
        }?;
        target.SetRoot(&root)?;

        let mut backdrop = Self {
            _target: target,
            root,
            backdrop_visual,
            overlay_visual,
            mask_surface,
            solid,
            mask_ready: false,
            overlay_ready: false,
            glass_width: None,
            overlay_surface,
            mask_brush,
            host_brush,
            settings,
            compositor,
            _queue: queue,
            _apartment: apartment,
            size,
            material,
            corner: None,
        };
        backdrop.set_visual_size(size)?;
        // Check the real upload path while the window is still hidden so an unsupported
        // graphics device can take the legacy path before the UI starts.
        let empty = vec![0; surface_pixels(size)?];
        if solid {
            backdrop.mask_surface.upload(ONE_PIXEL, &[0])?;
            backdrop.overlay_surface.upload(size, &empty)?;
        } else {
            backdrop.present(rect, &empty, &empty)?;
        }
        Ok(backdrop)
    }

    fn set_visual_size(&mut self, size: SizeInt32) -> Result<()> {
        let visual_size = Vector2::new(size.Width as f32, size.Height as f32);
        self.backdrop_visual.SetSize(self.glass_size(size))?;
        self.overlay_visual.SetSize(visual_size)?;
        if let Some((geometry, _)) = &self.corner {
            geometry.SetSize(visual_size)?;
        }
        Ok(())
    }

    fn glass_size(&self, size: SizeInt32) -> Vector2 {
        let width = size.Width as f32;
        Vector2::new(
            self.glass_width.map_or(width, |glass| glass.min(width)),
            size.Height as f32,
        )
    }

    /// Only the left `width` pixels of the window let what is behind it through: the rest of
    /// what it shows is opaque, and no glass is blurred under that.
    pub(crate) fn set_glass_width(&mut self, width: f32) -> Result<()> {
        // Its blurred edge stays out of sight, under what is opaque.
        let width = Some((width + GLASS_EDGE).ceil());
        if self.glass_width != width {
            self.glass_width = width;
            self.backdrop_visual.SetSize(self.glass_size(self.size))?;
        }
        Ok(())
    }

    /// Clips the whole window (backdrop and content) to a rounded rectangle of `radius`
    /// physical pixels, or removes the clip at 0. The compositor antialiases the edge.
    pub(crate) fn set_corner_radius(&mut self, radius: f32) -> Result<()> {
        let radius = radius.max(0.0);
        if self.corner.as_ref().map_or(0.0, |(_, r)| *r) == radius {
            return Ok(());
        }
        if radius == 0.0 {
            self.root.SetClip(None)?;
            self.corner = None;
            return Ok(());
        }
        let geometry = match self.corner.take() {
            Some((geometry, _)) => geometry,
            None => {
                let geometry = self.compositor.CreateRoundedRectangleGeometry()?;
                geometry.SetSize(Vector2::new(
                    self.size.Width as f32,
                    self.size.Height as f32,
                ))?;
                let clip = self.compositor.CreateGeometricClipWithGeometry(&geometry)?;
                self.root.SetClip(&clip)?;
                geometry
            }
        };
        geometry.SetCornerRadius(Vector2::new(radius, radius))?;
        self.corner = Some((geometry, radius));
        Ok(())
    }

    pub(crate) fn refresh_transparency(&mut self) -> Result<()> {
        self.update_material(Material {
            transparent: self.settings.enabled(),
            ..self.material
        })
    }

    fn update_material(&mut self, material: Material) -> Result<()> {
        if material != self.material {
            material.apply(&self.compositor, &self.mask_brush, &self.host_brush)?;
            self.material = material;
        }
        Ok(())
    }

    pub(crate) fn set_opacity(&self, opacity: f32) -> Result<()> {
        self.root.SetOpacity(opacity.clamp(0.0, 1.0))
    }

    pub(crate) fn present_overlay(&mut self, rect: ScreenRect, overlay: &[u32]) -> Result<()> {
        let size = surface_size(rect);
        let total = surface_pixels(size)?;
        if overlay.len() < total || size != self.size {
            return Err(E_INVALIDARG.into());
        }
        self.overlay_surface.upload(size, overlay)
    }

    pub(crate) fn present(
        &mut self,
        rect: ScreenRect,
        mask: &[u32],
        overlay: &[u32],
    ) -> Result<()> {
        let size = surface_size(rect);
        let total = surface_pixels(size)?;
        if self.solid || mask.len() < total || overlay.len() < total {
            return Err(E_INVALIDARG.into());
        }
        if size != self.size {
            self.mask_surface.surface.Resize(size)?;
            self.overlay_surface.surface.Resize(size)?;
            self.set_visual_size(size)?;
            self.size = size;
        }
        // A graphics device accepts one active BeginDraw. Finish both surfaces in this
        // dispatcher turn so the compositor sees the mask and chrome from the same scene.
        self.mask_surface.upload(size, mask)?;
        self.overlay_surface.upload(size, overlay)?;
        Ok(())
    }

    /// Presents a premultiplied-BGRA foreground `overlay` over a window's glass: all of it at
    /// first and in a new size, `dirty_rects` of it from then on.
    pub(crate) fn present_overlay_solid_mask(
        &mut self,
        rect: ScreenRect,
        overlay: &[u32],
        dirty_rects: &[ScreenRect],
    ) -> Result<()> {
        let size = surface_size(rect);
        let total = surface_pixels(size)?;
        if !self.solid || overlay.len() < total {
            return Err(E_INVALIDARG.into());
        }
        if size != self.size {
            self.overlay_surface.surface.Resize(size)?;
            self.set_visual_size(size)?;
            self.size = size;
            self.overlay_ready = false;
        }
        if !self.mask_ready {
            self.mask_surface.upload(ONE_PIXEL, &[0xFFFF_FFFF])?;
            self.mask_ready = true;
        }
        if !self.overlay_ready {
            self.overlay_surface.upload(size, overlay)?;
            self.overlay_ready = true;
            return Ok(());
        }
        for r in dirty_rects {
            let left = r.x.clamp(0, size.Width);
            let top = r.y.clamp(0, size.Height);
            let right = r.right().clamp(left, size.Width);
            let bottom = r.bottom().clamp(top, size.Height);
            if left < right && top < bottom {
                let rect = RECT {
                    left,
                    top,
                    right,
                    bottom,
                };
                let offset = top as usize * size.Width as usize + left as usize;
                self.overlay_surface.upload_region(
                    SizeInt32 {
                        Width: right - left,
                        Height: bottom - top,
                    },
                    &overlay[offset..],
                    size.Width as u32,
                    Some(&rect),
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod settings_material_tests {
    use super::*;

    #[test]
    fn settings_vibrancy_keeps_colour_but_bounds_brightness() {
        for dark in [false, true] {
            let m = HostBackdrop::window_material(dark, true, true, WINDOW_BLUR);
            let curve = m.tone_curve.expect("Settings compresses brightness");
            let (black, white) = (curve.offset, curve.offset + curve.amplitude);
            if dark {
                assert!(white <= 0.45, "a white window behind stays dark: {white}");
            } else {
                assert!(black >= 0.6, "a black window behind stays light: {black}");
            }
            assert!(m.saturation > 1.2, "colour behind comes through vivid");
        }
    }

    #[test]
    fn settings_glass_transmits_more_background_variation_than_finder() {
        for dark in [false, true] {
            let finder = HostBackdrop::window_material(dark, true, false, WINDOW_BLUR);
            let settings = HostBackdrop::window_material(dark, true, true, WINDOW_BLUR);
            assert!(
                finder.tint[3] - settings.tint[3] >= 0.35,
                "dark={dark}: Settings should transmit substantially more background"
            );
        }
    }
}

const ONE_PIXEL: SizeInt32 = SizeInt32 {
    Width: 1,
    Height: 1,
};

/// How far a window's glass goes on under what is opaque, in pixels: past the reach of its blur.
const GLASS_EDGE: f32 = 2.0 * WINDOW_BLUR + 4.0;

/// How far a window blurs what is behind it, in pixels, unless the Blur setting says otherwise.
const WINDOW_BLUR: f32 = 28.0;

fn surface_pixels(size: SizeInt32) -> Result<usize> {
    (size.Width as usize)
        .checked_mul(size.Height as usize)
        .ok_or_else(|| E_INVALIDARG.into())
}

fn surface_size(rect: ScreenRect) -> SizeInt32 {
    SizeInt32 {
        Width: rect.width.max(1),
        Height: rect.height.max(1),
    }
}

struct DrawingSurface {
    surface: CompositionDrawingSurface,
    interop: ICompositionDrawingSurfaceInterop,
}

impl DrawingSurface {
    fn new(graphics: &CompositionGraphicsDevice, size: SizeInt32) -> Result<Self> {
        let surface = graphics.CreateDrawingSurface2(
            size,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let interop = surface.cast()?;
        Ok(Self { surface, interop })
    }

    fn brush(&self, compositor: &Compositor) -> Result<CompositionSurfaceBrush> {
        let brush = compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        Ok(brush)
    }

    fn upload(&self, size: SizeInt32, pixels: &[u32]) -> Result<()> {
        self.upload_region(size, pixels, size.Width as u32, None)
    }

    fn upload_region(
        &self,
        size: SizeInt32,
        pixels: &[u32],
        stride: u32,
        rect: Option<&RECT>,
    ) -> Result<()> {
        let mut offset = POINT::default();
        let rect = rect.map(std::ptr::from_ref);
        // SAFETY: BeginDraw returns a texture for this update, valid until the matching EndDraw.
        let surface = unsafe { self.interop.BeginDraw::<IDXGISurface>(rect, &mut offset) }
            .map_err(|error| draw_error("BeginDraw", error))?;
        let copy = (|| {
            let left =
                u32::try_from(offset.x).map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
            let top =
                u32::try_from(offset.y).map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
            let region = D3D11_BOX {
                left,
                top,
                right: left + size.Width as u32,
                bottom: top + size.Height as u32,
                front: 0,
                back: 1,
            };
            // SAFETY: BeginDraw grants access to this atlas region. Use the actual resource
            // and subresource index, and bound the copy to the returned BGRA surface.
            unsafe {
                let desc = surface.GetDesc()?;
                if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
                    || region.right > desc.Width
                    || region.bottom > desc.Height
                    || desc.SampleDesc.Count != 1
                {
                    return Err(Error::new(
                        E_INVALIDARG,
                        "Unexpected compositor drawing surface",
                    ));
                }
                let mut subresource = 0;
                let texture: ID3D11Texture2D = match surface.cast::<IDXGISurface2>() {
                    Ok(view) => view.GetResource(&mut subresource)?,
                    Err(_) => surface.cast()?,
                };
                let device = texture.GetDevice()?;
                let context = device.GetImmediateContext()?;
                let pitch = stride.checked_mul(4).ok_or(E_INVALIDARG)?;
                context.UpdateSubresource(
                    &texture,
                    subresource,
                    Some(&region),
                    pixels.as_ptr().cast(),
                    pitch,
                    0,
                );
                // Sent now: left alone, the driver keeps the pixels of every upload until some
                // hundred MB have piled up, then stops this thread for 60-200 ms to clear them.
                // A maximized window got there every 15 frames.
                context.Flush();
                device.GetDeviceRemovedReason()
            }
        })();
        drop(surface);
        // SAFETY: Always balance BeginDraw, including if the bitmap upload failed.
        let end = unsafe { self.interop.EndDraw() }.map_err(|error| draw_error("EndDraw", error));
        copy.map_err(|error| draw_error("UploadDrawingSurface", error))
            .and(end)
    }
}

fn draw_error(operation: &str, error: Error) -> Error {
    Error::new(error.code(), format!("{operation}: {error}"))
}

fn create_glass_brush(
    compositor: &Compositor,
    host: &CompositionBackdropBrush,
    tint: [f32; 4],
    blur: f32,
    saturation: f32,
    tone_curve: Option<BackdropToneCurve>,
) -> Result<CompositionEffectBrush> {
    let source = HSTRING::from("Desktop");
    let parameter = CompositionEffectSourceParameter::Create(&source)?;
    let backdrop = effect(
        CLSID_D2D1GaussianBlur,
        vec![
            EffectProperty::Float(blur.clamp(0.0, 5.0)),
            EffectProperty::UInt(D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED.0 as u32),
            EffectProperty::UInt(D2D1_BORDER_MODE_HARD.0 as u32),
        ],
        vec![EffectSource::Backdrop(parameter)],
    );
    let backdrop = if saturation != 1.0 {
        effect(
            CLSID_D2D1Saturation,
            vec![EffectProperty::Float(saturation.clamp(0.0, 2.0))],
            vec![EffectSource::Effect(backdrop)],
        )
    } else {
        backdrop
    };
    let backdrop = match tone_curve {
        Some(curve) => {
            // D2D1_GAMMATRANSFER_PROP orders amplitude, exponent, offset and disable
            // for each RGBA channel, followed by clamp. Keep the source alpha intact.
            let mut properties = Vec::with_capacity(17);
            for _ in 0..3 {
                properties.extend([
                    EffectProperty::Float(curve.amplitude),
                    EffectProperty::Float(curve.exponent),
                    EffectProperty::Float(curve.offset),
                    EffectProperty::Bool(false),
                ]);
            }
            properties.extend([
                EffectProperty::Float(1.0),
                EffectProperty::Float(1.0),
                EffectProperty::Float(0.0),
                EffectProperty::Bool(true),
                EffectProperty::Bool(true),
            ]);
            effect(
                CLSID_D2D1GammaTransfer,
                properties,
                vec![EffectSource::Effect(backdrop)],
            )
        }
        None => backdrop,
    };
    // Windows.UI.Composition applies the flood alpha when it blends this effect graph.
    let flood = effect(
        CLSID_D2D1Flood,
        vec![EffectProperty::Float4(tint)],
        Vec::new(),
    );
    let composite = effect(
        CLSID_D2D1Composite,
        vec![EffectProperty::UInt(
            D2D1_COMPOSITE_MODE_SOURCE_OVER.0 as u32,
        )],
        vec![EffectSource::Effect(backdrop), EffectSource::Effect(flood)],
    )
    .into_interface::<IGraphicsEffect>();
    let brush = compositor.CreateEffectFactory(&composite)?.CreateBrush()?;
    brush.SetSourceParameter(&source, host)?;
    Ok(brush)
}

enum EffectProperty {
    Bool(bool),
    Float(f32),
    UInt(u32),
    Float4([f32; 4]),
}

enum EffectSource {
    Backdrop(CompositionEffectSourceParameter),
    Effect(ComObject<CompositorEffect>),
}

fn effect(
    id: GUID,
    properties: Vec<EffectProperty>,
    sources: Vec<EffectSource>,
) -> ComObject<CompositorEffect> {
    ComObject::new(CompositorEffect {
        id,
        properties,
        sources,
        name: Mutex::default(),
    })
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct CompositorEffect {
    id: GUID,
    properties: Vec<EffectProperty>,
    sources: Vec<EffectSource>,
    name: Mutex<HSTRING>,
}

impl IGraphicsEffectSource_Impl for CompositorEffect_Impl {}

impl IGraphicsEffect_Impl for CompositorEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for CompositorEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // This static graph exposes no animatable properties.
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let property = self.properties.get(index as usize).ok_or(E_BOUNDS)?;
        match property {
            EffectProperty::Bool(value) => PropertyValue::CreateBoolean(*value),
            EffectProperty::Float(value) => PropertyValue::CreateSingle(*value),
            EffectProperty::UInt(value) => PropertyValue::CreateUInt32(*value),
            EffectProperty::Float4(value) => PropertyValue::CreateSingleArray(value),
        }?
        .cast()
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        // These source objects are agile. Return their local interface directly, without
        // asking COM for a proxy for the marker interface IGraphicsEffectSource.
        match self.sources.get(index as usize).ok_or(E_BOUNDS)? {
            EffectSource::Backdrop(parameter) => parameter.cast(),
            EffectSource::Effect(effect) => Ok(effect.to_interface()),
        }
    }
}
