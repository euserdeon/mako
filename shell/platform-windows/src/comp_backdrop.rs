use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use shell_core::{DockThemeMode, GlassProfile, MovedPixels, ScreenRect};
use windows::Foundation::{IPropertyValue, PropertyValue, TypedEventHandler};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl, SizeInt32};
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBitmapInterpolationMode, CompositionColorBrush,
    CompositionDrawingSurface,
    CompositionEffectBrush, CompositionEffectSourceParameter, CompositionGraphicsDevice,
    CompositionMaskBrush, CompositionObject, CompositionPath, CompositionPathGeometry,
    CompositionRoundedRectangleGeometry, CompositionStretch, CompositionSurfaceBrush, Compositor,
    ContainerVisual, SpriteVisual, Visual,
};
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BORDER_MODE_HARD, D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_END_CLOSED,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1Composite, CLSID_D2D1Flood, CLSID_D2D1GammaTransfer, CLSID_D2D1GaussianBlur,
    CLSID_D2D1Saturation, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAUSSIANBLUR_OPTIMIZATION_SPEED,
    D2D1CreateFactory, ID2D1Factory, ID2D1Geometry,
};
use windows::Win32::Graphics::Direct3D11::{D3D11_BOX, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface, IDXGISurface2, IDXGISwapChain1};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT, IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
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
    graphics: CompositionGraphicsDevice,
    compositor: Compositor,
    _queue: DispatcherGuard,
    _apartment: RoInitGuard,
    size: SizeInt32,
    material: Material,
    /// Continuous squircle clip on the root (backdrop and content together) for macOS-sized corners.
    corner: Option<WindowCornerClip>,
}

enum WindowCornerClip {
    SquirclePath {
        factory: ID2D1Factory,
        geometry: CompositionPathGeometry,
        radius: f32,
    },
    RoundedFallback {
        geometry: CompositionRoundedRectangleGeometry,
        radius: f32,
    },
}

