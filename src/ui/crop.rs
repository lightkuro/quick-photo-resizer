//! The crop editor: a selection frame with fixed shapes, free rotation and
//! optional empty space, plus tabs for the output size and presets.

use super::theme::{self, Palette};
use super::thumbs::to_color_image;
use super::widgets::{self, Btn, Icon, TileGlyph};
use crate::core::config::{Config, PadColor, ResizeMode};
use crate::core::pipeline::{self, CropRect, Edit, Op};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, Ui};
use image::DynamicImage;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

const PREVIEW_SIZE: u32 = 2048;
/// Most shape tiles shown before the rest move into a "more" list.
const MAX_TILES: usize = 12;
const TILES_PER_ROW: usize = 4;

/// A rectangle in canvas coordinates (the photo after rotation), in real pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    fn centre(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn around(centre: (f64, f64), w: f64, h: f64) -> Self {
        Self { x: centre.0 - w / 2.0, y: centre.1 - h / 2.0, w, h }
    }

    fn lerp(&self, to: &Area, t: f64) -> Area {
        let l = |a: f64, b: f64| a + (b - a) * t;
        Area { x: l(self.x, to.x), y: l(self.y, to.y), w: l(self.w, to.w), h: l(self.h, to.h) }
    }
}

/// Where the photo sits and what a selection is allowed to cover. Kept apart
/// from the widget so the rules can be tested on their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Photo size after quarter turns and flips.
    pub photo: (f64, f64),
    /// Free rotation in degrees, clockwise.
    pub angle: f64,
    /// Whether the selection may reach past the photo.
    pub allow_empty: bool,
}

impl Frame {
    /// Size of the canvas: the bounding box of the rotated photo.
    pub fn canvas(&self) -> (f64, f64) {
        if self.angle.abs() < 0.01 {
            return self.photo;
        }
        let (w, h) = pipeline::rotated_size(self.photo.0 as u32, self.photo.1 as u32, self.angle as f32);
        (w as f64, h as f64)
    }

    /// How far past the canvas a selection may go when empty space is allowed.
    fn margin(&self) -> f64 {
        let (cw, ch) = self.canvas();
        cw.max(ch)
    }

    /// Whether a canvas point lies on the photo itself.
    fn on_photo(&self, x: f64, y: f64) -> bool {
        let (cw, ch) = self.canvas();
        let (cx, cy) = (x - cw / 2.0, y - ch / 2.0);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let u = cx * cos + cy * sin;
        let v = -cx * sin + cy * cos;
        // On a tilted photo stay a pixel inside the slanted edges, so rounding
        // the selection to whole pixels never lets a sliver of background in.
        let inset = if self.angle.abs() < 0.01 { 0.0 } else { 1.0 };
        u.abs() <= self.photo.0 / 2.0 - inset + 1e-6 && v.abs() <= self.photo.1 / 2.0 - inset + 1e-6
    }

    /// Whether all of `a` is covered by the photo.
    pub fn covered(&self, a: &Area) -> bool {
        [(a.x, a.y), (a.x + a.w, a.y), (a.x, a.y + a.h), (a.x + a.w, a.y + a.h)]
            .iter()
            .all(|(x, y)| self.on_photo(*x, *y))
    }

    /// Whether `a` is a selection the user may have.
    pub fn allows(&self, a: &Area) -> bool {
        if a.w < 1.0 || a.h < 1.0 {
            return false;
        }
        if !self.allow_empty {
            return self.covered(a);
        }
        let (cw, ch) = self.canvas();
        let m = self.margin();
        a.x >= -m && a.y >= -m && a.x + a.w <= cw + m && a.y + a.h <= ch + m
    }

    /// The outer limits a drag is computed against before the finer rules apply.
    fn limits(&self) -> (f64, f64, f64, f64) {
        let (cw, ch) = self.canvas();
        let m = if self.allow_empty { self.margin() } else { 0.0 };
        (-m, -m, cw + m, ch + m)
    }

