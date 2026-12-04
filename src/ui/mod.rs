pub mod views;

use crate::features::media;
use crate::render::text::Text;
use crate::render::Renderer;
pub use crate::render::LayerDef;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::ID2D1DeviceContext;

/// Everything a view needs to draw one layer.
pub struct DrawCx<'a> {
    pub dc: &'a ID2D1DeviceContext,
    pub r: &'a Renderer,
    pub text: &'a mut Text,
}

/// Every open page has the same size, so switching pages never resizes the notch.
pub const PAGE: (f32, f32) = (420.0, 172.0);

/// A looping scroll run by DWM: a `visible`-wide window onto the layer that
/// holds for `hold` s, then moves `distance` px at `speed` px/s and wraps.
#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    pub visible: f32,
    pub distance: f32,
    pub hold: f64,
    pub speed: f32,
}

/// Bitmask of layers to redraw.
pub type Mask = u32;
pub const ALL: Mask = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mouse {
    Move,
    Down,
    Up,
    DoubleClick,
    RightUp,
    Leave,
}

pub enum Action {
    Media(media::Cmd),
    OpenDevices,
    SetOutput(String),
    Volume(f32),
    Tray(TrayCmd),
    Alert(views::alert::AlertKey, views::alert::AlertAction),
    Control(views::controls::ControlCmd),
    Claude(views::claude::ClaudeCmd),
    Connector(views::canvas::ConnectorCmd),
}

pub enum TrayCmd {
    /// Drag these items out (modal OLE drag).
    DragOut(Vec<u64>),
    /// Put the item back on the clipboard.
    Copy(u64),
    Open(u64),
    Menu(u64),
    Remove(u64),
    Pin(u64),
    HoldClipboard,
    ClearAll,
}

/// What a view did with an input event.
#[derive(Default)]
pub struct Resp {
    /// The view used the event; the notch should not treat it as a click.
    pub handled: bool,
    pub redraw: Mask,
    /// The view's size or layer set changed.
    pub relayout: bool,
    pub hand: bool,
    /// Some(true) to capture the mouse (drag), Some(false) to release.
    pub capture: Option<bool>,
    pub action: Option<Action>,
}

/// An open or compact view. Layers are rasterized only when asked to redraw;
/// anything that moves continuously is done by composition (see `render::content`).
pub trait View {
    /// Body size this view wants, in logical pixels.
    fn size(&self) -> (f32, f32);
    fn layers(&self) -> Vec<LayerDef>;
    /// Draws layer `i` in view-local logical pixels onto a transparent
    /// surface that sits over the black body.
    fn draw(&mut self, cx: &mut DrawCx, i: usize) -> Result<()>;
    /// For a layer that scrolls in a loop (title marquee, progress wave).
    fn marquee(&self, _i: usize) -> Option<Scroll> {
        None
    }
    /// Bar indicator: count and view-local rect.
    fn bars(&self) -> Option<(usize, [f32; 4])> {
        None
    }
    /// Colour of the bars.
    fn bar_color(&self) -> windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
        crate::render::color::ACCENT
    }
    fn mouse(&mut self, _ev: Mouse, _x: f32, _y: f32) -> Resp {
        Resp::default()
    }
    fn wheel(&mut self, _steps: f32) -> Resp {
        Resp::default()
    }
    /// How often the view wants `tick` while visible, if at all.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    fn tick(&mut self) -> Mask {
        0
    }
}