impl WindowCornerClip {
    fn radius(&self) -> f32 {
        match self {
            Self::SquirclePath { radius, .. } | Self::RoundedFallback { radius, .. } => *radius,
        }
    }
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
        self.update_material(Self::window_material(
            dark_mode,
            transparent,
            settings,
            blur,
        ))
    }

    /// Blurs what is behind a window as much as the Blur setting asks for.
    pub(crate) fn set_window_blur(&mut self, glass: GlassProfile, dark_mode: bool) -> Result<()> {
        let mode = if dark_mode {
            DockThemeMode::Dark
        } else {
            DockThemeMode::Light
        };
        // In whole pixels: every other blur is a brush of its own.
        let blur = glass.blurred(mode, WINDOW_BLUR).round();
        self.update_material(Material {
            blur,
            ..self.material
        })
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
            graphics,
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
        match &self.corner {
            Some(WindowCornerClip::SquirclePath {
                factory,
                geometry,
                radius,
            }) => {
                if let Ok(path) =
                    build_squircle_path(factory, visual_size.x, visual_size.y, *radius)
                {
                    geometry.SetPath(&path)?;
                }
            }
            Some(WindowCornerClip::RoundedFallback { geometry, .. }) => {
                geometry.SetSize(visual_size)?;
            }
            None => {}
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

    /// Clips the whole window (backdrop and content) to a continuous squircle of `radius`
    /// physical pixels, or removes the clip at 0. Falls back to WinRT rounded-rectangle clip if
    /// Direct2D path creation is unavailable.
    pub(crate) fn set_corner_radius(&mut self, radius: f32) -> Result<()> {
        let radius = radius.max(0.0);
        if self.corner.as_ref().map_or(0.0, WindowCornerClip::radius) == radius {
            return Ok(());
        }
        if radius == 0.0 {
            self.root.SetClip(None)?;
            self.corner = None;
            return Ok(());
        }
        let width = self.size.Width as f32;
        let height = self.size.Height as f32;
        match self.corner.take() {
            Some(WindowCornerClip::SquirclePath {
                factory, geometry, ..
            }) => {
                let path = build_squircle_path(&factory, width, height, radius)?;
                geometry.SetPath(&path)?;
                self.corner = Some(WindowCornerClip::SquirclePath {
                    factory,
                    geometry,
                    radius,
                });
                return Ok(());
            }
            Some(WindowCornerClip::RoundedFallback { geometry, .. }) => {
                geometry.SetCornerRadius(Vector2::new(radius, radius))?;
                self.corner = Some(WindowCornerClip::RoundedFallback { geometry, radius });
                return Ok(());
            }
            None => {}
        }
        if let Ok((factory, path)) = create_d2d_factory().and_then(|factory| {
            Ok((
                factory.clone(),
                build_squircle_path(&factory, width, height, radius)?,
            ))
        }) && let Ok(geometry) = self.compositor.CreatePathGeometryWithPath(&path)
            && let Ok(clip) = self.compositor.CreateGeometricClipWithGeometry(&geometry)
        {
            self.root.SetClip(&clip)?;
            self.corner = Some(WindowCornerClip::SquirclePath {
                factory,
                geometry,
                radius,
            });
            return Ok(());
        }
        let geometry = self.compositor.CreateRoundedRectangleGeometry()?;
        geometry.SetSize(Vector2::new(width, height))?;
        geometry.SetCornerRadius(Vector2::new(radius, radius))?;
        let clip = self.compositor.CreateGeometricClipWithGeometry(&geometry)?;
        self.root.SetClip(&clip)?;
        self.corner = Some(WindowCornerClip::RoundedFallback { geometry, radius });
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

    /// A picture of the app's own above everything else the window shows (above a page another
    /// engine renders too), for popovers such as Sonari's suggestions. Hidden until shown.
    pub(crate) fn add_top_layer(&self) -> Result<TopLayer> {
        let visual = self.compositor.CreateSpriteVisual()?;
        let size = SizeInt32 {
            Width: 1,
            Height: 1,
        };
        let surface = DrawingSurface::new(&self.graphics, size)?;
        visual.SetBrush(&surface.brush(&self.compositor)?)?;
        visual.SetIsVisible(false)?;
        // The glass: what is behind the panel, blurred and a little richer.
        let glass = (|| -> Result<SpriteVisual> {
            let sprite = self.compositor.CreateSpriteVisual()?;
            let behind = self.compositor.CreateBackdropBrush()?;
            let brush = create_glass_brush(&self.compositor, &behind, [0.0, 0.0, 0.0, 0.0], 5.0, 1.4, None)?;
            sprite.SetBrush(&brush)?;
            sprite.SetIsVisible(false)?;
            self.root.Children()?.InsertAtTop(&sprite)?;
            Ok(sprite)
        })()
        .ok();
        self.root.Children()?.InsertAtTop(&visual)?;
        Ok(TopLayer {
            visual,
            surface,
            size,
            glass,
            compositor: self.compositor.clone(),
            shown: false,
            animated: true,
        })
    }

    /// A new visual above the window's glass and its drawn content, clipped with them to the
    /// window's corners, for what another engine renders into it.
    pub(crate) fn add_top_container(&self) -> Result<ContainerVisual> {
        let visual = self.compositor.CreateContainerVisual()?;
        self.root.Children()?.InsertAtTop(&visual)?;
        Ok(visual)
    }

    /// Binds a DXGI flip-model `swap_chain` into a compositor visual inserted **below** the
    /// window's drawn UI overlay (and above its glass backdrop), clipped to the window's squircle.
    ///
    /// Used by hardware-accelerated video playback so zero-copy GPU frames render natively behind
    /// Mako's chrome, controls, and Liquid Glass overlays. Drop the returned [`SwapChainLayer`]
    /// before destroying the window.
    pub(crate) fn add_swapchain_below_overlay(
        &self,
        swap_chain: &IDXGISwapChain1,
    ) -> Result<SwapChainLayer> {
        let interop = self.compositor.cast::<ICompositorInterop>()?;
        // SAFETY: `swap_chain` is a live DXGI swapchain created for composition on a compatible
        // D3D11/DXGI device; the compositor retains a COM reference to the wrapped surface.
        let surface = unsafe { interop.CreateCompositionSurfaceForSwapChain(swap_chain) }?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
        let visual = self.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&brush)?;
        visual.SetSize(Vector2::new(
            self.size.Width as f32,
            self.size.Height as f32,
        ))?;
        self.root
            .Children()?
            .InsertBelow(&visual, &self.overlay_visual)?;
        Ok(SwapChainLayer {
            root: self.root.clone(),
            visual,
            _brush: brush,
        })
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

    /// [`Self::present_overlay_solid_mask`] for a frame that has pixels of the last one in other
    /// places: the graphics card has those already, and they go there without being sent again.
    pub(crate) fn present_overlay_moved(
        &mut self,
        rect: ScreenRect,
        overlay: &[u32],
        moved: &[MovedPixels],
        dirty_rects: &[ScreenRect],
    ) -> Result<()> {
        let is_kept = self.overlay_ready && surface_size(rect) == self.size;
        let has_to_be_sent = |moved: &&MovedPixels| !is_kept || self.overlay_surface.scroll(moved).is_err();
        let sent: Vec<ScreenRect> = moved.iter().filter(has_to_be_sent).map(|moved| moved.area).collect();
        self.present_overlay_solid_mask(rect, overlay, &[dirty_rects, &sent].concat())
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
        let mut clamped: Vec<RECT> = Vec::with_capacity(dirty_rects.len());
        let mut area_sum: u64 = 0;
        let mut min_l = i32::MAX;
        let mut min_t = i32::MAX;
        let mut max_r = 0i32;
        let mut max_b = 0i32;
        for r in dirty_rects {
            let left = r.x.clamp(0, size.Width);
            let top = r.y.clamp(0, size.Height);
            let right = r.right().clamp(left, size.Width);
            let bottom = r.bottom().clamp(top, size.Height);
            if left < right && top < bottom {
                area_sum += (right - left) as u64 * (bottom - top) as u64;
                min_l = min_l.min(left);
                min_t = min_t.min(top);
                max_r = max_r.max(right);
                max_b = max_b.max(bottom);
                clamped.push(RECT {
                    left,
                    top,
                    right,
                    bottom,
                });
            }
        }
        if clamped.is_empty() {
            return Ok(());
        }
        // Coalesce multiple dirty rects into one single BeginDraw/UpdateSubresource/EndDraw
        // when their bounding box adds <= 35% extra pixels, avoiding extra DComp roundtrips.
        if clamped.len() > 1 {
            let bbox_area = (max_r - min_l) as u64 * (max_b - min_t) as u64;
            if bbox_area * 100 <= area_sum * 135 {
                let rect = RECT {
                    left: min_l,
                    top: min_t,
                    right: max_r,
                    bottom: max_b,
                };
                let offset = min_t as usize * size.Width as usize + min_l as usize;
                return self.overlay_surface.upload_region(
                    SizeInt32 {
                        Width: max_r - min_l,
                        Height: max_b - min_t,
                    },
                    &overlay[offset..],
                    size.Width as u32,
                    Some(&rect),
                    true,
                );
            }
        }
        let last_idx = clamped.len() - 1;
        for (i, rect) in clamped.into_iter().enumerate() {
            let offset = rect.top as usize * size.Width as usize + rect.left as usize;
            self.overlay_surface.upload_region(
                SizeInt32 {
                    Width: rect.right - rect.left,
                    Height: rect.bottom - rect.top,
                },
                &overlay[offset..],
                size.Width as u32,
                Some(&rect),
                i == last_idx,
            )?;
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

/// A DXGI swapchain visual hosted below the window's UI overlay (`HostBackdrop::add_swapchain_below_overlay`).
///
/// Removes itself from the compositor visual tree on drop. Drop before the window.
pub(crate) struct SwapChainLayer {
    root: ContainerVisual,
    visual: SpriteVisual,
    _brush: CompositionSurfaceBrush,
}

impl SwapChainLayer {
    /// Positions and sizes the swapchain visual in physical client pixels.
    pub(crate) fn set_bounds(&self, x: f32, y: f32, width: f32, height: f32) -> Result<()> {
        self.visual
            .SetOffset(windows_numerics::Vector3::new(x, y, 0.0))?;
        self.visual
            .SetSize(Vector2::new(width.max(1.0), height.max(1.0)))
    }

    /// Shows or hides the swapchain visual without tearing down its surface.
    pub(crate) fn set_visible(&self, visible: bool) -> Result<()> {
        self.visual.SetIsVisible(visible)
    }
}

impl Drop for SwapChainLayer {
    fn drop(&mut self) {
        if let Ok(children) = self.root.Children() {
            let _ = children.Remove(&self.visual);
        }
    }
}

/// See [`HostBackdrop::add_top_layer`]. Drop it before the window.
pub(crate) struct TopLayer {
    visual: SpriteVisual,
    surface: DrawingSurface,
    size: SizeInt32,
    /// Real glass under the drawn panel: what is behind it (the page, the toolbar) blurred by the
    /// compositor.
    glass: Option<SpriteVisual>,
    compositor: Compositor,
    shown: bool,
    animated: bool,
}

/// Where the glass goes within a layer: the panel, its corners' radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanelGlass {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

impl TopLayer {
    /// Opening and closing move (off for reduced motion).
    pub(crate) fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
    }

    /// Shows premultiplied-BGRA `pixels` (`width` × `height`) at `(x, y)` of the window.
    pub(crate) fn show(&mut self, x: i32, y: i32, width: u32, height: u32, pixels: &[u32]) -> Result<()> {
        self.show_panel(x, y, width, height, pixels, None)
    }

    /// Shows `pixels` as [`show`](Self::show) does, with real glass under `panel`; a layer that
    /// was hidden comes in growing from its top and fading in.
    pub(crate) fn show_panel(
        &mut self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: &[u32],
        panel: Option<PanelGlass>,
    ) -> Result<()> {
        self.put(x, y, width, height, pixels)?;
        if let Some(glass) = &self.glass {
            match panel {
                Some(p) => {
                    glass.SetOffset(windows_numerics::Vector3::new(x as f32 + p.x, y as f32 + p.y, 0.0))?;
                    glass.SetSize(Vector2::new(p.width, p.height))?;
                    let shape = self.compositor.CreateRoundedRectangleGeometry()?;
                    shape.SetSize(Vector2::new(p.width, p.height))?;
                    shape.SetCornerRadius(Vector2::new(p.radius, p.radius))?;
                    glass.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&shape)?)?;
                    glass.SetCenterPoint(windows_numerics::Vector3::new(p.width * 0.5, 0.0, 0.0))?;
                    glass.SetIsVisible(true)?;
                }
                None => glass.SetIsVisible(false)?,
            }
        }
        let center = panel.map_or((width as f32 * 0.5, 0.0), |p| (p.x + p.width * 0.5, p.y));
        self.visual.SetCenterPoint(windows_numerics::Vector3::new(center.0, center.1, 0.0))?;
        if !self.shown {
            self.shown = true;
            self.entrance()?;
        }
        Ok(())
    }

    /// Grows from 96% and fades in, a spring's settle in the compositor: nothing to draw after.
    fn entrance(&self) -> Result<()> {
        let visuals: Vec<&SpriteVisual> = std::iter::once(&self.visual)
            .chain(self.glass.iter().filter(|g| g.IsVisible().unwrap_or(false)))
            .collect();
        if !self.animated {
            for v in visuals {
                v.StopAnimation(&HSTRING::from("Opacity"))?;
                v.StopAnimation(&HSTRING::from("Scale"))?;
                v.SetOpacity(1.0)?;
                v.SetScale(windows_numerics::Vector3::new(1.0, 1.0, 1.0))?;
            }
            return Ok(());
        }
        let ease = self
            .compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.2, 0.9), Vector2::new(0.25, 1.0))?;
        let time = windows::Foundation::TimeSpan { duration: 1_800_000 };
        let fade = self.compositor.CreateScalarKeyFrameAnimation()?;
        fade.InsertKeyFrame(0.0, 0.0)?;
        fade.InsertKeyFrameWithEasingFunction(1.0, 1.0, &ease)?;
        fade.SetDuration(time)?;
        let grow = self.compositor.CreateVector3KeyFrameAnimation()?;
        grow.InsertKeyFrame(0.0, windows_numerics::Vector3::new(0.96, 0.96, 1.0))?;
        grow.InsertKeyFrameWithEasingFunction(1.0, windows_numerics::Vector3::new(1.0, 1.0, 1.0), &ease)?;
        grow.SetDuration(time)?;
        for v in visuals {
            v.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
            v.StartAnimation(&HSTRING::from("Scale"), &grow)?;
        }
        Ok(())
    }

    fn put(&mut self, x: i32, y: i32, width: u32, height: u32, pixels: &[u32]) -> Result<()> {
        let size = SizeInt32 {
            Width: width.max(1) as i32,
            Height: height.max(1) as i32,
        };
        if pixels.len() < (size.Width * size.Height) as usize {
            return Err(E_INVALIDARG.into());
        }
        if size != self.size {
            self.surface.surface.Resize(size)?;
            self.visual
                .SetSize(Vector2::new(size.Width as f32, size.Height as f32))?;
            self.size = size;
        }
        self.surface.upload(size, pixels)?;
        self.visual
            .SetOffset(windows_numerics::Vector3::new(x as f32, y as f32, 0.0))?;
        self.visual.SetIsVisible(true)
    }

    /// Hides the layer: it fades out (and its glass with it), then shows nothing.
    pub(crate) fn hide(&mut self) {
        if !self.shown {
            return;
        }
        self.shown = false;
        let faded = (|| -> Result<()> {
            if !self.animated {
                return Err(E_INVALIDARG.into());
            }
            let ease = self
                .compositor
                .CreateCubicBezierEasingFunction(Vector2::new(0.4, 0.0), Vector2::new(1.0, 1.0))?;
            let fade = self.compositor.CreateScalarKeyFrameAnimation()?;
            fade.InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)?;
            fade.SetDuration(windows::Foundation::TimeSpan { duration: 1_100_000 })?;
            for v in std::iter::once(&self.visual).chain(self.glass.iter()) {
                v.StartAnimation(&HSTRING::from("Opacity"), &fade)?;
            }
            Ok(())
        })();
        if faded.is_err() {
            let _ = self.visual.SetIsVisible(false);
            if let Some(glass) = &self.glass {
                let _ = glass.SetIsVisible(false);
            }
        }
    }
}

