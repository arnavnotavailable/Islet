//! View content on composition layers.
//!
//! Two groups live inside the body clip: the compact capsule content
//! (`G_COMPACT`) and the open view (`G_OPEN`). Each group has layers (surfaces
//! rasterized only when their content changes) and optional bars (an audio
//! level indicator made of composition visuals).
//!
//! Things that move every frame are composition properties, not redraws:
//! - layer/group opacity (fades),
//! - marquee scrolling: a layer holds the text twice; DWM loops an offset and
//!   clip animation over it, so scrolling costs no CPU in our process,
//! - bar heights: scale transforms, either set from the audio meter or looped
//!   by a DWM keyframe animation.

use super::{color, matrix, paint, Renderer};
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;

pub const G_COMPACT: usize = 0;
pub const G_OPEN: usize = 1;
pub type Group = usize;

/// A layer of a view, in view-local logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerDef {
    pub rect: [f32; 4],
    /// Secondary content: starts fading in later in the morph.
    pub late: bool,
}

impl LayerDef {
    pub const fn new(x: f32, y: f32, w: f32, h: f32, late: bool) -> Self {
        LayerDef { rect: [x, y, w, h], late }
    }
}

struct Layer {
    visual: IDCompositionVisual3,
    surface: Option<IDCompositionSurface>,
    size: (u32, u32),
    scrolling: bool,
    /// Opacity the app asked for; a content morph scales it.
    base: f32,
    pos: (i32, i32),
    /// Content morph: the old picture blurring out underneath.
    ghost: Option<IDCompositionVisual3>,
    morph_start: Option<i64>,
    blur: Option<IDCompositionGaussianBlurEffect>,
    ghost_blur: Option<IDCompositionGaussianBlurEffect>,
}

/// How long a content morph (old → new) takes.
const MORPH_SECS: f64 = 0.42;
/// Peak blur of a content morph, logical px.
const MORPH_BLUR: f32 = 10.0;

pub(crate) fn blur_effect(dcomp: &IDCompositionDesktopDevice, slot: &mut Option<IDCompositionGaussianBlurEffect>, v: &IDCompositionVisual3, px: f32) -> Result<()> {
    unsafe {
        if px < 0.25 {
            if slot.take().is_some() {
                v.SetEffect(None)?;
            }
            return Ok(());
        }
        if slot.is_none() {
            let dev: IDCompositionDevice3 = dcomp.cast()?;
            let e = dev.CreateGaussianBlurEffect()?;
            e.SetBorderMode(D2D1_BORDER_MODE_SOFT)?;
            v.SetEffect(&e)?;
            *slot = Some(e);
        }
        slot.as_ref().unwrap().SetStandardDeviation2(px)
    }
}

struct Bars {
    root: IDCompositionVisual2,
    /// Resting offset in canvas pixels (bars_offset moves relative to it).
    base: (f32, f32),
    /// Per bar: the upper and lower pill (each slides behind a clip at the
    /// bar's centre line, so the rounded ends never get stretched).
    items: Vec<(IDCompositionVisual2, IDCompositionVisual2)>,
    _surface: IDCompositionSurface,
    key: (usize, [i32; 4], u32),
    /// Bar height and width, px.
    h: f32,
    bw: f32,
}

impl Bars {
    /// Offsets of the upper and lower pill for a level (0..1).
    fn offsets(&self, level: f32) -> (f32, f32) {
        let half = (level.clamp(0.15, 1.0) * self.h * 0.5).max(self.bw * 0.5);
        (self.h * 0.5 - half, half - self.h * 0.5)
    }
}

pub(crate) struct GroupVisuals {
    pub container: IDCompositionVisual3,
    layers: Vec<Layer>,
    bars: Option<Bars>,
}

impl GroupVisuals {
    pub fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        let container: IDCompositionVisual3 = unsafe { dcomp.CreateVisual()?.cast()? };
        Ok(GroupVisuals { container, layers: Vec::new(), bars: None })
    }

    pub fn invalidate(&mut self) {
        for l in &mut self.layers {
            l.size = (0, 0);
        }
        if let Some(b) = self.bars.take() {
            unsafe {
                let _ = self.container.RemoveVisual(&b.root);
            }
        }
    }
}

