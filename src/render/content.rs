//! Composition layers with continuity-safe directional optical Gaussian blur
//! crossfades and top-center scale transforms, detached cleanly at rest.

use super::{color, matrix, paint, Renderer};
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;

pub const G_COMPACT: usize = 0;
pub const G_OPEN: usize = 1;
pub type Group = usize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerDef {
    pub rect: [f32; 4],
    pub late: bool,
}

impl LayerDef {
    pub const fn new(x: f32, y: f32, w: f32, h: f32, late: bool) -> Self {
        LayerDef { rect: [x, y, w, h], late }
    }
}

/// Reusable DirectComposition Gaussian blur slot: allocates the COM effect once,
/// always configures `SetStandardDeviation2(px)` BEFORE `SetEffect(&e)`, and
/// detaches cleanly (`SetEffect(None)`) at rest so idle layers stay razor-sharp.
#[derive(Default)]
pub(crate) struct BlurSlot {
    effect: Option<IDCompositionGaussianBlurEffect>,
    attached: bool,
    last_px: f32,
}

impl BlurSlot {
    pub fn apply(
        &mut self,
        dcomp: &IDCompositionDesktopDevice,
        v: &IDCompositionVisual3,
        px: f32,
    ) -> Result<()> {
        let px = px.max(0.0);
        unsafe {
            if px < 0.20 {
                if self.attached {
                    v.SetEffect(None)?;
                    self.attached = false;
                    self.last_px = 0.0;
                }
                return Ok(());
            }
            if self.effect.is_none() {
                let dev: IDCompositionDevice3 = dcomp.cast()?;
                let e = dev.CreateGaussianBlurEffect()?;
                e.SetBorderMode(D2D1_BORDER_MODE_SOFT)?;
                self.effect = Some(e);
            }
            let e = self.effect.as_ref().unwrap();
            if !self.attached || (px - self.last_px).abs() >= 0.05 {
                e.SetStandardDeviation2(px)?;
                self.last_px = px;
            }
            if !self.attached {
                v.SetEffect(e)?;
                self.attached = true;
            }
            Ok(())
        }
    }
}

struct Layer {
    visual: IDCompositionVisual3,
    surface: Option<IDCompositionSurface>,
    size: (u32, u32),
    base: f32,
    cur_opacity: f32,
    pos: (i32, i32),
    ghost: Option<IDCompositionVisual3>,
    ghost_pos: (i32, i32),
    ghost_base: f32,
    morph_start: Option<i64>,
    morph_dir: f32,
    blur: BlurSlot,
    ghost_blur: BlurSlot,
}

/// Optical morph timing & calibrated blur radii:
/// Kept in the Apple Dynamic Island optical sweet spot (`6.5..8.0` logical px)
/// so thin dark-mode UI melts into luminous frosted clouds and NEVER dilutes
/// into a black void.
const MORPH_SECS: f64 = 0.34;
const MORPH_BLUR_DIR: f32 = 7.2;
const MORPH_BLUR_INPLACE: f32 = 8.0;
const MORPH_SLIDE: f32 = 14.0;

pub(crate) struct GroupVisuals {
    pub container: IDCompositionVisual3,
    layers: Vec<Layer>,
    group_blur: f32,
    last_xform: Option<(i32, i32, i32)>,
}

impl GroupVisuals {
    pub fn new(dcomp: &IDCompositionDesktopDevice) -> Result<Self> {
        let container: IDCompositionVisual3 = unsafe { dcomp.CreateVisual()?.cast()? };
        Ok(GroupVisuals { container, layers: Vec::new(), group_blur: 0.0, last_xform: None })
    }

    pub fn invalidate(&mut self) {
        for l in &mut self.layers {
            l.size = (0, 0);
        }
        self.last_xform = None;
    }
}

/// Evaluates overlapping, zero-black-valley crossfade + optical blur for a morph
/// at raw progress `u` (`0.14..=1.0`). Returns `(in_alpha, in_blur_log, out_alpha, out_blur_log, in_dx_log, out_dx_log)`.
fn morph_curve(
    u: f32,
    dir: f32,
    in_base: f32,
    out_base: f32,
    group_blur: f32,
) -> (f32, f32, f32, f32, f32, f32) {
    if u >= 0.998 {
        return (in_base, group_blur, 0.0, 0.0, 0.0, 0.0);
    }
    let in_place = dir.abs() < 0.01;
    let peak = if in_place { MORPH_BLUR_INPLACE } else { MORPH_BLUR_DIR };
    let sm = crate::render::anim::smoothstep;

    // Overlapping smoothstep envelopes: combined luminance stays >= 1.00 across
    // the entire midpoint so content NEVER dips dark or blanks out to black!
    let out_fade = 1.0 - sm(0.08, 0.78, u);
    let in_fade = sm(0.04, 0.72, u);
    let oa = out_base * out_fade;
    let ia = in_base * in_fade;

    let ob = if oa <= 0.005 {
        0.0
    } else {
        (sm(0.0, 0.85, u) * peak).max(group_blur)
    };
    let ib = if ia <= 0.005 {
        0.0
    } else {
        ((1.0 - sm(0.0, 0.96, u)).powf(1.25) * peak).max(group_blur)
    };

    if in_place {
        (ia, ib, oa, ob, 0.0, 0.0)
    } else {
        let slide_in = 1.0 - sm(0.0, 0.92, u);
        let slide_out = sm(0.0, 0.82, u);
        (ia, ib, oa, ob, slide_in * MORPH_SLIDE * dir, -slide_out * (MORPH_SLIDE * 0.65) * dir)
    }
}