    /// The closest allowed selection to `wanted`, moving from `valid` towards it.
    /// The set of allowed selections is convex, so a straight search is exact.
    pub fn towards(&self, valid: &Area, wanted: &Area) -> Area {
        if self.allows(wanted) {
            return *wanted;
        }
        if !self.allows(valid) {
            return *valid;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if self.allows(&valid.lerp(wanted, mid)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        valid.lerp(wanted, lo)
    }

    /// Largest selection with proportions `ratio` that the photo fully covers,
    /// centred on `centre` (or on the photo if `centre` is off it).
    pub fn largest(&self, ratio: f64, centre: (f64, f64)) -> Area {
        let (cw, ch) = self.canvas();
        let centre = if self.on_photo(centre.0, centre.1) { centre } else { (cw / 2.0, ch / 2.0) };
        let (mut lo, mut hi) = (0.0, cw.max(ch) * 2.0);
        for _ in 0..40 {
            let mid = (lo + hi) / 2.0;
            if self.covered(&Area::around(centre, mid, mid / ratio)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Area::around(centre, lo.max(1.0), (lo / ratio).max(1.0))
    }

    /// Smallest selection with proportions `ratio` that shows the whole photo.
    pub fn whole(&self, ratio: f64) -> Area {
        let (cw, ch) = self.canvas();
        let w = cw.max(ch * ratio);
        Area::around((cw / 2.0, ch / 2.0), w, w / ratio)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shape {
    Free,
    Original,
    Fixed(u32, u32),
}

/// Which edges a drag moves: -1 = left/top, 1 = right/bottom, 0 = neither.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Grip {
    Move,
    Edge(i8, i8),
}

struct Drag {
    grip: Grip,
    start: Area,
    origin: (f64, f64),
    /// The visible region is frozen while dragging so the picture doesn't zoom under the pointer.
    view: Area,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Crop,
    Scale,
    Presets,
}

pub enum Event {
    Cancel,
    Done(Edit),
    /// Leave the quick-crop flow and show the full window.
    MoreOptions(Edit),
    /// Keep this photo's changes and open the previous (-1) or next (+1) one.
    Step(Edit, isize),
}

/// What the editor needs from the window around it.
pub trait Host {
    fn config(&self) -> &Config;
    /// Draw the shared output-size controls.
    fn size_tab(&mut self, ui: &mut Ui);
    /// Draw the preset list. Returns true when a preset was picked.
    fn presets_tab(&mut self, ui: &mut Ui) -> bool;
}

/// Facts about the current session that change how the editor presents itself.
pub struct Scene<'a> {
    /// Opened straight from File Explorer for a single photo.
    pub quick: bool,
    pub busy: bool,
    pub destination: &'a str,
    /// Position in the batch as (index, total).
    pub position: (usize, usize),
}

type Preview = Result<(DynamicImage, (u32, u32)), String>;

pub struct CropEditor {
    pub item_id: u64,
    pub name: String,
    ops: Vec<Op>,
    angle: f32,
    /// Photo size with orientation applied, before `ops`.
    natural: Option<(u32, u32)>,
    area: Area,
    initial_crop: Option<CropRect>,
    base: Option<DynamicImage>,
    texture: Option<egui::TextureHandle>,
    rx: Receiver<Preview>,
    error: Option<String>,
    shape: Shape,
    shape_key: String,
    /// The proportions the output size had when the "Size" shape last followed it.
    followed: Option<(u32, u32)>,
    allow_empty: bool,
    drag: Option<Drag>,
    tab: Tab,
    straighten: bool,
    reveal_angle: bool,
    /// Set each frame from the scene, for the right-click menu.
    multi: bool,
    done_label: &'static str,
    /// Choices made in the right-click menu, picked up at the end of the frame.
    menu_step: Option<isize>,
    /// `Some(true)` confirms, `Some(false)` cancels.
    menu_event: Option<bool>,
}

/// Key of the shape tile that follows the output size.
const FOLLOW: &str = "size";

const BUILT_IN: &[(&str, Shape)] = &[
    ("Free", Shape::Free),
    ("Original", Shape::Original),
    ("1:1", Shape::Fixed(1, 1)),
    ("4:3", Shape::Fixed(4, 3)),
    ("3:2", Shape::Fixed(3, 2)),
    ("16:9", Shape::Fixed(16, 9)),
];

fn reduce(w: u32, h: u32) -> (u32, u32) {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a.max(1) } else { gcd(b, a % b) }
    }
    let g = gcd(w, h);
    (w / g, h / g)
}

/// The proportions the output size forces, if it crops to a shape.
fn size_shape(cfg: &Config) -> Option<(u32, u32)> {
    let (spec, _) = cfg.active_spec();
    match spec.mode {
        ResizeMode::Fill | ResizeMode::Ratio if spec.is_valid() => Some(reduce(spec.width, spec.height)),
        _ => None,
    }
}

struct Tile {
    key: String,
    label: String,
    glyph: TileGlyph,
    shape: Shape,
    hint: String,
}

impl CropEditor {
    pub fn open(ctx: &egui::Context, item_id: u64, path: PathBuf, name: String, edit: &Edit, cfg: &Config) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = pipeline::load(&path)
                .map(|loaded| {
                    let natural = (loaded.image.width(), loaded.image.height());
                    (pipeline::thumbnail(&loaded.image, PREVIEW_SIZE), natural)
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        // A photo that hasn't been cropped yet starts in the shape the output size needs.
        let follow = edit.crop.is_none().then(|| size_shape(cfg)).flatten();
        Self {
            item_id,
            name,
            ops: edit.ops.clone(),
            angle: edit.angle,
            natural: None,
            area: Area { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
            initial_crop: edit.crop,
            base: None,
            texture: None,
            rx,
            error: None,
            shape: follow.map(|(w, h)| Shape::Fixed(w, h)).unwrap_or(Shape::Free),
            shape_key: if follow.is_some() { FOLLOW.into() } else { "Free".into() },
            followed: follow,
            allow_empty: false,
            drag: None,
            tab: Tab::Crop,
            straighten: edit.has_angle(),
            reveal_angle: false,
            multi: false,
            done_label: "Done",
            menu_step: None,
            menu_event: None,
        }
    }

    fn frame(&self) -> Frame {
        let (w, h) = self.natural.unwrap_or((1, 1));
        let swapped = Edit { ops: self.ops.clone(), angle: 0.0, crop: None }.swaps_axes();
        let photo = if swapped { (h as f64, w as f64) } else { (w as f64, h as f64) };
        Frame { photo, angle: self.angle as f64, allow_empty: self.allow_empty }
    }

    fn full(&self) -> Area {
        let frame = self.frame();
        if frame.angle.abs() < 0.01 {
            Area { x: 0.0, y: 0.0, w: frame.photo.0, h: frame.photo.1 }
        } else {
            let (cw, ch) = frame.canvas();
            frame.largest(frame.photo.0 / frame.photo.1, (cw / 2.0, ch / 2.0))
        }
    }

    fn ratio(&self) -> Option<f64> {
        match self.shape {
            Shape::Free => None,
            Shape::Original => {
                let (w, h) = self.frame().photo;
                Some(w / h)
            }
            Shape::Fixed(w, h) => Some(w as f64 / h as f64),
        }
    }

    fn rounded(&self) -> CropRect {
        CropRect {
            x: self.area.x.round() as i32,
            y: self.area.y.round() as i32,
            w: self.area.w.round().max(1.0) as u32,
            h: self.area.h.round().max(1.0) as u32,
        }
    }

    pub fn edit(&self) -> Edit {
        let (cw, ch) = self.frame().canvas();
        let c = self.rounded();
        let whole = c.x == 0 && c.y == 0 && c.w == cw as u32 && c.h == ch as u32;
        Edit { ops: self.ops.clone(), angle: self.angle, crop: (!whole && self.natural.is_some()).then_some(c) }
    }

    fn rebuild_texture(&mut self, ctx: &egui::Context) {
        if let Some(base) = &self.base {
            let shown = pipeline::apply_ops(base.clone(), &self.ops);
            self.texture = Some(ctx.load_texture("crop-preview", to_color_image(&shown), egui::TextureOptions::LINEAR));
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Ok(result) = self.rx.try_recv() else { return };
        match result {
            Ok((preview, natural)) => {
                self.natural = Some(natural);
                self.base = Some(preview);
                self.area = self.full();
                match self.initial_crop.take() {
                    Some(c) => {
                        self.area = Area { x: c.x as f64, y: c.y as f64, w: c.w as f64, h: c.h as f64 };
                        // A saved selection that reaches past the photo implies empty space was on.
                        self.allow_empty = !self.frame().covered(&self.area);
                    }
                    None => self.apply_shape(),
                }
                self.rebuild_texture(ctx);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Snap the selection to the current shape: the largest frame of that
    /// shape the photo covers, centred where the selection was. Choosing the
    /// same shape twice lands on the same frame, so nothing shrinks.
    fn apply_shape(&mut self) {
        if let Some(ratio) = self.ratio() {
            self.area = self.frame().largest(ratio, self.area.centre());
        }
    }

    fn set_shape(&mut self, key: &str, shape: Shape) {
        self.shape = shape;
        self.shape_key = key.to_owned();
        self.apply_shape();
    }

    /// Keep the "Size" shape in step with the output size.
    fn follow_size(&mut self, cfg: &Config) {
        if self.shape_key != FOLLOW {
            return;
        }
        let now = size_shape(cfg);
        if now == self.followed {
            return;
        }
        self.followed = now;
        match now {
            Some((w, h)) => {
                self.shape = Shape::Fixed(w, h);
                self.apply_shape();
            }
            None => {
                self.shape = Shape::Free;
                self.shape_key = "Free".into();
            }
        }
    }

    fn set_size(&mut self, width: Option<u32>, height: Option<u32>) {
        let ratio = self.ratio();
        let (mut w, mut h) = (self.area.w, self.area.h);
        if let Some(v) = width {
            w = (v as f64).max(1.0);
            if let Some(r) = ratio {
                h = w / r;
            }
        }
        if let Some(v) = height {
            h = (v as f64).max(1.0);
            if let Some(r) = ratio {
                w = h * r;
            }
        }
        let wanted = Area::around(self.area.centre(), w, h);
        self.area = self.frame().towards(&self.area, &wanted);
    }

    /// Bring the selection back onto the photo after a change that may have left it hanging off.
    fn settle(&mut self) {
        let frame = self.frame();
        if frame.allows(&self.area) {
            return;
        }
        let ratio = self.ratio().unwrap_or(self.area.w / self.area.h);
        let centre = self.area.centre();
        // Shrink about the same centre first; only start over if even that fails.
        let dot = Area::around(centre, 1.0, 1.0);
        self.area = if frame.allows(&dot) { frame.towards(&dot, &self.area) } else { frame.largest(ratio, centre) };
    }

    fn transform(&mut self, ctx: &egui::Context, op: Op) {
        let (cw, ch) = self.frame().canvas();
        self.area = follow(self.area, op, cw, ch);
        match op {
            Op::RotateCw | Op::RotateCcw => {
                if let Shape::Fixed(w, h) = self.shape {
                    if self.shape_key != FOLLOW {
                        self.shape = Shape::Fixed(h, w);
                    }
                }
            }
            // Mirroring a tilted picture tilts it the other way.
            Op::FlipH | Op::FlipV => self.angle = -self.angle,
        }
        self.ops.push(op);
        simplify(&mut self.ops);
        if self.shape_key == FOLLOW {
            self.apply_shape();
        }
        self.settle();
        self.rebuild_texture(ctx);
    }

    fn set_angle(&mut self, angle: f32) {
        let before = self.frame().canvas();
        self.angle = angle;
        let after = self.frame().canvas();
        // The photo stays centred while its bounding box grows or shrinks.
        self.area.x += (after.0 - before.0) / 2.0;
        self.area.y += (after.1 - before.1) / 2.0;
        self.settle();
    }

    fn reset(&mut self, ctx: &egui::Context, cfg: &Config) {
        self.ops.clear();
        self.angle = 0.0;
        self.straighten = false;
        self.allow_empty = false;
        self.followed = size_shape(cfg);
        match self.followed {
            Some((w, h)) => {
                self.shape = Shape::Fixed(w, h);
                self.shape_key = FOLLOW.into();
            }
            None => {
                self.shape = Shape::Free;
                self.shape_key = "Free".into();
            }
        }
        self.area = self.full();
        self.apply_shape();
        self.rebuild_texture(ctx);
    }

    fn is_pristine(&self) -> bool {
        self.ops.is_empty() && self.angle == 0.0 && self.area == self.full() && !self.allow_empty
    }

    // ---- canvas -----------------------------------------------------------

    fn grip_at(pointer: Pos2, crop: Rect) -> Option<Grip> {
        let reach = 12.0;
        if !crop.expand(reach).contains(pointer) {
            return None;
        }
        let near = |a: f32, b: f32| (a - b).abs() <= reach;
        let hx = if near(pointer.x, crop.left()) { -1 } else if near(pointer.x, crop.right()) { 1 } else { 0 };
        let hy = if near(pointer.y, crop.top()) { -1 } else if near(pointer.y, crop.bottom()) { 1 } else { 0 };
        Some(if hx == 0 && hy == 0 { Grip::Move } else { Grip::Edge(hx, hy) })
    }

    fn cursor_for(grip: Grip) -> CursorIcon {
        match grip {
            Grip::Move => CursorIcon::Move,
            Grip::Edge(-1, -1) | Grip::Edge(1, 1) => CursorIcon::ResizeNwSe,
            Grip::Edge(1, -1) | Grip::Edge(-1, 1) => CursorIcon::ResizeNeSw,
            Grip::Edge(_, 0) => CursorIcon::ResizeHorizontal,
            Grip::Edge(..) => CursorIcon::ResizeVertical,
        }
    }

    fn drag_to(&mut self, px: f64, py: f64) {
        let Some(drag) = &self.drag else { return };
        let frame = self.frame();
        let (lo_x, lo_y, hi_x, hi_y) = frame.limits();
        let s = drag.start;
        let min = 8.0f64.min(hi_x - lo_x).min(hi_y - lo_y);
        let (px, py) = (px.clamp(lo_x, hi_x), py.clamp(lo_y, hi_y));
        self.area = match drag.grip {
            Grip::Move => {
                // One axis at a time, so the frame slides along an edge it bumps into.
                let x = (s.x + px - drag.origin.0).clamp(lo_x, hi_x - s.w);
                let y = (s.y + py - drag.origin.1).clamp(lo_y, hi_y - s.h);
                let across = frame.towards(&self.area, &Area { x, ..self.area });
                frame.towards(&across, &Area { y, ..across })
            }
            Grip::Edge(hx, hy) => {
                // The opposite side stays put.
                let ax = if hx < 0 { s.x + s.w } else { s.x };
                let ay = if hy < 0 { s.y + s.h } else { s.y };
                let room_w = if hx < 0 { ax - lo_x } else { hi_x - ax };
                let room_h = if hy < 0 { ay - lo_y } else { hi_y - ay };
                let want_w = ((px - ax) * hx as f64).max(min);
                let want_h = ((py - ay) * hy as f64).max(min);
                let wanted = match self.ratio() {
                    None => {
                        let w = if hx != 0 { want_w.min(room_w) } else { s.w };
                        let h = if hy != 0 { want_h.min(room_h) } else { s.h };
                        Area { x: if hx < 0 { ax - w } else { s.x }, y: if hy < 0 { ay - h } else { s.y }, w, h }
                    }
                    Some(r) if hx != 0 && hy != 0 => {
                        let w = want_w.max(want_h * r).min(room_w).min(room_h * r).max(1.0);
                        let h = w / r;
                        Area { x: if hx < 0 { ax - w } else { ax }, y: if hy < 0 { ay - h } else { ay }, w, h }
                    }
                    Some(r) if hx != 0 => {
                        // Side handle: grow evenly up and down around the centre.
                        let cy = s.y + s.h / 2.0;
                        let room_h = 2.0 * (cy - lo_y).min(hi_y - cy);
                        let w = want_w.min(room_w).min(room_h * r).max(1.0);
                        let h = w / r;
                        Area { x: if hx < 0 { ax - w } else { ax }, y: cy - h / 2.0, w, h }
                    }
                    Some(r) => {
                        let cx = s.x + s.w / 2.0;
                        let room_w = 2.0 * (cx - lo_x).min(hi_x - cx);
                        let h = want_h.min(room_h).min(room_w / r).max(1.0);
                        let w = h * r;
                        Area { x: cx - w / 2.0, y: if hy < 0 { ay - h } else { ay }, w, h }
                    }
                };
                frame.towards(&self.area, &wanted)
            }
        };
    }

    /// The region of the canvas kept on screen: the photo plus anything the selection adds.
    fn view(&self) -> Area {
        let frame = self.frame();
        let (cw, ch) = frame.canvas();
        let a = self.area;
        let (x0, y0) = (a.x.min(0.0), a.y.min(0.0));
        let (x1, y1) = ((a.x + a.w).max(cw), (a.y + a.h).max(ch));
        // A little air around the photo gives room to pull the frame outwards.
        let air = if self.allow_empty { cw.max(ch) * 0.12 } else { 0.0 };
        Area { x: x0 - air, y: y0 - air, w: x1 - x0 + 2.0 * air, h: y1 - y0 + 2.0 * air }
    }

    fn canvas(&mut self, ui: &mut Ui, rect: Rect, cfg: &Config) {
        let p = Palette::of(ui);
        let response = ui.interact(rect, ui.scope_id().with("crop-canvas"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, p.well);

        if let Some(error) = &self.error {
            painter.text(rect.center(), Align2::CENTER_CENTER, format!("Couldn't open this photo\n{error}"), theme::font(13.0), p.text2);
            return;
        }
        let Some(texture) = self.texture.clone() else {
            let spinner = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
            ui.put(spinner, egui::Spinner::new().color(p.text3));
            return;
        };

        let frame = self.frame();
        let (cw, ch) = frame.canvas();
        let view = self.drag.as_ref().map(|d| d.view).unwrap_or_else(|| self.view());
        let avail = Rect::from_min_max(rect.min + vec2(32.0, 56.0), rect.max - vec2(32.0, 56.0));
        let scale = (avail.width() as f64 / view.w).min(avail.height() as f64 / view.h).max(1e-6);
        let origin = avail.center() - vec2((view.w * scale) as f32, (view.h * scale) as f32) / 2.0;
        let to_screen = |x: f64, y: f64| origin + vec2(((x - view.x) * scale) as f32, ((y - view.y) * scale) as f32);
        let to_canvas =
            |pos: Pos2| (((pos.x - origin.x) as f64) / scale + view.x, ((pos.y - origin.y) as f64) / scale + view.y);
        let screen_rect = |a: Area| Rect::from_min_max(to_screen(a.x, a.y), to_screen(a.x + a.w, a.y + a.h));

        let hovered = response.hover_pos().and_then(|pos| Self::grip_at(pos, screen_rect(self.area)));
        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(grip) = Self::grip_at(pos, screen_rect(self.area)) {
                    self.drag = Some(Drag { grip, start: self.area, origin: to_canvas(pos), view });
                }
            }
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let (x, y) = to_canvas(pos);
                self.drag_to(x, y);
            }
        }
        if response.drag_stopped() {
            self.drag = None;
            if self.ratio().is_none() {
                let c = self.rounded();
                let snapped = Area { x: c.x as f64, y: c.y as f64, w: c.w as f64, h: c.h as f64 };
                if frame.allows(&snapped) {
                    self.area = snapped;
                }
            }
        }
        if response.double_clicked() {
            self.area = self.full();
            self.apply_shape();
        }
        self.canvas_menu(ui, &response, cfg);
        if let Some(grip) = self.drag.as_ref().map(|d| d.grip).or(hovered) {
            ui.ctx().set_cursor_icon(Self::cursor_for(grip));
        }

        // The photo as a quad turned about the canvas centre.
        let appear = ui.ctx().animate_bool_with_time(ui.scope_id().with("crop-appear"), true, 0.18);
        let (sin, cos) = (frame.angle.to_radians().sin(), frame.angle.to_radians().cos());
        let corner = |dx: f64, dy: f64| {
            let (hx, hy) = (dx * frame.photo.0 / 2.0, dy * frame.photo.1 / 2.0);
            to_screen(cw / 2.0 + hx * cos - hy * sin, ch / 2.0 + hx * sin + hy * cos)
        };
        let quad = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
        let photo = |painter: &egui::Painter, tint: Color32| {
            let mut mesh = egui::Mesh::with_texture(texture.id());
            for (pos, uv) in quad.iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
                mesh.vertices.push(egui::epaint::Vertex { pos: *pos, uv, color: tint });
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        };
        // Dimmed everywhere, then at full brightness inside the selection.
        let dim = if p.dark { 70 } else { 105 };
        photo(&painter, Color32::from_gray(dim).gamma_multiply(appear));
        let crop = screen_rect(self.area);
        let inside = painter.with_clip_rect(crop);
        match cfg.settings.bar_color {
            PadColor::Black => {
                inside.rect_filled(crop, 0.0, Color32::BLACK);
            }
            PadColor::White => {
                inside.rect_filled(crop, 0.0, Color32::WHITE);
            }
            PadColor::Transparent => {
                // Checkerboard, the usual sign for "see-through".
                inside.rect_filled(crop, 0.0, Color32::from_gray(205));
                let cell = (crop.width().max(crop.height()) / 28.0).max(9.0);
                let (cols, rows) = ((crop.width() / cell).ceil() as i32, (crop.height() / cell).ceil() as i32);
                for row in 0..rows {
                    for col in (row % 2..cols).step_by(2) {
                        let square = Rect::from_min_size(crop.min + vec2(col as f32 * cell, row as f32 * cell), vec2(cell, cell));
                        inside.rect_filled(square, 0.0, Color32::from_gray(245));
                    }
                }
            }
        }
        photo(&inside, Color32::WHITE.gamma_multiply(appear));

        // Rule-of-thirds guides only while adjusting.
        let adjusting = self.drag.is_some();
        let guides = ui.ctx().animate_bool_with_time(ui.scope_id().with("crop-guides"), adjusting, 0.15);
        if guides > 0.0 {
            let stroke = Stroke::new(1.0, Color32::from_white_alpha((90.0 * guides) as u8));
            for i in 1..3 {
                let t = i as f32 / 3.0;
                let x = crop.left() + crop.width() * t;
                let y = crop.top() + crop.height() * t;
                painter.line_segment([pos2(x, crop.top()), pos2(x, crop.bottom())], stroke);
                painter.line_segment([pos2(crop.left(), y), pos2(crop.right(), y)], stroke);
            }
        }
        painter.rect_stroke(crop.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_black_alpha(90)), egui::StrokeKind::Outside);
        painter.rect_stroke(crop, 0.0, Stroke::new(1.0, Color32::from_white_alpha(235)), egui::StrokeKind::Inside);

        // Corner brackets and side bars.
        let white = Stroke::new(3.0, Color32::WHITE);
        let arm = 18.0f32.min(crop.width() / 3.0).min(crop.height() / 3.0);
        for (corner, dx, dy) in [
            (crop.left_top(), 1.0, 1.0),
            (crop.right_top(), -1.0, 1.0),
            (crop.left_bottom(), 1.0, -1.0),
            (crop.right_bottom(), -1.0, -1.0),
        ] {
            let c = corner + vec2(dx * 1.5, dy * 1.5);
            painter.line(vec![c + vec2(dx * arm, 0.0), c, c + vec2(0.0, dy * arm)], white);
        }
        if crop.width() > 70.0 && crop.height() > 70.0 {
            let bar = 11.0;
            for (centre, horizontal) in [
                (pos2(crop.center().x, crop.top() + 1.5), true),
                (pos2(crop.center().x, crop.bottom() - 1.5), true),
                (pos2(crop.left() + 1.5, crop.center().y), false),
                (pos2(crop.right() - 1.5, crop.center().y), false),
            ] {
                let d = if horizontal { vec2(bar, 0.0) } else { vec2(0.0, bar) };
                painter.line_segment([centre - d, centre + d], white);
            }
        }

        // What the selection is, and what it will be saved as.
        let c = self.rounded();
        let (spec, _) = cfg.active_spec();
        let saved = pipeline::geometry(c.w, c.h, &spec, cfg.settings.no_upscale).final_size();
        let label = if saved == (c.w, c.h) {
            format!("{} × {} px", c.w, c.h)
        } else {
            let verb = if saved.0 as u64 * saved.1 as u64 > c.w as u64 * c.h as u64 { "enlarged to" } else { "saved as" };
            format!("{} × {} px  →  {verb} {} × {}", c.w, c.h, saved.0, saved.1)
        };
        let galley = painter.layout_no_wrap(label, theme::font(12.0), p.text);
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 28.0), galley.size() + vec2(22.0, 10.0));
        painter.rect_filled(pill, CornerRadius::same(13), p.raised);
        painter.rect_stroke(pill, CornerRadius::same(13), Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
        painter.galley(pill.center() - galley.size() / 2.0, galley, p.text);
    }

    /// Right-clicking the photo offers the common actions without a trip to the side panel.
    fn canvas_menu(&mut self, ui: &Ui, response: &egui::Response, cfg: &Config) {
        let ctx = ui.ctx().clone();
        let multi = self.multi;
        widgets::context_menu(ui, response, 220.0, |ui| {
            for (label, op) in [
                ("Rotate Left", Op::RotateCcw),
                ("Rotate Right", Op::RotateCw),
                ("Flip Horizontally", Op::FlipH),
                ("Flip Vertically", Op::FlipV),
            ] {
                if widgets::menu_row(ui, label, "", false).clicked() {
                    self.transform(&ctx, op);
                }
            }
            widgets::menu_separator(ui);
            let ratio = self.ratio().unwrap_or(self.area.w / self.area.h);
            if widgets::menu_row(ui, "Fill the Photo", "", false).clicked() {
                self.area = self.frame().largest(ratio, self.area.centre());
            }
            if self.allow_empty && widgets::menu_row(ui, "Fit the Whole Photo", "", false).clicked() {
                self.area = self.frame().whole(ratio);
            }
            if widgets::menu_row(ui, "Allow Empty Space", "", self.allow_empty).clicked() {
                self.allow_empty = !self.allow_empty;
                if !self.allow_empty {
                    self.settle();
                }
            }
            if !self.is_pristine() && widgets::menu_row(ui, "Reset Everything", "", false).clicked() {
                self.reset(&ctx, cfg);
            }
            if multi {
                widgets::menu_separator(ui);
                if widgets::menu_row(ui, "Previous Photo", "←", false).clicked() {
                    self.menu_step = Some(-1);
                }
                if widgets::menu_row(ui, "Next Photo", "→", false).clicked() {
                    self.menu_step = Some(1);
                }
            }
            widgets::menu_separator(ui);
            if widgets::menu_row(ui, self.done_label, "Enter", false).clicked() {
                self.menu_event = Some(true);
            }
            if widgets::menu_row(ui, "Cancel", "Esc", false).clicked() {
                self.menu_event = Some(false);
            }
        });
    }

    /// "Photo 3 of 13" with arrows, so it is obvious the editor works on one photo of a batch.
    fn stepper(&self, ui: &mut Ui, rect: Rect, scene: &Scene) -> Option<isize> {
        let (index, total) = scene.position;
        if scene.quick || total < 2 {
            return None;
        }
        let p = Palette::of(ui);
        let mut step = None;
        let bar = Rect::from_center_size(pos2(rect.center().x, rect.top() + 28.0), vec2(214.0, 32.0));
        ui.painter().rect_filled(bar, CornerRadius::same(16), p.raised);
        ui.painter().rect_stroke(bar, CornerRadius::same(16), Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
        ui.painter().text(
            bar.center(),
            Align2::CENTER_CENTER,
            format!("Photo {} of {total}", index + 1),
            theme::bold(12.5),
            p.text,
        );
        for (delta, icon, tip, x) in [
            (-1isize, Icon::ChevronLeft, "Previous photo (←)", bar.left() + 16.0),
            (1, Icon::ChevronRight, "Next photo (→)", bar.right() - 16.0),
        ] {
            let slot = Rect::from_center_size(pos2(x, bar.center().y), vec2(28.0, 28.0));
            let inner = ui
                .scope_builder(egui::UiBuilder::new().max_rect(slot), |ui| widgets::icon_button_sized(ui, icon, tip, 28.0, false))
                .inner;
            if inner.clicked() && !scene.busy {
                step = Some(delta);
            }
        }
        step
    }

    // ---- sidebar ----------------------------------------------------------

    fn tiles(&self, cfg: &Config) -> Vec<Tile> {
        let mut tiles = Vec::new();
        if let Some((w, h)) = size_shape(cfg) {
            tiles.push(Tile {
                key: FOLLOW.into(),
                label: "Size".into(),
                glyph: TileGlyph::Ratio(w as f32 / h as f32),
                shape: Shape::Fixed(w, h),
                hint: format!("The shape of the output size ({w}:{h}). Follows the size if you change it."),
            });
        }
        for (label, shape) in BUILT_IN {
            let (glyph, hint) = match shape {
                Shape::Free => (TileGlyph::Free, "Any shape: drag the edges freely.".to_owned()),
                Shape::Original => (TileGlyph::Icon(Icon::Photo), "The photo's own proportions.".to_owned()),
                Shape::Fixed(w, h) => (TileGlyph::Ratio(*w as f32 / *h as f32), format!("{w}:{h}")),
            };
            tiles.push(Tile { key: (*label).into(), label: (*label).into(), glyph, shape: *shape, hint });
        }
        // Presets that crop to a shape the built-in tiles don't already offer.
        let mut seen: Vec<(u32, u32)> = BUILT_IN
            .iter()
            .filter_map(|(_, s)| if let Shape::Fixed(w, h) = s { Some((*w, *h)) } else { None })
            .collect();
        for preset in &cfg.presets {
            let crops = matches!(preset.spec.mode, ResizeMode::Fill | ResizeMode::Ratio | ResizeMode::Pad);
            if !crops || !preset.spec.is_valid() {
                continue;
            }
            let (w, h) = reduce(preset.spec.width, preset.spec.height);
            if seen.contains(&(w, h)) || seen.contains(&(h, w)) {
                continue;
            }
            seen.push((w, h));
            tiles.push(Tile {
                key: format!("preset:{}", preset.id),
                label: preset.name.clone(),
                glyph: TileGlyph::Ratio(w as f32 / h as f32),
                shape: Shape::Fixed(w, h),
                hint: format!("{w}:{h}, from the preset “{}”.", preset.name),
            });
        }
        tiles
    }

    /// The shape grid: equal squares, four to a row, three rows at most.
    fn shape_grid(&mut self, ui: &mut Ui, cfg: &Config) {
        let tiles = self.tiles(cfg);
        let gap = 7.0;
        let size = ((ui.available_width() - gap * (TILES_PER_ROW as f32 - 1.0)) / TILES_PER_ROW as f32).floor();
        let overflow = tiles.len() > MAX_TILES;
        let shown = if overflow { MAX_TILES - 1 } else { tiles.len() };
        let mut pick: Option<usize> = None;
        let cells = shown + overflow as usize;
        for row in 0..cells.div_ceil(TILES_PER_ROW) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..TILES_PER_ROW {
                    let index = row * TILES_PER_ROW + col;
                    if index < shown {
                        let tile = &tiles[index];
                        let response = widgets::tile(ui, size, &tile.label, tile.glyph, self.shape_key == tile.key);
                        if response.clicked() {
                            pick = Some(index);
                        }
                        widgets::tip(response, &tile.hint);
                    } else if index == shown && overflow {
                        // The last cell lists everything that didn't fit.
                        let hidden_selected = tiles[shown..].iter().any(|t| t.key == self.shape_key);
                        let more = widgets::tile(ui, size, "More", TileGlyph::Icon(Icon::Ellipsis), hidden_selected);
                        widgets::popup_menu(ui, &more, 200.0, |ui| {
                            for (offset, tile) in tiles[shown..].iter().enumerate() {
                                let detail = match tile.shape {
                                    Shape::Fixed(w, h) => format!("{w}:{h}"),
                                    _ => String::new(),
                                };
                                if widgets::menu_row(ui, &tile.label, &detail, self.shape_key == tile.key).clicked() {
                                    pick = Some(shown + offset);
                                }
                            }
                        });
                    }
                }
            });
            ui.add_space(gap - ui.spacing().item_spacing.y);
        }
        if let Some(index) = pick {
            let tile = &tiles[index];
            if tile.key == FOLLOW {
                self.followed = size_shape(cfg);
            }
            self.set_shape(&tile.key, tile.shape);
        }
    }

    fn crop_tab(&mut self, ui: &mut Ui, cfg: &Config) {
        let p = Palette::of(ui);
        let ctx = ui.ctx().clone();
        widgets::section_info(
            ui,
            "Shape",
            "Locks the selection to a shape. Picking a shape takes the largest frame of that shape that fits the photo.",
        );
        self.shape_grid(ui, cfg);
        if let Shape::Fixed(w, h) = self.shape {
            if w != h && self.shape_key != FOLLOW {
                let label = if w > h { "Make portrait" } else { "Make landscape" };
                if Btn::ghost(label).icon(Icon::Swap).height(26.0).show(ui).clicked() {
                    self.shape = Shape::Fixed(h, w);
                    self.apply_shape();
                }
            }
        }

        ui.add_space(10.0);
        widgets::section_info(
            ui,
            "Selection",
            "The part of the photo that is kept, in the photo's own pixels. The final pixel size is set on the Scale tab.",
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (lo_x, lo_y, hi_x, hi_y) = self.frame().limits();
            let c = self.rounded();
            let (mut w, mut h) = (c.w, c.h);
            if widgets::number_field(ui, "crop-w", &mut w, 68.0, "W", (hi_x - lo_x) as u32).changed() && w > 0 {
                self.set_size(Some(w), None);
            }
            ui.label(egui::RichText::new("×").color(p.text3));
            if widgets::number_field(ui, "crop-h", &mut h, 68.0, "H", (hi_y - lo_y) as u32).changed() && h > 0 {
                self.set_size(None, Some(h));
            }
            ui.label(egui::RichText::new("px").color(p.text2));
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let ratio = self.ratio().unwrap_or(self.area.w / self.area.h);
            let fill = Btn::new("Fill").height(28.0).show(ui);
            if fill.clicked() {
                self.area = self.frame().largest(ratio, self.area.centre());
            }
            widgets::tip(fill, "Make the selection as large as the photo allows, with no empty space.");
            if self.allow_empty {
                let fit = Btn::new("Whole photo").height(28.0).show(ui);
                if fit.clicked() {
                    self.area = self.frame().whole(ratio);
                }
                widgets::tip(fit, "Grow the selection until the whole photo is inside it. The rest becomes empty space.");
            }
        });
        let colour = match cfg.settings.bar_color {
            PadColor::Black => "black",
            PadColor::White => "white",
            PadColor::Transparent => "see-through",
        };
        let empty = widgets::check_row_info(
            ui,
            "Allow empty space",
            &mut self.allow_empty,
            &format!(
                "Lets the selection reach past the edges of the photo. The empty part is saved {colour}; \
                 change the colour under Scale → Bars."
            ),
        );
        if empty.changed() && !self.allow_empty {
            self.settle();
        }

        ui.add_space(10.0);
        widgets::section(ui, "Rotate & flip");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (icon, tip, op) in [
                (Icon::RotateCcw, "Rotate left", Op::RotateCcw),
                (Icon::RotateCw, "Rotate right", Op::RotateCw),
                (Icon::FlipH, "Flip horizontally", Op::FlipH),
                (Icon::FlipV, "Flip vertically", Op::FlipV),
            ] {
                if widgets::icon_button_sized(ui, icon, tip, 36.0, true).clicked() {
                    self.transform(&ctx, op);
                }
            }
            let on = self.straighten;
            let toggle = widgets::icon_button_toggle(ui, Icon::Angle, "Rotate by any angle", 36.0, on);
            if toggle.clicked() {
                self.straighten = !on;
                self.reveal_angle = !on;
            }
        });
        if self.straighten {
            let mut angle = self.angle;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Angle").size(theme::BODY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if angle != 0.0 && widgets::link(ui, "Reset").clicked() {
                        angle = 0.0;
                    }
                    ui.label(egui::RichText::new(format!("{angle:+.1}°")).color(p.text2));
                });
            });
            widgets::slider_f32(ui, &mut angle, -45.0, 45.0, 0.5);
            if std::mem::take(&mut self.reveal_angle) {
                // The slider appears at the bottom of the panel: bring it into view.
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
            if angle != self.angle {
                self.set_angle(angle);
            }
        }

        if !self.is_pristine() {
            ui.add_space(8.0);
            if widgets::link(ui, "Reset everything").clicked() {
                self.reset(&ctx, cfg);
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, host: &mut dyn Host, scene: &Scene) -> Option<Event> {
        let p = Palette::of(ui);
        let mut event = None;
        let ready = self.texture.is_some();
        let (quick, busy) = (scene.quick, scene.busy);
        let (_, total) = scene.position;

        egui::Panel::bottom("crop-actions")
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 12, bottom: 18 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                if quick {
                    widgets::caption(ui, scene.destination);
                    ui.add_space(2.0);
                }
                ui.horizontal(|ui| {
                    let half = (ui.available_width() - 8.0) / 2.0;
                    if Btn::new("Cancel").min_width(half).height(36.0).show(ui).clicked() {
                        event = Some(Event::Cancel);
                    }
                    let label = if busy { "Saving…" } else if quick { "Save" } else { "Done" };
                    if Btn::primary(label).min_width(half).height(36.0).enabled(ready && !busy).show(ui).clicked() {
                        event = Some(Event::Done(self.edit()));
                    }
                });
                if quick {
                    ui.add_space(2.0);
                    ui.vertical_centered(|ui| {
                        if widgets::link(ui, "Open in the main window…").clicked() {
                            event = Some(Event::MoreOptions(self.edit()));
                        }
                    });
                }
            });

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 16, bottom: 8 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let name = widgets::elided(ui, &self.name, theme::bold(15.0), p.text, ui.available_width());
                ui.label(name);
                ui.add_space(4.0);

                let mut index = self.tab as usize;
                let tips = [
                    "Choose which part of this photo to keep, and rotate or flip it.",
                    "Set the pixel size the result is saved at.",
                    "Apply one of your saved presets.",
                ];
                if widgets::segmented_with(ui, "crop-tabs", &["Crop", "Scale", "Presets"], &tips, &mut index, None) {
                    self.tab = [Tab::Crop, Tab::Scale, Tab::Presets][index];
                }
                // Say plainly what each tab touches when several photos are loaded.
                if total > 1 && !quick {
                    let scope = match self.tab {
                        Tab::Crop => "Only this photo".to_owned(),
                        Tab::Scale | Tab::Presets => format!("All {total} photos"),
                    };
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                    let shared = self.tab != Tab::Crop;
                    ui.painter().rect_filled(rect, 6.0, if shared { p.accent_soft } else { p.control });
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        format!("Changes here apply to: {scope}"),
                        theme::font(11.5),
                        if shared { p.accent } else { p.text2 },
                    );
                }
                ui.add_space(6.0);

                match self.tab {
                    Tab::Crop => {
                        ui.add_enabled_ui(ready, |ui| self.crop_tab(ui, host.config()));
                    }
                    Tab::Scale => host.size_tab(ui),
                    Tab::Presets => {
                        if host.presets_tab(ui) {
                            // Take on the preset's shape, as the right-click menu would.
                            self.followed = None;
                            self.shape_key = FOLLOW.into();
                        }
                    }
                }
            });
        });
        event
    }

    /// Draw the editor over the whole window.
    pub fn show(&mut self, ui: &mut Ui, host: &mut dyn Host, scene: &Scene) -> Option<Event> {
        self.poll(ui.ctx());
        if self.natural.is_some() {
            self.follow_size(host.config());
        }
        let p = Palette::of(ui);
        let mut event = None;
        // Sampled before the fields run: Enter in a field commits the number, nothing more.
        let typing = ui.ctx().text_edit_focused();

        egui::Panel::right("crop-sidebar")
            .exact_size(super::app::SIDEBAR_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.surface))
            .show(ui, |ui| {
                event = self.sidebar(ui, host, scene);
            });

        let mut step = None;
        // A menu that is open takes Esc and Enter for itself.
        let menu_open = egui::Popup::is_any_open(ui.ctx());
        self.multi = !scene.quick && scene.position.1 > 1;
        self.done_label = if scene.quick { "Save" } else { "Done" };
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            self.canvas(ui, rect, host.config());
            step = self.stepper(ui, rect, scene);
        });
        if !scene.busy {
            step = step.or(self.menu_step);
            match self.menu_event {
                Some(true) if event.is_none() && self.texture.is_some() => event = Some(Event::Done(self.edit())),
                Some(false) if event.is_none() => event = Some(Event::Cancel),
                _ => {}
            }
        }
        self.menu_step = None;
        self.menu_event = None;

        if !scene.busy && event.is_none() && !typing && !menu_open && !ui.ctx().text_edit_focused() {
            let key = |k: egui::Key| ui.input(|i| i.key_pressed(k));
            if key(egui::Key::Escape) {
                event = Some(Event::Cancel);
            } else if key(egui::Key::Enter) && self.texture.is_some() {
                event = Some(Event::Done(self.edit()));
            } else if !scene.quick && scene.position.1 > 1 {
                if key(egui::Key::ArrowLeft) {
                    step = Some(-1);
                } else if key(egui::Key::ArrowRight) {
                    step = Some(1);
                }
            }
        }
        if event.is_none() {
            if let Some(delta) = step {
                event = Some(Event::Step(self.edit(), delta));
            }
        }
        event
    }
}

