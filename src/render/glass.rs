//! Frosted Glass mode: true concave-eared notch-shaped blur of the desktop
//! underneath using `Windows.UI.Composition` `HostBackdropBrush` + dense smoked
//! obsidian tint (`rgba(11, 11, 14, 0.86)`), clipped to `shape::outline`.

use super::shape;
use windows::core::{implement, Interface, Ref, Result};
use windows::Graphics::IGeometrySource2D;
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{E_NOTIMPL, HWND};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGeometrySource2DInterop, IGeometrySource2DInterop_Impl,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows_numerics::{Vector2, Vector3};

/// Dense smoked obsidian glass tint (`rgba(11, 11, 14, 0.86)`).
const TINT: Color = Color { A: 0xDB, R: 0x0B, G: 0x0B, B: 0x0E };
const TOP: f32 = 4.0;

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct GeometrySource(ID2D1Geometry);

impl windows::Graphics::IGeometrySource2D_Impl for GeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for GeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }
    fn TryGetGeometryUsingFactory(&self, _factory: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

pub struct Glass {
    _queue: Option<DispatcherQueueController>,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    sprites: [SpriteVisual; 2],
    factory: ID2D1Factory1,
    canvas: (u32, u32),
    last: Option<(i32, i32, i32, i32)>,
}

impl Glass {
    pub fn new(hwnd: HWND, factory: &ID2D1Factory1, canvas: (u32, u32)) -> Result<Glass> {
        unsafe {
            let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })
            .ok();
            let on: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &on as *const i32 as *const _,
                4,
            );

            let compositor = Compositor::new()?;
            let desktop: ICompositorDesktopInterop = compositor.cast()?;
            // Non-topmost target layered directly underneath DirectComposition content.
            let target = desktop.CreateDesktopWindowTarget(hwnd, false)?;
            let root = compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;

            let size = Vector2 { X: canvas.0 as f32, Y: canvas.1 as f32 };
            let blur = compositor.CreateSpriteVisual()?;
            blur.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            blur.SetSize(size)?;
            let tint = compositor.CreateSpriteVisual()?;
            tint.SetBrush(&compositor.CreateColorBrushWithColor(TINT)?)?;
            tint.SetSize(size)?;
            let kids = root.Children()?;
            kids.InsertAtTop(&blur)?;
            kids.InsertAtTop(&tint)?;
            Ok(Glass {
                _queue: queue,
                compositor,
                _target: target,
                root,
                sprites: [blur, tint],
                factory: factory.clone(),
                canvas,
                last: None,
            })
        }
    }

    pub fn resize(&mut self, canvas: (u32, u32)) -> Result<()> {
        if canvas != self.canvas {
            for s in &self.sprites {
                s.SetSize(Vector2 { X: canvas.0 as f32, Y: canvas.1 as f32 })?;
            }
            self.canvas = canvas;
        }
        self.last = None;
        Ok(())
    }

    pub fn set_visible(&self, on: bool) -> Result<()> {
        self.root.SetIsVisible(on)
    }

    pub fn set_lift(&self, dy: f32) -> Result<()> {
        self.root.SetOffset(Vector3 { X: 0.0, Y: -dy, Z: 0.0 })
    }

    pub fn set_shape(&mut self, w: f32, h: f32, scale: f32) -> Result<()> {
        let s = scale;
        let key = (
            (w * s * 2.0).round() as i32,
            (h * s * 2.0).round() as i32,
            self.canvas.0 as i32,
            self.canvas.1 as i32,
        );
        if self.last == Some(key) {
            return Ok(());
        }
        self.last = Some(key);
        let m = shape::metrics(w, h);
        let geo = shape::outline(
            &self.factory,
            (self.canvas.0 / 2) as f32,
            w * s,
            h * s,
            (shape::EAR * s).round(),
            m.radius * s,
            TOP,
        )?;
        let source: IGeometrySource2D = GeometrySource(geo.cast()?).into();
        let path = CompositionPath::Create(&source)?;
        let clip = self
            .compositor
            .CreateGeometricClipWithGeometry(&self.compositor.CreatePathGeometryWithPath(&path)?)?;
        self.root.SetClip(&clip)
    }
}