/// What the [`Frost`]s of one thread are made with.
pub(crate) struct Frosts {
    compositor: Compositor,
    settings: UISettings,
    _queue: DispatcherGuard,
    _apartment: RoInitGuard,
}

impl Frosts {
    /// For this thread, which has to go on taking its messages.
    pub(crate) fn new() -> Result<Rc<Self>> {
        let apartment = RoInitGuard::new()?;
        let queue = DispatcherGuard::new()?;
        Ok(Rc::new(Self {
            compositor: Compositor::new()?,
            settings: UISettings::new()?,
            _queue: queue,
            _apartment: apartment,
        }))
    }
}

/// When a [`Frost`] that comes is one plain colour, until when it stays so, and when it is clear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrostSteps {
    pub plain: Duration,
    pub held: Duration,
    pub clear: Duration,
}

/// What is behind a window of ours, blurred, under a colour. Windows draws it, and how it comes and
/// goes too: there is no frame of ours in it, and nobody's once it is there with nothing moving behind.
pub(crate) struct Frost {
    // The target and all that is in it go before what they were made with.
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    glass: SpriteVisual,
    colour: SpriteVisual,
    ink: CompositionColorBrush,
    corners: CompositionRoundedRectangleGeometry,
    of: Rc<Frosts>,
}