/// Turn or flip a photo outside the editor, keeping its crop on the same part of the picture.
/// Returns false when the crop can't be carried over because the photo's size isn't known yet.
pub fn turn(edit: &mut Edit, op: Op, natural: Option<(u32, u32)>) -> bool {
    if let Some(c) = edit.crop {
        let Some((w, h)) = natural else { return false };
        let (cw, ch) = edit.canvas_size(w, h);
        let a = follow(Area { x: c.x as f64, y: c.y as f64, w: c.w as f64, h: c.h as f64 }, op, cw as f64, ch as f64);
        edit.crop = Some(CropRect { x: a.x.round() as i32, y: a.y.round() as i32, w: a.w.round() as u32, h: a.h.round() as u32 });
    }
    if matches!(op, Op::FlipH | Op::FlipV) {
        // Mirroring a tilted picture tilts it the other way.
        edit.angle = -edit.angle;
    }
    edit.ops.push(op);
    simplify(&mut edit.ops);
    true
}

/// Where a selection ends up when the `fw` x `fh` canvas under it is rotated or flipped.
fn follow(a: Area, op: Op, fw: f64, fh: f64) -> Area {
    match op {
        Op::RotateCw => Area { x: fh - (a.y + a.h), y: a.x, w: a.h, h: a.w },
        Op::RotateCcw => Area { x: a.y, y: fw - (a.x + a.w), w: a.h, h: a.w },
        Op::FlipH => Area { x: fw - (a.x + a.w), ..a },
        Op::FlipV => Area { y: fh - (a.y + a.h), ..a },
    }
}

