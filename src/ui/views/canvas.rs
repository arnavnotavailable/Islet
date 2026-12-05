//! Custom Canvas view: renders declarative Direct2D primitives, gradients,
//! SVG paths, animations, and interactive buttons sent by connectors or loaded
//! from `%APPDATA%\Islet\connectors\default.json`.

use crate::features::connectors::scene::{eval_color, eval_num, Color, Fill, Node, Scene, TextAlign};
use crate::render::color;
use crate::render::shape;
use crate::render::text::{self, Style};
use crate::ui::*;
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Vector2;

pub enum ConnectorCmd {
    Button { connector_id: String, action_id: String, label: String },
}

pub struct CanvasView {
    default_scene: Scene,
    has_custom_default: bool,
    pub glass: bool,
    scenes: Vec<(u64, Scene)>,
    active: usize,
    hover_btn: Option<String>,
    press_btn: Option<String>,
    hover_switch: bool,
}

impl CanvasView {
    pub fn new(default_scene: Scene) -> Self {
        CanvasView {
            default_scene,
            has_custom_default: false,
            glass: false,
            scenes: Vec::new(),
            active: 0,
            hover_btn: None,
            press_btn: None,
            hover_switch: false,
        }
    }

    pub fn set_default(&mut self, scene: Scene, custom: bool) {
        self.default_scene = scene;
        self.has_custom_default = custom;
    }

    pub fn has_content(&self) -> bool {
        !self.scenes.is_empty() || self.has_custom_default
    }

    pub fn upsert(&mut self, client_id: u64, scene: Scene) -> bool {
        let old_size = self.size();
        if let Some(idx) = self.scenes.iter().position(|(_, s)| s.id == scene.id) {
            self.scenes[idx] = (client_id, scene);
            self.active = idx;
        } else {
            self.scenes.push((client_id, scene));
            self.active = self.scenes.len() - 1;
        }
        old_size != self.size()
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let old_size = self.size();
        let before = self.scenes.len();
        self.scenes.retain(|(_, s)| s.id != id);
        if self.active >= self.scenes.len() {
            self.active = self.scenes.len().saturating_sub(1);
        }
        before != self.scenes.len() || old_size != self.size()
    }

    pub fn remove_ephemeral_for(&mut self, client_id: u64) -> bool {
        let old_size = self.size();
        let before = self.scenes.len();
        self.scenes.retain(|(cid, s)| !(*cid == client_id && s.ephemeral));
        if self.active >= self.scenes.len() {
            self.active = self.scenes.len().saturating_sub(1);
        }
        before != self.scenes.len() || old_size != self.size()
    }

    pub fn current(&self) -> &Scene {
        self.scenes.get(self.active).map(|(_, s)| s).unwrap_or(&self.default_scene)
    }

    pub fn active_title(&self) -> &str {
        let t = self.current().title.as_str();
        if t.is_empty() { "Custom" } else { t }
    }

    fn switch_rect(&self) -> (f32, f32, f32, f32) {
        let (w, _) = self.size();
        (w - 104.0, 10.0, 92.0, 20.0)
    }

    fn hit_button(&self, x: f32, y: f32) -> Option<String> {
        let cur = self.current();
        let elapsed = cur.born.elapsed().as_secs_f32() * 1000.0;
        for n in cur.nodes.iter().rev() {
            if let Node::Button { id, x: bx, y: by, w, h, anims, .. } = n {
                let bx = eval_num(anims, "x", *bx, elapsed);
                let by = eval_num(anims, "y", *by, elapsed);
                let bw = eval_num(anims, "w", *w, elapsed);
                let bh = eval_num(anims, "h", *h, elapsed);
                if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
                    return Some(id.clone());
                }
            }
        }
        None
    }
}

fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn fill_is_opaque(fill: &Fill) -> bool {
    match fill {
        Fill::Solid(c) => c.a >= 0.85,
        Fill::Linear { stops, .. } => stops.iter().any(|(_, c)| c.a >= 0.85),
    }
}