impl Frost {
    /// In `hwnd`, a window of this process that shows nothing of its own. Not seen until it comes.
    pub(crate) fn new(of: &Rc<Frosts>, hwnd: HWND) -> Result<Self> {
        let enabled = 1i32;
        // SAFETY: Sets one number about a window of ours.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const enabled).cast(),
                std::mem::size_of_val(&enabled) as u32,
            )
        }?;
        let compositor = &of.compositor;
        let root = compositor.CreateContainerVisual()?;
        root.SetOpacity(0.0)?;
        let behind = compositor.CreateHostBackdropBrush()?;
        let glass = compositor.CreateSpriteVisual()?;
        glass.SetBrush(&create_glass_brush(compositor, &behind, [0.0; 4], 5.0, 1.2, None)?)?;
        let ink = compositor.CreateColorBrush()?;
        let colour = compositor.CreateSpriteVisual()?;
        colour.SetBrush(&ink)?;
        root.Children()?.InsertAtTop(&glass)?;
        root.Children()?.InsertAtTop(&colour)?;
        let corners = compositor.CreateRoundedRectangleGeometry()?;
        root.SetClip(&compositor.CreateGeometricClipWithGeometry(&corners)?)?;
        // SAFETY: A window of ours, which outlives this.
        let target = unsafe {
            compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)
        }?;
        target.SetRoot(&root)?;
        Ok(Self { _target: target, root, glass, colour, ink, corners, of: Rc::clone(of) })
    }

    /// Fills a window of this size, round at its two upper corners.
    pub(crate) fn fill(&self, width: i32, height: i32, corner: i32) -> Result<()> {
        let (size, corner) = (Vector2::new(width as f32, height as f32), corner as f32);
        self.root.SetSize(size)?;
        self.glass.SetSize(size)?;
        self.colour.SetSize(size)?;
        // The lower ones are past its end.
        self.corners.SetSize(Vector2::new(size.x, size.y + corner))?;
        self.corners.SetCornerRadius(Vector2::new(corner, corner))
    }

    /// Comes as one plain `colour` first, so that what is under it may change without being seen, and
    /// then lets that through, blurred, but for a `tint` of the colour. `None` for `steps`: at once.
    pub(crate) fn come(&self, colour: u32, tint: f32, steps: Option<FrostSteps>) -> Result<()> {
        let [_, r, g, b] = colour.to_be_bytes();
        self.ink.SetColor(Color { A: 255, R: r, G: g, B: b })?;
        // With the transparency effects of Windows off there is nothing to be seen through it.
        let clear = self.of.settings.AdvancedEffectsEnabled().unwrap_or(true);
        self.glass.SetIsVisible(clear)?;
        let tint = if clear { tint } else { 1.0 };
        let Some(FrostSteps { plain, held, clear }) = steps else {
            stay_at(&self.colour, tint)?;
            return stay_at(&self.root, 1.0);
        };
        let part = |at: Duration| at.as_secs_f32() / clear.as_secs_f32();
        self.fade(&self.root, &[(1.0, 1.0)], plain)?;
        self.fade(&self.colour, &[(part(plain), 1.0), (part(held), 1.0), (1.0, tint)], clear)
    }

    /// Fades away from however much of it there is. `None`: at once.
    pub(crate) fn go(&self, time: Option<Duration>) -> Result<()> {
        match time {
            Some(time) => self.fade(&self.root, &[(1.0, 0.0)], time),
            None => stay_at(&self.root, 0.0),
        }
    }

    /// From what it is now through `steps`: parts of the `time`, and how much of it is seen then.
    fn fade(&self, what: &impl Interface, steps: &[(f32, f32)], time: Duration) -> Result<()> {
        let compositor = &self.of.compositor;
        let ease = compositor
            .CreateCubicBezierEasingFunction(Vector2::new(0.3, 0.0), Vector2::new(0.3, 1.0))?;
        let fade = compositor.CreateScalarKeyFrameAnimation()?;
        for &(at, seen) in steps {
            fade.InsertKeyFrameWithEasingFunction(at, seen, &ease)?;
        }
        fade.SetDuration(windows::Foundation::TimeSpan { duration: (time.as_nanos() / 100) as i64 })?;
        what.cast::<CompositionObject>()?.StartAnimation(&HSTRING::from("Opacity"), &fade)
    }
}