/// Collapse a list of rotations and flips to its shortest equivalent.
pub fn simplify(ops: &mut Vec<Op>) {
    // Track where the unit vectors end up: any combination is one of 8 states.
    let (mut xx, mut xy, mut yx, mut yy) = (1i8, 0i8, 0i8, 1i8);
    for op in ops.iter() {
        (xx, xy, yx, yy) = match op {
            Op::RotateCw => (-yx, -yy, xx, xy),
            Op::RotateCcw => (yx, yy, -xx, -xy),
            Op::FlipH => (-xx, -xy, yx, yy),
            Op::FlipV => (xx, xy, -yx, -yy),
        };
    }
    *ops = match (xx, xy, yx, yy) {
        (1, 0, 0, 1) => vec![],
        (0, -1, 1, 0) => vec![Op::RotateCw],
        (-1, 0, 0, -1) => vec![Op::RotateCw, Op::RotateCw],
        (0, 1, -1, 0) => vec![Op::RotateCcw],
        (-1, 0, 0, 1) => vec![Op::FlipH],
        (1, 0, 0, -1) => vec![Op::FlipV],
        (0, 1, 1, 0) => vec![Op::RotateCw, Op::FlipH],
        (0, -1, -1, 0) => vec![Op::RotateCw, Op::FlipV],
        _ => ops.clone(),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn marker() -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(3, 2, |x, y| Rgb([(x * 40) as u8, (y * 90) as u8, (x + y * 3) as u8])))
    }

    fn frame(w: f64, h: f64, angle: f64, allow_empty: bool) -> Frame {
        Frame { photo: (w, h), angle, allow_empty }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn simplify_never_changes_the_picture() {
        let all = [Op::RotateCw, Op::RotateCcw, Op::FlipH, Op::FlipV];
        // Every sequence of up to four operations.
        let mut sequences: Vec<Vec<Op>> = vec![vec![]];
        for _ in 0..4 {
            let mut next = sequences.clone();
            for seq in &sequences {
                for op in all {
                    let mut s = seq.clone();
                    s.push(op);
                    next.push(s);
                }
            }
            sequences = next;
        }
        for seq in sequences {
            let mut short = seq.clone();
            simplify(&mut short);
            assert!(short.len() <= 2, "{seq:?} -> {short:?}");
            let a = pipeline::apply_ops(marker(), &seq).to_rgb8();
            let b = pipeline::apply_ops(marker(), &short).to_rgb8();
            assert_eq!(a, b, "{seq:?} vs {short:?}");
        }
    }

    #[test]
    fn selection_follows_the_photo_through_rotations_and_flips() {
        let photo = DynamicImage::ImageRgb8(RgbImage::from_fn(7, 5, |x, y| Rgb([x as u8 * 30, y as u8 * 40, (x * y) as u8])));
        let start = Area { x: 1.0, y: 2.0, w: 4.0, h: 2.0 };
        let crop = |image: &DynamicImage, a: Area| image.crop_imm(a.x as u32, a.y as u32, a.w as u32, a.h as u32).to_rgb8();
        for op in [Op::RotateCw, Op::RotateCcw, Op::FlipH, Op::FlipV] {
            // Cropping then transforming must equal transforming then cropping the followed selection.
            let expected = pipeline::apply_ops(DynamicImage::ImageRgb8(crop(&photo, start)), &[op]).to_rgb8();
            let turned = pipeline::apply_ops(photo.clone(), &[op]);
            let moved = follow(start, op, 7.0, 5.0);
            assert_eq!(crop(&turned, moved), expected, "{op:?}");
        }
    }

    #[test]
    fn switching_shapes_back_and_forth_never_shrinks_the_selection() {
        let f = frame(6000.0, 4000.0, 0.0, false);
        let centre = (3000.0, 2000.0);
        let square = f.largest(1.0, centre);
        assert!(close(square.w, 4000.0) && close(square.h, 4000.0), "{square:?}");
        let wide = f.largest(16.0 / 9.0, square.centre());
        assert!(close(wide.w, 6000.0) && close(wide.h, 3375.0), "{wide:?}");
        // Round and round: always the same two frames.
        let mut area = wide;
        for _ in 0..6 {
            area = f.largest(1.0, area.centre());
            assert!(close(area.w, square.w) && close(area.h, square.h), "{area:?}");
            area = f.largest(16.0 / 9.0, area.centre());
            assert!(close(area.w, wide.w) && close(area.h, wide.h), "{area:?}");
        }
        // Portrait and back.
        let tall = f.largest(9.0 / 16.0, area.centre());
        assert!(close(tall.h, 4000.0) && close(tall.w, 2250.0));
        let again = f.largest(16.0 / 9.0, tall.centre());
        assert!(close(again.w, wide.w) && close(again.h, wide.h));
    }

    #[test]
    fn largest_respects_an_off_centre_selection() {
        let f = frame(1000.0, 1000.0, 0.0, false);
        // Centred 100 px from the left edge: the frame can be at most 200 wide.
        let a = f.largest(1.0, (100.0, 500.0));
        assert!(close(a.w, 200.0) && close(a.x, 0.0), "{a:?}");
        // A centre off the photo falls back to the middle.
        let b = f.largest(1.0, (-500.0, 500.0));
        assert!(close(b.w, 1000.0) && close(b.x, 0.0), "{b:?}");
    }

    #[test]
    fn a_selection_cannot_leave_the_photo_unless_empty_space_is_allowed() {
        let strict = frame(1000.0, 500.0, 0.0, false);
        let inside = Area { x: 100.0, y: 100.0, w: 300.0, h: 300.0 };
        let hanging = Area { x: 900.0, y: 100.0, w: 300.0, h: 300.0 };
        assert!(strict.allows(&inside));
        assert!(!strict.allows(&hanging));
        // Moving towards a forbidden spot stops exactly at the edge.
        let stopped = strict.towards(&inside, &hanging);
        assert!(close(stopped.x, 700.0), "{stopped:?}");
        assert!(strict.allows(&stopped));

        let loose = frame(1000.0, 500.0, 0.0, true);
        assert!(loose.allows(&hanging));
        assert_eq!(loose.towards(&inside, &hanging), hanging);
        // "Whole photo" in a square frame: the photo plus bars above and below.
        let whole = loose.whole(1.0);
        assert!(close(whole.w, 1000.0) && close(whole.h, 1000.0) && close(whole.y, -250.0), "{whole:?}");
        assert!(loose.allows(&whole));
    }

    #[test]
    fn a_tilted_photo_keeps_the_selection_inside_its_slanted_edges() {
        let f = frame(1000.0, 1000.0, 45.0, false);
        let (cw, ch) = f.canvas();
        assert!(close(cw, 1414.0) && close(ch, 1414.0));
        // The corners of the canvas are empty; its centre is photo.
        assert!(!f.covered(&Area { x: 0.0, y: 0.0, w: 50.0, h: 50.0 }));
        assert!(f.covered(&Area::around((cw / 2.0, ch / 2.0), 100.0, 100.0)));
        // The largest upright square inside a square turned 45 degrees has side 1000 / sqrt(2).
        let square = f.largest(1.0, (cw / 2.0, ch / 2.0));
        assert!((square.w - 707.1).abs() < 3.0, "{square:?}");
        assert!(f.covered(&square));
        // Growing it is refused, but allowed once empty space is on.
        let bigger = Area::around(square.centre(), 900.0, 900.0);
        let held = f.towards(&square, &bigger);
        assert!((held.w - square.w).abs() < 0.5, "{held:?}");
        assert!(frame(1000.0, 1000.0, 45.0, true).allows(&bigger));
    }

    #[test]
    fn turning_a_cropped_photo_four_times_brings_the_crop_back() {
        let natural = Some((400, 300));
        let start = Edit { ops: vec![], angle: 0.0, crop: Some(CropRect { x: 20, y: 30, w: 100, h: 60 }) };
        let mut edit = start.clone();
        assert!(turn(&mut edit, Op::RotateCw, natural));
        assert_eq!(edit.crop, Some(CropRect { x: 300 - 90, y: 20, w: 60, h: 100 }));
        for _ in 0..3 {
            assert!(turn(&mut edit, Op::RotateCw, natural));
        }
        assert_eq!(edit, start);
        // Without the photo's size a crop can't be carried over, so nothing changes.
        let mut unknown = start.clone();
        assert!(!turn(&mut unknown, Op::RotateCw, None));
        assert_eq!(unknown, start);
        // A photo with no crop needs no size.
        let mut plain = Edit::default();
        assert!(turn(&mut plain, Op::FlipH, None));
        assert_eq!(plain.ops, vec![Op::FlipH]);
    }

    #[test]
    fn built_in_ratios_reduce() {
        assert_eq!(reduce(1920, 1080), (16, 9));
        assert_eq!(reduce(1080, 1080), (1, 1));
    }
}