impl Renderer {
    pub fn morphing(&self) -> bool {
        self.groups.iter().any(|g| g.layers.iter().any(|l| l.morph_start.is_some()))
    }

    /// Returns `(in_alpha, in_blur_logical, in_dx_logical)` if layer `(g, i)` is
    /// currently morphing, allowing sibling visuals like the Hero album art to
    /// travel in lockstep with tab transitions.
    pub fn layer_morph_state(&self, g: Group, i: usize) -> Option<(f32, f32, f32)> {
        let u = self.morph_raw(g, i)?;
        let l = self.groups[g].layers.get(i)?;
        let gb = self.groups[g].group_blur;
        let (ia, ib, _, _, idx, _) = morph_curve(u, l.morph_dir, l.base, l.ghost_base, gb);
        Some((ia, ib, idx))
    }

    /// Returns `(out_alpha, out_blur_logical, out_dx_logical)` for the outgoing
    /// ghost of layer `(g, i)` while morphing (used to smoothly exit Hero art when
    /// switching away from the Music tab).
    pub fn layer_morph_out_state(&self, g: Group, i: usize) -> Option<(f32, f32, f32)> {
        let u = self.morph_raw(g, i)?;
        let l = self.groups[g].layers.get(i)?;
        let gb = self.groups[g].group_blur;
        let (_, _, oa, ob, _, odx) = morph_curve(u, l.morph_dir, l.base, l.ghost_base, gb);
        (oa > 0.005).then_some((oa, ob, odx))
    }

    /// Immediately clears all active morph ghosts in `g` (e.g. after collapse or Bulk resize)
    /// so stale pages can never flash on re-open.
    pub fn clear_morphs(&mut self, g: Group) {
        let dcomp = self.dcomp.clone();
        for l in &mut self.groups[g].layers {
            l.morph_start = None;
            let v = l.visual.clone();
            let _ = l.blur.apply(&dcomp, &v, 0.0);
            unsafe {
                let _ = l.visual.SetOffsetX2(l.pos.0 as f32);
                let _ = l.visual.SetOpacity2(l.base);
            }
            l.cur_opacity = l.base;
            if let Some(gh) = l.ghost.clone() {
                let _ = l.ghost_blur.apply(&dcomp, &gh, 0.0);
                unsafe {
                    let _ = gh.SetOpacity2(0.0);
                    let _ = gh.SetContent(None);
                }
            }
        }
    }

    fn layer(&mut self, g: Group, i: usize) -> Result<&mut Layer> {
        while self.groups[g].layers.len() <= i {
            let v = unsafe { self.dcomp.CreateVisual()? };
            let grp = &mut self.groups[g];
            unsafe {
                grp.container.AddVisual(&v, false, None)?;
            }
            let visual: IDCompositionVisual3 = v.cast()?;
            unsafe { visual.SetOpacity2(0.0)? };
            grp.layers.push(Layer {
                visual,
                surface: None,
                size: (0, 0),
                base: 0.0,
                cur_opacity: 0.0,
                pos: (0, 0),
                ghost: None,
                ghost_pos: (0, 0),
                ghost_base: 0.0,
                morph_start: None,
                morph_dir: 0.0,
                blur: BlurSlot::default(),
                ghost_blur: BlurSlot::default(),
            });
        }
        Ok(&mut self.groups[g].layers[i])
    }

    /// Sets top-center scaled + translated transform on a content group.
    pub fn group_transform(&mut self, g: Group, dx: f32, dy: f32, scale: f32) -> Result<()> {
        let s = scale.clamp(0.5, 1.2);
        let key = ((dx * 20.0).round() as i32, (dy * 20.0).round() as i32, (s * 2000.0).round() as i32);
        if self.groups[g].last_xform == Some(key) {
            return Ok(());
        }
        self.groups[g].last_xform = Some(key);
        let cx = self.canvas.0 as f32 * 0.5;
        let tx = cx * (1.0 - s) + dx * self.scale;
        let ty = dy * self.scale;
        let v2: &IDCompositionVisual2 = &self.groups[g].container;
        unsafe { v2.SetTransform2(&matrix(s, s, tx, ty)) }
    }