/// Ends any fade of `what`, with this much of it seen.
fn stay_at(what: &impl Interface, seen: f32) -> Result<()> {
    what.cast::<CompositionObject>()?.StopAnimation(&HSTRING::from("Opacity"))?;
    what.cast::<Visual>()?.SetOpacity(seen)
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

    /// Has the pixels of `moved.area` go where they are now, and nothing outside it change.
    fn scroll(&self, moved: &MovedPixels) -> Result<()> {
        let MovedPixels { area, dx, dy } = *moved;
        let area = RECT { left: area.x, top: area.y, right: area.right(), bottom: area.bottom() };
        // SAFETY: Both rects outlive the call, and no `BeginDraw` waits for its `EndDraw` here.
        unsafe { self.interop.Scroll(Some(&raw const area), Some(&raw const area), dx, dy) }
            .map_err(|error| draw_error("Scroll", error))
    }

    fn upload(&self, size: SizeInt32, pixels: &[u32]) -> Result<()> {
        self.upload_region(size, pixels, size.Width as u32, None, true)
    }

    fn upload_region(
        &self,
        size: SizeInt32,
        pixels: &[u32],
        stride: u32,
        rect: Option<&RECT>,
        flush: bool,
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
                // Sent now on the last upload of the frame: left alone, the driver keeps the
                // pixels of every upload until some hundred MB have piled up, then stops this
                // thread for 60-200 ms to clear them. A maximized window got there every 15 frames.
                if flush {
                    context.Flush();
                }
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
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // How far a blur reaches is all that moves here (a sheet coming into focus).
        // SAFETY: The compositor passes a string of its own, and room for both answers.
        unsafe {
            if self.id != CLSID_D2D1GaussianBlur || name.to_string().ok().as_deref() != Some("BlurAmount") || index.is_null() || mapping.is_null() {
                return Err(E_INVALIDARG.into());
            }
            index.write(0);
            mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT);
        }
        Ok(())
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

const SQUIRCLE_CORNER_SEGMENTS: usize = 16;

/// Clockwise outline points for a continuous squircle window of `width × height` with `radius`,
/// sampled from `tidal_glass::math::continuous_corner_point` so the compositor clip matches the
/// drop shadow SDF to sub-pixel precision.
fn squircle_outline_points(width: f32, height: f32, radius: f32) -> Vec<[f32; 2]> {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let half = tidal_glass::math::Vec2::new(w * 0.5, h * 0.5);
    let span = tidal_glass::math::continuous_corner_span(half, radius);
    if span <= 1e-3 {
        return vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
    }
    let mut pts = Vec::with_capacity((SQUIRCLE_CORNER_SEGMENTS + 1) * 4);
    let n = SQUIRCLE_CORNER_SEGMENTS as f32;

    // Top-right: (w - span, 0) -> (w, span)
    for i in 0..=SQUIRCLE_CORNER_SEGMENTS {
        let q = tidal_glass::math::continuous_corner_point(half, radius, 1.0 - i as f32 / n);
        pts.push([w - span + q.x, span - q.y]);
    }
    // Bottom-right: (w, h - span) -> (w - span, h)
    for i in 0..=SQUIRCLE_CORNER_SEGMENTS {
        let q = tidal_glass::math::continuous_corner_point(half, radius, i as f32 / n);
        pts.push([w - span + q.x, h - span + q.y]);
    }
    // Bottom-left: (span, h) -> (0, h - span)
    for i in 0..=SQUIRCLE_CORNER_SEGMENTS {
        let q = tidal_glass::math::continuous_corner_point(half, radius, 1.0 - i as f32 / n);
        pts.push([span - q.x, h - span + q.y]);
    }
    // Top-left: (0, span) -> (span, 0)
    for i in 0..=SQUIRCLE_CORNER_SEGMENTS {
        let q = tidal_glass::math::continuous_corner_point(half, radius, i as f32 / n);
        pts.push([span - q.x, span - q.y]);
    }
    pts
}

fn create_d2d_factory() -> Result<ID2D1Factory> {
    // SAFETY: Creates a thread-local single-threaded Direct2D factory for geometry paths only.
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

fn build_squircle_path(
    factory: &ID2D1Factory,
    width: f32,
    height: f32,
    radius: f32,
) -> Result<CompositionPath> {
    let pts = squircle_outline_points(width, height, radius);
    // SAFETY: `factory` is a valid STA Direct2D factory; `sink` is balanced with `EndFigure` and `Close`.
    let path_geometry = unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        let first = pts[0];
        sink.BeginFigure(Vector2::new(first[0], first[1]), D2D1_FIGURE_BEGIN_FILLED);
        let rest: Vec<Vector2> = pts[1..].iter().map(|&[x, y]| Vector2::new(x, y)).collect();
        sink.AddLines(&rest);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        path
    };
    let source = ComObject::new(D2DGeometrySource {
        geometry: path_geometry.cast()?,
    });
    CompositionPath::Create(&source.to_interface::<IGeometrySource2D>())
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct D2DGeometrySource {
    geometry: ID2D1Geometry,
}

impl IGeometrySource2D_Impl for D2DGeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for D2DGeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }

    fn TryGetGeometryUsingFactory(
        &self,
        _factory: windows::core::Ref<'_, ID2D1Factory>,
    ) -> Result<ID2D1Geometry> {
        Ok(self.geometry.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squircle_window_outline_lies_on_continuous_sdf_zero_level() {
        let (w, h, r) = (800.0_f32, 600.0_f32, 26.0_f32);
        let half = tidal_glass::math::Vec2::new(w * 0.5, h * 0.5);
        let pts = squircle_outline_points(w, h, r);
        assert_eq!(pts.len(), (SQUIRCLE_CORNER_SEGMENTS + 1) * 4);
        for [x, y] in pts {
            assert!((0.0..=w).contains(&x), "x out of bounds: {x}");
            assert!((0.0..=h).contains(&y), "y out of bounds: {y}");
            let d = tidal_glass::math::sdf_continuous_rect(
                tidal_glass::math::Vec2::new(x - half.x, y - half.y),
                half,
                r,
            );
            assert!(d.abs() < 1e-2, "outline point ({x}, {y}) off SDF: d={d}");
        }
    }

    #[test]
    fn direct2d_squircle_path_wraps_into_winrt_composition_path() {
        let _ro = RoInitGuard::new().expect("RoInitialize STA");
        let factory = create_d2d_factory().expect("Direct2D factory");
        let path = build_squircle_path(&factory, 800.0, 600.0, 26.0)
            .expect("CompositionPath from continuous squircle Direct2D geometry");
        drop(path);
    }
}