fn make_brush(cx: &DrawCx, fill: &Fill, opacity: f32) -> Result<ID2D1Brush> {
    match fill {
        Fill::Solid(c) => {
            unsafe {
                cx.r.brush.SetColor(&c.with_alpha(opacity).to_d2d());
            }
            cx.r.brush.cast()
        }
        Fill::Linear { x1, y1, x2, y2, stops } => unsafe {
            let d2_stops: Vec<D2D1_GRADIENT_STOP> = stops
                .iter()
                .map(|(off, c)| D2D1_GRADIENT_STOP { position: *off, color: c.with_alpha(opacity).to_d2d() })
                .collect();
            let coll = cx.dc.CreateGradientStopCollection(
                &d2_stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(*x1, *y1), endPoint: v(*x2, *y2) };
            let g = cx.dc.CreateLinearGradientBrush(&props, None, &coll)?;
            g.cast()
        },
    }
}

fn notch_bg_path(factory: &ID2D1Factory1, w: f32, h: f32, rad: f32) -> Result<ID2D1PathGeometry> {
    let rad = rad.min(w * 0.5).min(h).max(0.0);
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        s.BeginFigure(v(0.0, 0.0), D2D1_FIGURE_BEGIN_FILLED);
        s.AddLine(v(w, 0.0));
        if rad > 0.5 {
            s.AddLine(v(w, h - rad));
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: v(w - rad, h),
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            s.AddLine(v(rad, h));
            s.AddArc(&D2D1_ARC_SEGMENT {
                point: v(0.0, h - rad),
                size: D2D_SIZE_F { width: rad, height: rad },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
        } else {
            s.AddLine(v(w, h));
            s.AddLine(v(0.0, h));
        }
        s.EndFigure(D2D1_FIGURE_END_CLOSED);
        s.Close()?;
        Ok(geo.into())
    }
}

fn draw_arc(cx: &DrawCx, center: Vector2, r: f32, start_deg: f32, sweep_deg: f32, width: f32, c: Color) -> Result<()> {
    let (px, py) = (center.X, center.Y);
    let b = &cx.r.brush;
    unsafe {
        b.SetColor(&c.to_d2d());
        if sweep_deg.abs() >= 359.9 {
            cx.dc.DrawEllipse(&D2D1_ELLIPSE { point: v(px, py), radiusX: r, radiusY: r }, b, width, None);
            return Ok(());
        }
        if sweep_deg.abs() < 0.2 {
            return Ok(());
        }
        let a0 = start_deg.to_radians();
        let a1 = (start_deg + sweep_deg).to_radians();
        let p0 = v(px + r * a0.sin(), py - r * a0.cos());
        let p1 = v(px + r * a1.sin(), py - r * a1.cos());
        let geo = cx.r.factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        s.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
        s.AddArc(&D2D1_ARC_SEGMENT {
            point: p1,
            size: D2D_SIZE_F { width: r, height: r },
            rotationAngle: 0.0,
            sweepDirection: if sweep_deg >= 0.0 {
                D2D1_SWEEP_DIRECTION_CLOCKWISE
            } else {
                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
            },
            arcSize: if sweep_deg.abs() > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
        });
        s.EndFigure(D2D1_FIGURE_END_OPEN);
        s.Close()?;
        cx.dc.DrawGeometry(&geo, b, width, &cx.r.stroke);
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum SvgTok {
    Cmd(char),
    Num(f32),
}

fn tokenize_svg(d: &str) -> Vec<SvgTok> {
    let mut out = Vec::new();
    let b = d.as_bytes();
    let mut i = 0;
    while i < b.len() && out.len() < 2048 {
        let c = b[i];
        if c.is_ascii_whitespace() || c == b',' {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() {
            out.push(SvgTok::Cmd(c as char));
            i += 1;
            continue;
        }
        let start = i;
        if matches!(b[i], b'+' | b'-') {
            i += 1;
        }
        let mut dot = false;
        while i < b.len() {
            let ch = b[i];
            if ch.is_ascii_digit() {
                i += 1;
            } else if ch == b'.' && !dot {
                dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i > start {
            if let Ok(s) = std::str::from_utf8(&b[start..i]) {
                if let Ok(n) = s.parse::<f32>() {
                    if n.is_finite() {
                        out.push(SvgTok::Num(n));
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

fn svg_geometry(factory: &ID2D1Factory1, d: &str, filled: bool) -> Result<ID2D1PathGeometry> {
    let toks = tokenize_svg(d);
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let s = geo.Open()?;
        let mut idx = 0usize;
        let mut cur = (0.0f32, 0.0f32);
        let mut start = (0.0f32, 0.0f32);
        let mut open = false;
        let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };

        let next_num = |idx: &mut usize| -> Option<f32> {
            match toks.get(*idx) {
                Some(SvgTok::Num(n)) => {
                    *idx += 1;
                    Some(*n)
                }
                _ => None,
            }
        };

        let mut active_cmd = ' ';
        while idx < toks.len() {
            if let Some(SvgTok::Cmd(ch)) = toks.get(idx) {
                active_cmd = *ch;
                idx += 1;
                if matches!(active_cmd, 'Z' | 'z') {
                    if open {
                        s.EndFigure(D2D1_FIGURE_END_CLOSED);
                        open = false;
                    }
                    cur = start;
                    continue;
                }
            }
            match active_cmd {
                'M' | 'm' => {
                    let (Some(x), Some(y)) = (next_num(&mut idx), next_num(&mut idx)) else { break };
                    let (nx, ny) = if active_cmd == 'm' { (cur.0 + x, cur.1 + y) } else { (x, y) };
                    if open {
                        s.EndFigure(D2D1_FIGURE_END_OPEN);
                    }
                    s.BeginFigure(v(nx, ny), begin);
                    open = true;
                    cur = (nx, ny);
                    start = cur;
                    active_cmd = if active_cmd == 'm' { 'l' } else { 'L' };
                }
                'L' | 'l' => {
                    let (Some(x), Some(y)) = (next_num(&mut idx), next_num(&mut idx)) else { break };
                    let (nx, ny) = if active_cmd == 'l' { (cur.0 + x, cur.1 + y) } else { (x, y) };
                    if !open {
                        s.BeginFigure(v(cur.0, cur.1), begin);
                        open = true;
                        start = cur;
                    }
                    s.AddLine(v(nx, ny));
                    cur = (nx, ny);
                }
                'H' | 'h' => {
                    let Some(x) = next_num(&mut idx) else { break };
                    let nx = if active_cmd == 'h' { cur.0 + x } else { x };
                    if open {
                        s.AddLine(v(nx, cur.1));
                    }
                    cur.0 = nx;
                }
                'V' | 'v' => {
                    let Some(y) = next_num(&mut idx) else { break };
                    let ny = if active_cmd == 'v' { cur.1 + y } else { y };
                    if open {
                        s.AddLine(v(cur.0, ny));
                    }
                    cur.1 = ny;
                }
                'C' | 'c' => {
                    let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                    ) else {
                        break;
                    };
                    let rel = active_cmd == 'c';
                    let (bx, by) = if rel { cur } else { (0.0, 0.0) };
                    if open {
                        s.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: v(bx + x1, by + y1),
                            point2: v(bx + x2, by + y2),
                            point3: v(bx + x, by + y),
                        });
                    }
                    cur = (bx + x, by + y);
                }
                'Q' | 'q' => {
                    let (Some(x1), Some(y1), Some(x), Some(y)) = (
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                        next_num(&mut idx),
                    ) else {
                        break;
                    };
                    let rel = active_cmd == 'q';
                    let (bx, by) = if rel { cur } else { (0.0, 0.0) };
                    if open {
                        s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: v(bx + x1, by + y1),
                            point2: v(bx + x, by + y),
                        });
                    }
                    cur = (bx + x, by + y);
                }
                _ => {
                    idx += 1;
                }
            }
        }
        if open {
            s.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        s.Close()?;
        Ok(geo.into())
    }
}

impl View for CanvasView {
    fn size(&self) -> (f32, f32) {
        let cur = self.current();
        (cur.width, cur.height)
    }

    fn layers(&self) -> Vec<LayerDef> {
        let (w, h) = self.size();
        vec![LayerDef::new(0.0, 0.0, w, h, false)]
    }

    fn draw(&mut self, cx: &mut DrawCx, _i: usize) -> Result<()> {
        let cur = self.current().clone();
        let elapsed = cur.born.elapsed().as_secs_f32() * 1000.0;
        let (w, h) = (cur.width, cur.height);
        let rad = shape::metrics(w, h).radius;

        if cur.background.is_some() || cur.border.is_some() {
            let bg_geo = notch_bg_path(&cx.r.factory, w, h, rad)?;
            if let Some(bg) = &cur.background {
                if !self.glass || !fill_is_opaque(bg) {
                    let brush = make_brush(cx, bg, 1.0)?;
                    unsafe { cx.dc.FillGeometry(&bg_geo, &brush, None) };
                }
            }
            if let Some((bc, bw)) = cur.border {
                unsafe {
                    cx.r.brush.SetColor(&bc.to_d2d());
                    cx.dc.DrawGeometry(&bg_geo, &cx.r.brush, bw, None);
                }
            }
        }

        for node in &cur.nodes {
            match node {
                Node::Rect { x, y, w: rw, h: rh, radius, fill, stroke, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let x = eval_num(anims, "x", *x, elapsed);
                    let y = eval_num(anims, "y", *y, elapsed);
                    let rw = eval_num(anims, "w", *rw, elapsed).max(0.0);
                    let rh = eval_num(anims, "h", *rh, elapsed).max(0.0);
                    let r = eval_num(anims, "radius", *radius, elapsed).max(0.0);
                    let rr = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + rw, bottom: y + rh }, radiusX: r, radiusY: r };
                    if let Some(f) = fill {
                        let fill = match f {
                            Fill::Solid(c) => Fill::Solid(eval_color(anims, "fill", *c, elapsed)),
                            other => other.clone(),
                        };
                        let full_backdrop = self.glass
                            && x <= 1.0
                            && y <= 1.0
                            && rw >= w - 2.0
                            && rh >= h - 2.0
                            && stroke.is_none()
                            && op >= 0.85
                            && fill_is_opaque(&fill);
                        if !full_backdrop {
                            let br = make_brush(cx, &fill, op)?;
                            unsafe { cx.dc.FillRoundedRectangle(&rr, &br) };
                        }
                    }
                    if let Some(sc) = stroke {
                        let sc = eval_color(anims, "stroke", *sc, elapsed).with_alpha(op);
                        let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.1);
                        unsafe {
                            cx.r.brush.SetColor(&sc.to_d2d());
                            cx.dc.DrawRoundedRectangle(&rr, &cx.r.brush, sw, None);
                        }
                    }
                }
                Node::Circle { cx: px, cy: py, r, fill, stroke, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let px = eval_num(anims, "cx", *px, elapsed);
                    let py = eval_num(anims, "cy", *py, elapsed);
                    let r = eval_num(anims, "r", *r, elapsed).max(0.0);
                    let el = D2D1_ELLIPSE { point: v(px, py), radiusX: r, radiusY: r };
                    if let Some(f) = fill {
                        let fill = match f {
                            Fill::Solid(c) => Fill::Solid(eval_color(anims, "fill", *c, elapsed)),
                            other => other.clone(),
                        };
                        let br = make_brush(cx, &fill, op)?;
                        unsafe { cx.dc.FillEllipse(&el, &br) };
                    }
                    if let Some(sc) = stroke {
                        let sc = eval_color(anims, "stroke", *sc, elapsed).with_alpha(op);
                        let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.1);
                        unsafe {
                            cx.r.brush.SetColor(&sc.to_d2d());
                            cx.dc.DrawEllipse(&el, &cx.r.brush, sw, None);
                        }
                    }
                }
                Node::Ellipse { cx: px, cy: py, rx, ry, fill, stroke, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let px = eval_num(anims, "cx", *px, elapsed);
                    let py = eval_num(anims, "cy", *py, elapsed);
                    let rx = eval_num(anims, "rx", *rx, elapsed).max(0.0);
                    let ry = eval_num(anims, "ry", *ry, elapsed).max(0.0);
                    let el = D2D1_ELLIPSE { point: v(px, py), radiusX: rx, radiusY: ry };
                    if let Some(f) = fill {
                        let fill = match f {
                            Fill::Solid(c) => Fill::Solid(eval_color(anims, "fill", *c, elapsed)),
                            other => other.clone(),
                        };
                        let br = make_brush(cx, &fill, op)?;
                        unsafe { cx.dc.FillEllipse(&el, &br) };
                    }
                    if let Some(sc) = stroke {
                        let sc = eval_color(anims, "stroke", *sc, elapsed).with_alpha(op);
                        let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.1);
                        unsafe {
                            cx.r.brush.SetColor(&sc.to_d2d());
                            cx.dc.DrawEllipse(&el, &cx.r.brush, sw, None);
                        }
                    }
                }
                Node::Line { x1, y1, x2, y2, stroke, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let x1 = eval_num(anims, "x1", *x1, elapsed);
                    let y1 = eval_num(anims, "y1", *y1, elapsed);
                    let x2 = eval_num(anims, "x2", *x2, elapsed);
                    let y2 = eval_num(anims, "y2", *y2, elapsed);
                    let sc = eval_color(anims, "stroke", *stroke, elapsed).with_alpha(op);
                    let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.1);
                    unsafe {
                        cx.r.brush.SetColor(&sc.to_d2d());
                        cx.dc.DrawLine(v(x1, y1), v(x2, y2), &cx.r.brush, sw, &cx.r.stroke);
                    }
                }
                Node::Arc { cx: px, cy: py, r, start_deg, sweep_deg, stroke, track, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let px = eval_num(anims, "cx", *px, elapsed);
                    let py = eval_num(anims, "cy", *py, elapsed);
                    let r = eval_num(anims, "r", *r, elapsed).max(1.0);
                    let sd = eval_num(anims, "start_deg", *start_deg, elapsed);
                    let sw_deg = if anims.iter().any(|a| a.prop == "value") {
                        eval_num(anims, "value", *sweep_deg / 360.0, elapsed).clamp(0.0, 1.0) * 360.0
                    } else {
                        eval_num(anims, "sweep_deg", *sweep_deg, elapsed)
                    };
                    let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.5);
                    if let Some(tr) = track {
                        unsafe {
                            cx.r.brush.SetColor(&tr.with_alpha(op).to_d2d());
                            cx.dc.DrawEllipse(&D2D1_ELLIPSE { point: v(px, py), radiusX: r, radiusY: r }, &cx.r.brush, sw, None);
                        }
                    }
                    let sc = eval_color(anims, "stroke", *stroke, elapsed).with_alpha(op);
                    draw_arc(cx, v(px, py), r, sd, sw_deg, sw, sc)?;
                }
                Node::Path { d, fill, stroke, stroke_width, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let geo = svg_geometry(&cx.r.factory, d, fill.is_some())?;
                    if let Some(f) = fill {
                        let fill = match f {
                            Fill::Solid(c) => Fill::Solid(eval_color(anims, "fill", *c, elapsed)),
                            other => other.clone(),
                        };
                        let br = make_brush(cx, &fill, op)?;
                        unsafe { cx.dc.FillGeometry(&geo, &br, None) };
                    }
                    if let Some(sc) = stroke {
                        let sc = eval_color(anims, "stroke", *sc, elapsed).with_alpha(op);
                        let sw = eval_num(anims, "stroke_width", *stroke_width, elapsed).max(0.1);
                        unsafe {
                            cx.r.brush.SetColor(&sc.to_d2d());
                            cx.dc.DrawGeometry(&geo, &cx.r.brush, sw, &cx.r.stroke);
                        }
                    }
                }
                Node::Text { x, y, w, text, style, align, color: col, opacity, trim, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let x = eval_num(anims, "x", *x, elapsed);
                    let y = eval_num(anims, "y", *y, elapsed);
                    let w = eval_num(anims, "w", *w, elapsed).max(10.0);
                    let c = eval_color(anims, "color", *col, elapsed).with_alpha(op);
                    let l = if *trim { cx.text.layout_trimmed(text, *style, w)? } else { cx.text.layout(text, *style, w)? };
                    unsafe {
                        let ta = match align {
                            TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                            TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                            TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                        };
                        let _ = l.SetTextAlignment(ta);
                        cx.r.brush.SetColor(&c.to_d2d());
                        cx.dc.DrawTextLayout(v(x, y), &l, &cx.r.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                }
                Node::Progress { x, y, w, h, value, fill, track, radius, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let x = eval_num(anims, "x", *x, elapsed);
                    let y = eval_num(anims, "y", *y, elapsed);
                    let w = eval_num(anims, "w", *w, elapsed).max(8.0);
                    let h = eval_num(anims, "h", *h, elapsed).max(2.0);
                    let val = eval_num(anims, "value", *value, elapsed).clamp(0.0, 1.0);
                    let r = radius.min(h * 0.5);
                    let tr_rect = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r };
                    unsafe {
                        cx.r.brush.SetColor(&track.with_alpha(op).to_d2d());
                        cx.dc.FillRoundedRectangle(&tr_rect, &cx.r.brush);
                    }
                    let fw = (w * val).max(0.0);
                    if fw > 0.5 {
                        let fill = match fill {
                            Fill::Solid(c) => Fill::Solid(eval_color(anims, "fill", *c, elapsed)),
                            other => other.clone(),
                        };
                        let br = make_brush(cx, &fill, op)?;
                        let f_rect = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + fw, bottom: y + h }, radiusX: r, radiusY: r };
                        unsafe { cx.dc.FillRoundedRectangle(&f_rect, &br) };
                    }
                }
                Node::Button { id, x, y, w, h, label, fill, hover_fill, text_color, radius, stroke, opacity, anims } => {
                    let op = eval_num(anims, "opacity", *opacity, elapsed).clamp(0.0, 1.0);
                    let x = eval_num(anims, "x", *x, elapsed);
                    let y = eval_num(anims, "y", *y, elapsed);
                    let w = eval_num(anims, "w", *w, elapsed).max(24.0);
                    let h = eval_num(anims, "h", *h, elapsed).max(18.0);
                    let hovered = self.hover_btn.as_deref() == Some(id.as_str());
                    let pressed = self.press_btn.as_deref() == Some(id.as_str());
                    let bg = if pressed {
                        hover_fill.unwrap_or_else(|| Color::lerp(*fill, Color::rgba(1.0, 1.0, 1.0, 1.0), 0.22))
                    } else if hovered {
                        hover_fill.unwrap_or_else(|| Color::lerp(*fill, Color::rgba(1.0, 1.0, 1.0, 1.0), 0.12))
                    } else {
                        *fill
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
                        radiusX: *radius,
                        radiusY: *radius,
                    };
                    unsafe {
                        cx.r.brush.SetColor(&bg.with_alpha(op).to_d2d());
                        cx.dc.FillRoundedRectangle(&rr, &cx.r.brush);
                        if let Some(sc) = stroke {
                            cx.r.brush.SetColor(&sc.with_alpha(op).to_d2d());
                            cx.dc.DrawRoundedRectangle(&rr, &cx.r.brush, 1.0, None);
                        }
                    }
                    let l = cx.text.layout_trimmed(label, Style::Label, (w - 16.0).max(8.0))?;
                    let lw = text::width(&l);
                    unsafe {
                        cx.r.brush.SetColor(&text_color.with_alpha(op).to_d2d());
                        cx.dc.DrawTextLayout(v(x + (w - lw) * 0.5, y + (h - 16.0) * 0.5), &l, &cx.r.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                    }
                }
            }
        }

        if self.scenes.len() > 1 {
            let (sx, sy, sw, sh) = self.switch_rect();
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: sx, top: sy, right: sx + sw, bottom: sy + sh },
                radiusX: sh * 0.5,
                radiusY: sh * 0.5,
            };
            unsafe {
                cx.r.brush.SetColor(&if self.hover_switch { color::with_alpha(color::TEXT, 0.18) } else { color::SURFACE });
                cx.dc.FillRoundedRectangle(&rr, &cx.r.brush);
                cx.r.brush.SetColor(&color::HAIRLINE);
                cx.dc.DrawRoundedRectangle(&rr, &cx.r.brush, 1.0, None);
            }
            let tag = format!("{} {}/{}", self.active_title(), self.active + 1, self.scenes.len());
            let l = cx.text.layout_trimmed(&tag, Style::Mono, sw - 12.0)?;
            let tw = text::width(&l);
            unsafe {
                cx.r.brush.SetColor(&color::TEXT_2);
                cx.dc.DrawTextLayout(v(sx + (sw - tw) * 0.5, sy + 2.5), &l, &cx.r.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Ok(())
    }

    fn mouse(&mut self, ev: Mouse, x: f32, y: f32) -> Resp {
        let mut r = Resp::default();
        let on_switch = self.scenes.len() > 1 && {
            let (sx, sy, sw, sh) = self.switch_rect();
            x >= sx && x <= sx + sw && y >= sy && y <= sy + sh
        };
        let hit = if on_switch { None } else { self.hit_button(x, y) };

        match ev {
            Mouse::Move => {
                if self.hover_btn != hit || self.hover_switch != on_switch {
                    self.hover_btn = hit.clone();
                    self.hover_switch = on_switch;
                    r.redraw = ALL;
                }
                r.hand = hit.is_some() || on_switch;
            }
            Mouse::Leave => {
                if self.hover_btn.is_some() || self.press_btn.is_some() || self.hover_switch {
                    self.hover_btn = None;
                    self.press_btn = None;
                    self.hover_switch = false;
                    r.redraw = ALL;
                }
            }
            Mouse::Down => {
                if on_switch {
                    r.handled = true;
                    r.hand = true;
                } else if let Some(id) = hit {
                    self.press_btn = Some(id);
                    r.handled = true;
                    r.hand = true;
                    r.redraw = ALL;
                }
            }
            Mouse::Up => {
                if on_switch && !self.scenes.is_empty() {
                    self.active = (self.active + 1) % self.scenes.len();
                    r.handled = true;
                    r.hand = true;
                    r.relayout = true;
                    r.redraw = ALL;
                } else if let Some(down) = self.press_btn.take() {
                    r.handled = true;
                    r.redraw = ALL;
                    if hit.as_deref() == Some(down.as_str()) {
                        r.hand = true;
                        let cur = self.current();
                        let cid = cur.id.clone();
                        let label = cur
                            .nodes
                            .iter()
                            .find_map(|n| match n {
                                Node::Button { id, label, .. } if id == &down => Some(label.clone()),
                                _ => None,
                            })
                            .unwrap_or_default();
                        r.action = Some(Action::Connector(ConnectorCmd::Button { connector_id: cid, action_id: down, label }));
                    }
                }
            }
            _ => {}
        }
        r
    }

    fn tick_ms(&self) -> Option<u32> {
        let cur = self.current();
        let elapsed = cur.born.elapsed().as_secs_f32() * 1000.0;
        cur.has_active_anims(elapsed).then_some(16)
    }

    fn tick(&mut self) -> Mask {
        if self.tick_ms().is_some() { ALL } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::connectors::scene::builtin_default_scene;

    #[test]
    fn svg_tokenizer_handles_compact_negative_coords() {
        let toks = tokenize_svg("M10-20L30.5,40.25h-5v12Z");
        assert_eq!(
            toks,
            vec![
                SvgTok::Cmd('M'),
                SvgTok::Num(10.0),
                SvgTok::Num(-20.0),
                SvgTok::Cmd('L'),
                SvgTok::Num(30.5),
                SvgTok::Num(40.25),
                SvgTok::Cmd('h'),
                SvgTok::Num(-5.0),
                SvgTok::Cmd('v'),
                SvgTok::Num(12.0),
                SvgTok::Cmd('Z'),
            ]
        );
    }

    #[test]
    fn scene_upsert_and_ephemeral_cleanup() {
        let mut v = CanvasView::new(builtin_default_scene());
        assert_eq!(v.size(), (420.0, 172.0));
        assert!(!v.has_content());
        let mut s = builtin_default_scene();
        s.id = "custom1".into();
        s.width = 520.0;
        s.ephemeral = true;
        assert!(v.upsert(7, s));
        assert!(v.has_content());
        assert_eq!(v.size(), (520.0, 172.0));
        assert!(v.remove_ephemeral_for(7));
        assert!(!v.has_content());
        assert_eq!(v.size(), (420.0, 172.0));

        v.set_default(builtin_default_scene(), true);
        assert!(v.has_content());
    }

    #[test]
    fn opaque_fill_detection_respects_translucent_tints() {
        assert!(fill_is_opaque(&Fill::Solid(Color::rgba(0.1, 0.1, 0.1, 1.0))));
        assert!(!fill_is_opaque(&Fill::Solid(Color::rgba(0.1, 0.1, 0.1, 0.3))));
        assert!(fill_is_opaque(&Fill::Linear {
            x1: 0.0,
            y1: 0.0,
            x2: 1.0,
            y2: 1.0,
            stops: vec![(0.0, Color::rgba(0.0, 0.0, 0.0, 0.2)), (1.0, Color::rgba(0.0, 0.0, 0.0, 0.95))],
        }));
    }
}