    pub fn group_opacity(&self, g: Group, a: f32) -> Result<()> {
        unsafe { self.groups[g].container.SetOpacity2(a.clamp(0.0, 1.0)) }
    }

    pub fn layer_opacity(&mut self, g: Group, i: usize, a: f32) -> Result<()> {
        let raw = self.morph_raw(g, i);
        let gb = self.groups[g].group_blur;
        match self.groups[g].layers.get_mut(i) {
            Some(l) => {
                l.base = a.clamp(0.0, 1.0);
                let eff = match raw {
                    Some(u) => morph_curve(u, l.morph_dir, l.base, l.ghost_base, gb).0,
                    None => l.base,
                };
                l.cur_opacity = eff;
                unsafe { l.visual.SetOpacity2(eff) }
            }
            None => Ok(()),
        }
    }

    /// Returns raw normalized progress `0.12..=1.0` for an active morph.
    /// Starting at `0.12` engages soft motion immediately on frame 0 without
    /// flashing a frozen sharp frame of the outgoing view.
    fn morph_raw(&self, g: Group, i: usize) -> Option<f32> {
        let t0 = self.groups[g].layers.get(i)?.morph_start?;
        let elapsed = ((crate::sys::qpc() - t0) as f64 / crate::sys::qpc_freq()).max(0.0);
        let raw = ((elapsed / MORPH_SECS) * 0.88 + 0.12).clamp(0.12, 1.0) as f32;
        Some(raw)
    }

    /// Applies a group-wide Gaussian blur directly onto every LEAF `SetContent`
    /// visual inside group `g`.
    pub fn set_group_blur(&mut self, g: Group, sigma: f32) -> Result<()> {
        let sigma = sigma.max(0.0);
        self.groups[g].group_blur = sigma;
        let dcomp = self.dcomp.clone();
        let px = sigma * self.scale;
        for l in &mut self.groups[g].layers {
            if l.morph_start.is_some() {
                continue; // `step_morphs` combines `group_blur` with active morph blur
            }
            let v = l.visual.clone();
            if l.surface.is_some() {
                l.blur.apply(&dcomp, &v, px)?;
            } else {
                l.blur.apply(&dcomp, &v, 0.0)?;
            }
        }
        Ok(())
    }