/// Hold-then-scroll loop: `base` for `hold` s, then moves by `delta` over `dur` s, repeat.
fn loop_anim(dcomp: &IDCompositionDesktopDevice, base: f32, delta: f32, hold: f64, dur: f64) -> Result<IDCompositionAnimation> {
    unsafe {
        let a = dcomp.CreateAnimation()?;
        if hold > 0.0 {
            a.AddCubic(0.0, base, 0.0, 0.0, 0.0)?;
        }
        a.AddCubic(hold.max(0.0), base, delta / dur as f32, 0.0, 0.0)?;
        a.AddRepeat(hold.max(0.0) + dur, hold.max(0.0) + dur)?;
        Ok(a)
    }
}

/// Endless linear loop of `delta` per `dur` s, starting `phase` s into a cycle.
fn loop_synced(dcomp: &IDCompositionDesktopDevice, base: f32, delta: f32, dur: f64, phase: f64) -> Result<IDCompositionAnimation> {
    unsafe {
        let a = dcomp.CreateAnimation()?;
        let slope = delta / dur as f32;
        let rest = (dur - phase).max(0.0);
        // Finish the current cycle, then repeat whole cycles from the start.
        if phase < 1e-3 || rest < 1e-3 {
            a.AddCubic(0.0, base, slope, 0.0, 0.0)?;
            a.AddRepeat(dur, dur)?;
        } else {
            a.AddCubic(0.0, base + slope * phase as f32, slope, 0.0, 0.0)?;
            a.AddCubic(rest, base, slope, 0.0, 0.0)?;
            a.AddRepeat(rest + dur, dur)?;
        }
        Ok(a)
    }
}

impl Renderer {
    fn layer(&mut self, g: Group, i: usize) -> Result<&mut Layer> {
        while self.groups[g].layers.len() <= i {
            let v = unsafe { self.dcomp.CreateVisual()? };
            let grp = &mut self.groups[g];
            unsafe {
                // (insertAbove = false, reference = None) means: on top of all siblings.
                grp.container.AddVisual(&v, false, None)?;
            }
            let visual: IDCompositionVisual3 = v.cast()?;
            unsafe { visual.SetOpacity2(0.0)? };
            grp.layers.push(Layer {
                visual,
                surface: None,
                size: (0, 0),
                scrolling: false,
                base: 0.0,
                pos: (0, 0),
                ghost: None,
                morph_start: None,
                blur: None,
                ghost_blur: None,
            });
        }
        Ok(&mut self.groups[g].layers[i])
    }

    /// Slides a whole group sideways (page transitions), in logical px.
    pub fn group_offset(&self, g: Group, dx: f32) -> Result<()> {
        unsafe { self.groups[g].container.SetOffsetX2((dx * self.scale).round()) }
    }

    pub fn group_opacity(&self, g: Group, a: f32) -> Result<()> {
        unsafe { self.groups[g].container.SetOpacity2(a.clamp(0.0, 1.0)) }
    }

    pub fn layer_opacity(&mut self, g: Group, i: usize, a: f32) -> Result<()> {
        let k = self.morph_k(g, i);
        match self.groups[g].layers.get_mut(i) {
            Some(l) => {
                l.base = a.clamp(0.0, 1.0);
                unsafe { l.visual.SetOpacity2(l.base * k.unwrap_or(1.0)) }
            }
            None => Ok(()),
        }
    }

    /// Eased progress (0..1) of a layer's content morph, if one is running.
    fn morph_k(&self, g: Group, i: usize) -> Option<f32> {
        let t0 = self.groups[g].layers.get(i)?.morph_start?;
        let k = (((crate::sys::qpc() - t0) as f64 / crate::sys::qpc_freq()) / MORPH_SECS).clamp(0.0, 1.0) as f32;
        Some(k * k * (3.0 - 2.0 * k))
    }

    /// Advances content morphs. Returns true while any is running.
    pub fn step_morphs(&mut self) -> Result<bool> {
        let mut active = false;
        let s = self.scale;
        for g in 0..self.groups.len() {
            for i in 0..self.groups[g].layers.len() {
                let Some(k) = self.morph_k(g, i) else { continue };
                let dcomp = self.dcomp.clone();
                let l = &mut self.groups[g].layers[i];
                let done = k >= 1.0;
                unsafe {
                    l.visual.SetOpacity2(l.base * k)?;
                    if let Some(gh) = &l.ghost {
                        // The old picture lingers a little longer, so the
                        // crossfade never dips dark in the middle.
                        gh.SetOpacity2(l.base * (1.0 - k * k))?;
                    }
                }
                let v = l.visual.clone();
                blur_effect(&dcomp, &mut l.blur, &v, if done { 0.0 } else { (1.0 - k) * MORPH_BLUR * s })?;
                if let Some(gh) = l.ghost.clone() {
                    blur_effect(&dcomp, &mut l.ghost_blur, &gh, if done { 0.0 } else { k * MORPH_BLUR * s })?;
                    if done {
                        unsafe { gh.SetContent(None)? };
                    }
                }
                if done {
                    l.morph_start = None;
                } else {
                    active = true;
                }
            }
        }
        Ok(active)
    }