    pub fn step_morphs(&mut self) -> Result<bool> {
        let mut active = false;
        let s = self.scale;
        for g in 0..self.groups.len() {
            let gb = self.groups[g].group_blur;
            for i in 0..self.groups[g].layers.len() {
                let Some(raw) = self.morph_raw(g, i) else { continue };
                let dcomp = self.dcomp.clone();
                let l = &mut self.groups[g].layers[i];
                let done = raw >= 0.998;
                let (in_alpha, in_blur_log, out_alpha, out_blur_log, in_dx_log, out_dx_log) =
                    morph_curve(raw, l.morph_dir, l.base, l.ghost_base, gb);

                l.cur_opacity = in_alpha;
                unsafe {
                    l.visual.SetOpacity2(in_alpha)?;
                    l.visual.SetOffsetX2(l.pos.0 as f32 + in_dx_log * s)?;
                    if let Some(gh) = &l.ghost {
                        gh.SetOpacity2(out_alpha)?;
                        gh.SetOffsetX2(l.ghost_pos.0 as f32 + out_dx_log * s)?;
                    }
                }
                let v = l.visual.clone();
                l.blur.apply(&dcomp, &v, if l.surface.is_some() { in_blur_log * s } else { 0.0 })?;
                if let Some(gh) = l.ghost.clone() {
                    l.ghost_blur.apply(&dcomp, &gh, out_blur_log * s)?;
                    if done || out_alpha <= 0.005 {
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

    fn begin_morph(&mut self, g: Group, i: usize, dir: f32) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let container = self.groups[g].container.clone();
        let _ = self.layer(g, i)?;
        let l = &mut self.groups[g].layers[i];
        let old = l.surface.take();
        let start_alpha = l.cur_opacity.min(l.base);
        if old.is_none() || start_alpha < 0.08 {
            if let Some(surf) = old {
                l.surface = Some(surf);
            }
            l.ghost_base = 0.0;
            if let Some(gh) = l.ghost.clone() {
                let _ = l.ghost_blur.apply(&dcomp, &gh, 0.0);
                unsafe {
                    let _ = gh.SetOpacity2(0.0);
                    let _ = gh.SetContent(None);
                }
            }
            l.morph_dir = dir;
            l.morph_start = Some(crate::sys::qpc());
            return Ok(());
        }
        let old = old.unwrap();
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
            gh.SetOpacity2(start_alpha)?;
        }
        l.ghost_pos = l.pos;
        l.ghost_base = start_alpha;
        l.size = (0, 0);
        l.morph_dir = dir;
        l.morph_start = Some(crate::sys::qpc());
        Ok(())
    }

    /// Smoothly morph-blurs an outgoing secondary layer (e.g. sub-header,
    /// visualizer, or Lock emblem) into transparency instead of hard-vanishing.
    pub fn morph_out_layer(&mut self, g: Group, i: usize, dir: f32) -> Result<()> {
        let dcomp = self.dcomp.clone();
        let container = self.groups[g].container.clone();
        let Some(l) = self.groups[g].layers.get_mut(i) else { return Ok(()) };
        let Some(old) = l.surface.take() else {
            l.base = 0.0;
            l.cur_opacity = 0.0;
            return Ok(());
        };
        let start_alpha = l.cur_opacity.min(l.base);
        l.size = (0, 0);
        l.base = 0.0;
        l.cur_opacity = 0.0;
        let v = l.visual.clone();
        let _ = l.blur.apply(&dcomp, &v, 0.0);
        unsafe {
            let _ = l.visual.SetContent(None);
            let _ = l.visual.SetOpacity2(0.0);
        }
        if start_alpha < 0.05 {
            l.morph_start = None;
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
            gh.SetOpacity2(start_alpha)?;
        }
        l.ghost_pos = l.pos;
        l.ghost_base = start_alpha;
        l.morph_dir = dir;
        l.morph_start = Some(crate::sys::qpc());
        Ok(())
    }

    /// Clears a single layer and any active ghost/blur on it without trimming higher indices.
    pub fn clear_layer(&mut self, g: Group, i: usize) {
        let dcomp = self.dcomp.clone();
        let Some(l) = self.groups[g].layers.get_mut(i) else { return };
        l.morph_start = None;
        let v = l.visual.clone();
        let _ = l.blur.apply(&dcomp, &v, 0.0);
        if l.surface.take().is_some() {
            unsafe {
                let _ = l.visual.SetContent(None);
                let _ = l.visual.SetOpacity2(0.0);
            }
            l.size = (0, 0);
        }
        l.base = 0.0;
        l.cur_opacity = 0.0;
        if let Some(gh) = l.ghost.clone() {
            let _ = l.ghost_blur.apply(&dcomp, &gh, 0.0);
            unsafe {
                let _ = gh.SetOpacity2(0.0);
                let _ = gh.SetContent(None);
            }
        }
    }

    pub fn trim_layers(&mut self, g: Group, n: usize) {
        let dcomp = self.dcomp.clone();
        for l in self.groups[g].layers.iter_mut().skip(n) {
            l.morph_start = None;
            let v = l.visual.clone();
            let _ = l.blur.apply(&dcomp, &v, 0.0);
            if l.surface.take().is_some() {
                unsafe {
                    let _ = l.visual.SetContent(None);
                    let _ = l.visual.SetOpacity2(0.0);
                }
                l.size = (0, 0);
                l.cur_opacity = 0.0;
            }
            if let Some(gh) = l.ghost.clone() {
                let _ = l.ghost_blur.apply(&dcomp, &gh, 0.0);
                unsafe {
                    let _ = gh.SetOpacity2(0.0);
                    let _ = gh.SetContent(None);
                }
            }
        }
    }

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

    pub fn draw_layer(
        &mut self,
        g: Group,
        i: usize,
        origin: (f32, f32),
        def: LayerDef,
        morph_dir: Option<f32>,
        f: impl FnOnce(&ID2D1DeviceContext, &Renderer) -> Result<()>,
    ) -> Result<()> {
        if let Some(dir) = morph_dir {
            self.begin_morph(g, i, dir)?;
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
        let mid_morph = l.morph_start.is_some();
        unsafe {
            if !mid_morph {
                l.visual.SetOffsetX2(pos.0 as f32)?;
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morph_crossfade_never_dips_to_black_valley() {
        for step in 12..=100 {
            let u = step as f32 / 100.0;
            let (ia, ib, oa, ob, _, _) = morph_curve(u, 1.0, 1.0, 1.0, 0.0);
            assert!(
                ia + oa >= 0.95,
                "luminance dip at u={u:.2}: in={ia:.3} out={oa:.3} sum={:.3}",
                ia + oa
            );
            assert!(ib <= MORPH_BLUR_DIR + 0.01 && ob <= MORPH_BLUR_DIR + 0.01);
        }
    }
}