    /// Starts a content morph on a layer about to be redrawn: its current
    /// picture moves to a ghost that blurs out, while the redraw blurs in.
    fn begin_morph(&mut self, g: Group, i: usize) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let container = self.groups[g].container.clone();
        let Some(l) = self.groups[g].layers.get_mut(i) else { return Ok(()) };
        // Only visible, settled, non-scrolling content morphs.
        let Some(old) = l.surface.take() else { return Ok(()) };
        if l.base < 0.05 || l.scrolling {
            l.surface = Some(old);
            return Ok(());
        }
        unsafe {
            if l.ghost.is_none() {
                let gv: IDCompositionVisual3 = dcomp.CreateVisual()?.cast()?;
                container.AddVisual(&gv, false, &l.visual)?;
                l.ghost = Some(gv);
            }
            let gh = l.ghost.as_ref().unwrap();
            gh.SetContent(&old)?;
            gh.SetOffsetX2(l.pos.0 as f32)?;
            gh.SetOffsetY2(l.pos.1 as f32)?;
            gh.SetOpacity2(l.base)?;
            l.visual.SetOpacity2(0.0)?;
        }
        l.size = (0, 0); // the redraw gets a fresh surface
        l.morph_start = Some(crate::sys::qpc());
        Ok(())
    }

    /// Releases layers `n..` of a group (a view with fewer layers took over).
    pub fn trim_layers(&mut self, g: Group, n: usize) {
        for l in self.groups[g].layers.iter_mut().skip(n) {
            if l.surface.take().is_some() {
                unsafe {
                    let _ = l.visual.SetContent(None);
                    let _ = l.visual.SetOpacity2(0.0);
                }
                l.size = (0, 0);
            }
        }
    }

    /// Converts a view origin (`ox` from the canvas centre line, `oy` from the
    /// top, logical px) plus a view-local rect into a pixel-snapped offset and
    /// the sub-pixel shift the drawing must apply to stay aligned.
    fn place(&self, ox: f32, oy: f32, rect: [f32; 4]) -> ((i32, i32), (f32, f32), (u32, u32)) {
        let s = self.scale;
        let vx = (self.canvas.0 / 2) as f32 + ox * s;
        let vy = oy * s;
        let x = (vx + rect[0] * s).floor() as i32;
        let y = (vy + rect[1] * s).floor() as i32;
        let w = ((vx + (rect[0] + rect[2]) * s).ceil() as i32 - x).max(1) as u32;
        let h = ((vy + (rect[1] + rect[3]) * s).ceil() as i32 - y).max(1) as u32;
        ((x, y), (vx - x as f32, vy - y as f32), (w, h))
    }

    /// Redraws layer `i` of group `g`. `f` draws in view-local logical pixels;
    /// only `def.rect` of it is kept.
    pub fn draw_layer(
        &mut self,
        g: Group,
        i: usize,
        origin: (f32, f32),
        def: LayerDef,
        morph: bool,
        f: impl FnOnce(&ID2D1DeviceContext, &Renderer) -> Result<()>,
    ) -> Result<()> {
        if morph {
            self.begin_morph(g, i)?;
        }
        let (pos, shift, px) = self.place(origin.0, origin.1, def.rect);
        let needs_surface = {
            let l = self.layer(g, i)?;
            l.size != px || l.surface.is_none()
        };
        if needs_surface {
            let surface = self.new_surface(px.0, px.1)?;
            let l = self.layer(g, i)?;
            unsafe { l.visual.SetContent(&surface)? };
            l.surface = Some(surface);
            l.size = px;
        }
        let l = self.layer(g, i)?;
        unsafe {
            if l.scrolling {
                l.visual.SetClip(None)?;
                l.scrolling = false;
            }
            l.visual.SetOffsetX2(pos.0 as f32)?;
            l.visual.SetOffsetY2(pos.1 as f32)?;
        }
        l.pos = pos;
        let surface = l.surface.clone().unwrap();
        let s = self.scale;
        paint(&surface, |dc, off| unsafe {
            dc.SetTransform(&matrix(s, s, off.x as f32 + shift.0, off.y as f32 + shift.1));
            dc.Clear(Some(&color::CLEAR));
            f(dc, self)
        })
    }

    /// Turns layer `i` (already drawn by `draw_layer`) into a marquee: a
    /// `visible_w`-wide window onto it that holds still for `hold` seconds,
    /// then scrolls left by `distance` logical px at `speed` px/s and wraps.
    /// The layer should contain its text twice, `distance` apart, so the wrap
    /// is seamless. DWM runs the loop; this process does nothing per frame.
    #[allow(clippy::too_many_arguments)]
    pub fn marquee(
        &mut self,
        g: Group,
        i: usize,
        origin: (f32, f32),
        def: LayerDef,
        visible_w: f32,
        distance: f32,
        hold: f64,
        speed: f32,
    ) -> Result<()> {
        let (pos, _, _) = self.place(origin.0, origin.1, def.rect);
        let dist = (distance * self.scale).round();
        let vis = (visible_w * self.scale).round();
        let dur = (distance / speed.max(1.0)) as f64;
        let dcomp = self.dcomp.clone();
        let l = self.layer(g, i)?;
        unsafe {
            let clip = dcomp.CreateRectangleClip()?;
            clip.SetTop2(-4096.0)?;
            clip.SetBottom2(4096.0)?;
            // Continuous loops (no hold) follow the clock, so redrawing the
            // layer resumes at the same phase instead of jumping back.
            let make = |base: f32, delta: f32| {
                if hold <= 0.0 {
                    let now = crate::sys::qpc() as f64 / crate::sys::qpc_freq();
                    loop_synced(&dcomp, base, delta, dur, now % dur)
                } else {
                    loop_anim(&dcomp, base, delta, hold, dur)
                }
            };
            // Clip is in the layer's own coordinates, so it moves right as the layer moves left.
            clip.SetLeft(&make(0.0, dist)?)?;
            clip.SetRight(&make(vis, dist)?)?;
            l.visual.SetClip(&clip)?;
            l.visual.SetOffsetX(&make(pos.0 as f32, -dist)?)?;
            l.scrolling = true;
        }
        Ok(())
    }
    /// Sets up `n` bars inside `rect` (view-local) for group `g`. Idempotent.
    pub fn bars(&mut self, g: Group, n: usize, origin: (f32, f32), rect: [f32; 4], tint: D2D1_COLOR_F) -> Result<()> {
        let s = self.scale;
        let (pos, _, px) = self.place(origin.0, origin.1, rect);
        let ckey = ((tint.r * 255.0) as u32) << 16 | ((tint.g * 255.0) as u32) << 8 | (tint.b * 255.0) as u32;
        let key = (n, [pos.0, pos.1, px.0 as i32, px.1 as i32], ckey);
        if self.groups[g].bars.as_ref().map(|b| b.key) == Some(key) {
            return Ok(());
        }
        self.clear_bars(g);
        let bw = (rect[2] / (n as f32 + (n as f32 - 1.0) * 0.8) * s).round().max(2.0);
        let gap = if n > 1 { (px.0 as f32 - bw * n as f32) / (n as f32 - 1.0) } else { 0.0 };
        let h = px.1 as f32;
        let surface = self.new_surface(bw as u32, px.1)?;
        let brush = &self.brush;
        paint(&surface, |dc, _| unsafe {
            dc.Clear(Some(&color::CLEAR));
            brush.SetColor(&tint);
            // paint() already applied the surface offset.
            let r = D2D_RECT_F { left: 0.0, top: 0.0, right: bw, bottom: h };
            dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: bw * 0.5, radiusY: bw * 0.5 }, brush);
            Ok(())
        })?;
        unsafe {
            let root = self.dcomp.CreateVisual()?;
            root.SetOffsetX2(pos.0 as f32)?;
            root.SetOffsetY2(pos.1 as f32)?;
            let mut items = Vec::with_capacity(n);
            for i in 0..n {
                let x = (i as f32 * (bw + gap)).round();
                // Upper half shows y in [0, h/2], lower half [h/2, h].
                let mut halves = Vec::with_capacity(2);
                for (top, bottom) in [(0.0, h * 0.5), (h * 0.5, h)] {
                    let clip = self.dcomp.CreateVisual()?;
                    clip.SetOffsetX2(x)?;
                    clip.SetClip2(&D2D_RECT_F { left: -1.0, top, right: bw + 1.0, bottom })?;
                    let pill = self.dcomp.CreateVisual()?;
                    pill.SetContent(&surface)?;
                    clip.AddVisual(&pill, false, None)?;
                    root.AddVisual(&clip, false, None)?;
                    halves.push(pill);
                }
                let lower = halves.pop().unwrap();
                let upper = halves.pop().unwrap();
                items.push((upper, lower));
            }
            self.groups[g].container.AddVisual(&root, false, None)?;
            let bars = Bars { root, base: (pos.0 as f32, pos.1 as f32), items, _surface: surface, key, h, bw };
            for (u, l) in &bars.items {
                let (a, b) = bars.offsets(0.25);
                u.SetOffsetY2(a)?;
                l.SetOffsetY2(b)?;
            }
            self.groups[g].bars = Some(bars);
        }
        Ok(())
    }

    pub fn bars_opacity(&self, g: Group, a: f32) -> Result<()> {
        if let Some(b) = &self.groups[g].bars {
            let v: IDCompositionVisual3 = b.root.cast()?;
            unsafe { v.SetOpacity2(a.clamp(0.0, 1.0))? };
        }
        Ok(())
    }

    /// Moves a group's bars away from their resting place by (`dx`, `dy`)
    /// logical px, e.g. so the player's bars travel from the capsule's.
    pub fn bars_offset(&self, g: Group, dx: f32, dy: f32) -> Result<()> {
        if let Some(b) = &self.groups[g].bars {
            unsafe {
                b.root.SetOffsetX2(b.base.0 + (dx * self.scale).round())?;
                b.root.SetOffsetY2(b.base.1 + (dy * self.scale).round())?;
            }
        }
        Ok(())
    }

    pub fn clear_bars(&mut self, g: Group) {
        if let Some(b) = self.groups[g].bars.take() {
            unsafe {
                let _ = self.groups[g].container.RemoveVisual(&b.root);
            }
        }
    }

    /// Sets bar heights (0..1) directly, e.g. from the audio meter.
    pub fn bar_levels(&self, g: Group, levels: &[f32]) -> Result<()> {
        if let Some(b) = &self.groups[g].bars {
            for ((u, l), &v) in b.items.iter().zip(levels) {
                let (a, c) = b.offsets(v);
                unsafe {
                    u.SetOffsetY2(a)?;
                    l.SetOffsetY2(c)?;
                }
            }
        }
        Ok(())
    }

    /// Loops a gentle "playing" animation on the bars. Runs entirely in DWM.
    pub fn bars_dance(&self, g: Group) -> Result<()> {
        // Keyframe heights and segment lengths per bar, chosen to never line up.
        const KEYS: [[f32; 4]; 4] = [
            [0.35, 0.95, 0.5, 0.8],
            [0.8, 0.4, 1.0, 0.45],
            [0.5, 0.85, 0.3, 0.7],
            [0.65, 0.3, 0.9, 0.55],
        ];
        const SEG: [f64; 4] = [0.29, 0.23, 0.31, 0.26];
        let Some(b) = &self.groups[g].bars else { return Ok(()) };
        for (i, (u, l)) in b.items.iter().enumerate() {
            let keys = KEYS[i % 4];
            let d = SEG[i % 4];
            // Each pill's offset is linear in the level, so the eased level
            // curve maps straight onto offset curves for the two halves.
            for (pill, upper) in [(u, true), (l, false)] {
                unsafe {
                    let a = self.dcomp.CreateAnimation()?;
                    for k in 0..4 {
                        // Ease-in-out cubic from keys[k] to keys[k+1].
                        let (o0, _) = b.offsets(keys[k]);
                        let (o1, _) = b.offsets(keys[(k + 1) % 4]);
                        let (from, to) = if upper { (o0, o1) } else { (-o0, -o1) };
                        let dv = to - from;
                        let df = d as f32;
                        a.AddCubic(k as f64 * d, from, 0.0, 3.0 * dv / (df * df), -2.0 * dv / (df * df * df))?;
                    }
                    a.AddRepeat(4.0 * d, 4.0 * d)?;
                    pill.SetOffsetY(&a)?;
                }
            }
        }
        Ok(())
    }
}
