//! The crop editor: drag handles, fixed shapes, exact pixel sizes, rotate and flip.

use super::theme::{self, Palette};
use super::thumbs::to_color_image;
use super::widgets::{self, Btn, Icon};
use crate::core::config::{Config, Preset, ResizeMode};
use crate::core::pipeline::{self, CropRect, Edit, Op};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, Ui};
use image::DynamicImage;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

const PREVIEW_SIZE: u32 = 2048;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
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
}

pub enum Event {
    Cancel,
    Done(Edit),
    /// Leave the quick-crop flow and show the full window.
    MoreOptions(Edit),
}

type Preview = Result<(DynamicImage, (u32, u32)), String>;

pub struct CropEditor {
    pub item_id: u64,
    pub name: String,
    ops: Vec<Op>,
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
    touched: bool,
    drag: Option<Drag>,
    /// Exact output size picked through a preset (used by quick crop).
    pub resize_to: Option<(u32, u32)>,
    pub resize_name: String,
}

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

impl CropEditor {
    pub fn open(ctx: &egui::Context, item_id: u64, path: PathBuf, name: String, edit: &Edit) -> Self {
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
        Self {
            item_id,
            name,
            ops: edit.ops.clone(),
            natural: None,
            area: Area { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
            initial_crop: edit.crop,
            base: None,
            texture: None,
            rx,
            error: None,
            shape: Shape::Free,
            shape_key: "Free".into(),
            touched: edit.crop.is_some(),
            drag: None,
            resize_to: None,
            resize_name: String::new(),
        }
    }

    fn swapped(&self) -> bool {
        Edit { ops: self.ops.clone(), crop: None }.swaps_axes()
    }

    /// Size of the photo as shown (after rotation).
    fn dims(&self) -> (f64, f64) {
        let (w, h) = self.natural.unwrap_or((1, 1));
        if self.swapped() { (h as f64, w as f64) } else { (w as f64, h as f64) }
    }

    fn full(&self) -> Area {
        let (w, h) = self.dims();
        Area { x: 0.0, y: 0.0, w, h }
    }

    fn ratio(&self) -> Option<f64> {
        match self.shape {
            Shape::Free => None,
            Shape::Original => {
                let (w, h) = self.dims();
                Some(w / h)
            }
            Shape::Fixed(w, h) => Some(w as f64 / h as f64),
        }
    }

    fn rounded(&self) -> CropRect {
        let (fw, fh) = self.dims();
        let (fw, fh) = (fw as u32, fh as u32);
        let w = (self.area.w.round() as u32).clamp(1, fw);
        let h = (self.area.h.round() as u32).clamp(1, fh);
        CropRect { x: (self.area.x.round() as u32).min(fw - w), y: (self.area.y.round() as u32).min(fh - h), w, h }
    }

    pub fn edit(&self) -> Edit {
        let (fw, fh) = self.dims();
        let c = self.rounded();
        let whole = c.x == 0 && c.y == 0 && c.w == fw as u32 && c.h == fh as u32;
        Edit { ops: self.ops.clone(), crop: (!whole && self.natural.is_some()).then_some(c) }
    }

    /// Pixel size the crop produces.
    pub fn crop_size(&self) -> (u32, u32) {
        let c = self.rounded();
        (c.w, c.h)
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
                if let Some(c) = self.initial_crop.take() {
                    let (fw, fh) = self.dims();
                    let c = pipeline::clamp_crop(c, fw as u32, fh as u32);
                    self.area = Area { x: c.x as f64, y: c.y as f64, w: c.w as f64, h: c.h as f64 };
                }
                self.rebuild_texture(ctx);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Apply the current shape to the selection.
    fn apply_shape(&mut self) {
        let Some(ratio) = self.ratio() else { return };
        let bounds = if self.touched { self.area } else { self.full() };
        let (mut w, mut h) = (bounds.w, bounds.w / ratio);
        if h > bounds.h {
            h = bounds.h;
            w = h * ratio;
        }
        let (cx, cy) = (bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
        self.area = Area { x: cx - w / 2.0, y: cy - h / 2.0, w, h };
        self.keep_inside();
    }

    fn keep_inside(&mut self) {
        let (fw, fh) = self.dims();
        let a = &mut self.area;
        a.w = a.w.clamp(1.0, fw);
        a.h = a.h.clamp(1.0, fh);
        a.x = a.x.clamp(0.0, fw - a.w);
        a.y = a.y.clamp(0.0, fh - a.h);
    }

    fn set_shape(&mut self, key: &str, shape: Shape) {
        self.shape = shape;
        self.shape_key = key.to_owned();
        self.resize_to = None;
        self.resize_name.clear();
        self.apply_shape();
    }

    fn set_size(&mut self, width: Option<u32>, height: Option<u32>) {
        let (fw, fh) = self.dims();
        let ratio = self.ratio();
        let (mut w, mut h) = (self.area.w, self.area.h);
        if let Some(v) = width {
            w = (v as f64).clamp(1.0, fw);
            if let Some(r) = ratio {
                h = w / r;
            }
        }
        if let Some(v) = height {
            h = (v as f64).clamp(1.0, fh);
            if let Some(r) = ratio {
                w = h * r;
            }
        }
        if let Some(r) = ratio {
            if w > fw {
                w = fw;
                h = w / r;
            }
            if h > fh {
                h = fh;
                w = h * r;
            }
        }
        let (cx, cy) = (self.area.x + self.area.w / 2.0, self.area.y + self.area.h / 2.0);
        self.area = Area { x: cx - w / 2.0, y: cy - h / 2.0, w, h };
        self.keep_inside();
        self.touched = true;
    }

    fn transform(&mut self, ctx: &egui::Context, op: Op) {
        let (fw, fh) = self.dims();
        self.area = follow(self.area, op, fw, fh);
        if matches!(op, Op::RotateCw | Op::RotateCcw) {
            if let Shape::Fixed(w, h) = self.shape {
                self.shape = Shape::Fixed(h, w);
            }
        }
        self.ops.push(op);
        simplify(&mut self.ops);
        self.keep_inside();
        self.rebuild_texture(ctx);
    }

    fn reset(&mut self, ctx: &egui::Context) {
        self.ops.clear();
        self.shape = Shape::Free;
        self.shape_key = "Free".into();
        self.resize_to = None;
        self.resize_name.clear();
        self.touched = false;
        self.area = self.full();
        self.rebuild_texture(ctx);
    }

    fn is_pristine(&self) -> bool {
        self.ops.is_empty() && self.area == self.full() && self.shape == Shape::Free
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
        let (fw, fh) = self.dims();
        let s = drag.start;
        let min = 8.0f64.min(fw).min(fh);
        let (px, py) = (px.clamp(0.0, fw), py.clamp(0.0, fh));
        self.area = match drag.grip {
            Grip::Move => Area {
                x: (s.x + px - drag.origin.0).clamp(0.0, fw - s.w),
                y: (s.y + py - drag.origin.1).clamp(0.0, fh - s.h),
                ..s
            },
            Grip::Edge(hx, hy) => {
                // The opposite side stays put.
                let ax = if hx < 0 { s.x + s.w } else { s.x };
                let ay = if hy < 0 { s.y + s.h } else { s.y };
                let room_w = if hx < 0 { ax } else { fw - ax };
                let room_h = if hy < 0 { ay } else { fh - ay };
                let want_w = ((px - ax) * hx as f64).max(min);
                let want_h = ((py - ay) * hy as f64).max(min);
                match self.ratio() {
                    None => {
                        let w = if hx != 0 { want_w.min(room_w) } else { s.w };
                        let h = if hy != 0 { want_h.min(room_h) } else { s.h };
                        Area {
                            x: if hx < 0 { ax - w } else { s.x },
                            y: if hy < 0 { ay - h } else { s.y },
                            w,
                            h,
                        }
                    }
                    Some(r) if hx != 0 && hy != 0 => {
                        let w = want_w.max(want_h * r).min(room_w).min(room_h * r).max(1.0);
                        let h = w / r;
                        Area { x: if hx < 0 { ax - w } else { ax }, y: if hy < 0 { ay - h } else { ay }, w, h }
                    }
                    Some(r) if hx != 0 => {
                        // Side handle: grow evenly up and down around the centre.
                        let cy = s.y + s.h / 2.0;
                        let room_h = 2.0 * cy.min(fh - cy);
                        let w = want_w.min(room_w).min(room_h * r).max(1.0);
                        let h = w / r;
                        Area { x: if hx < 0 { ax - w } else { ax }, y: cy - h / 2.0, w, h }
                    }
                    Some(r) => {
                        let cx = s.x + s.w / 2.0;
                        let room_w = 2.0 * cx.min(fw - cx);
                        let h = want_h.min(room_h).min(room_w / r).max(1.0);
                        let w = h * r;
                        Area { x: cx - w / 2.0, y: if hy < 0 { ay - h } else { ay }, w, h }
                    }
                }
            }
        };
        self.touched = true;
    }

    fn canvas(&mut self, ui: &mut Ui, rect: Rect, note: &str) {
        let p = Palette::of(ui);
        let response = ui.interact(rect, ui.scope_id().with("crop-canvas"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, p.well);

        if let Some(error) = &self.error {
            painter.text(rect.center(), Align2::CENTER_CENTER, format!("Couldn't open this photo\n{error}"), theme::font(13.0), p.text2);
            return;
        }
        let Some(texture) = &self.texture else {
            let spinner = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
            ui.put(spinner, egui::Spinner::new().color(p.text3));
            return;
        };

        let (fw, fh) = self.dims();
        let avail = Rect::from_min_max(rect.min + vec2(32.0, 32.0), rect.max - vec2(32.0, 56.0));
        let scale = (avail.width() as f64 / fw).min(avail.height() as f64 / fh).max(1e-6);
        let shown = Rect::from_center_size(avail.center(), vec2((fw * scale) as f32, (fh * scale) as f32));
        let to_screen = |x: f64, y: f64| shown.min + vec2((x * scale) as f32, (y * scale) as f32);
        let to_image = |pos: Pos2| (((pos.x - shown.left()) as f64) / scale, ((pos.y - shown.top()) as f64) / scale);

        // Fade the photo in rather than popping.
        let appear = ui.ctx().animate_bool_with_time(ui.scope_id().with("crop-appear"), true, 0.18);
        painter.image(
            texture.id(),
            shown,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(appear),
        );

        let crop_rect = |a: Area| Rect::from_min_max(to_screen(a.x, a.y), to_screen(a.x + a.w, a.y + a.h));
        let hovered = response.hover_pos().and_then(|pos| Self::grip_at(pos, crop_rect(self.area)));
        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(grip) = Self::grip_at(pos, crop_rect(self.area)) {
                    self.drag = Some(Drag { grip, start: self.area, origin: to_image(pos) });
                }
            }
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let (x, y) = to_image(pos);
                self.drag_to(x, y);
            }
        }
        if response.drag_stopped() {
            self.drag = None;
            let c = self.rounded();
            if self.ratio().is_none() {
                self.area = Area { x: c.x as f64, y: c.y as f64, w: c.w as f64, h: c.h as f64 };
            }
        }
        if response.double_clicked() {
            self.touched = false;
            self.area = self.full();
            self.apply_shape();
        }
        if let Some(grip) = self.drag.as_ref().map(|d| d.grip).or(hovered) {
            ui.ctx().set_cursor_icon(Self::cursor_for(grip));
        }

        let crop = crop_rect(self.area);
        let shade = Color32::from_black_alpha(if p.dark { 170 } else { 150 }).gamma_multiply(appear);
        for part in [
            Rect::from_min_max(shown.min, pos2(shown.right(), crop.top())),
            Rect::from_min_max(pos2(shown.left(), crop.bottom()), shown.max),
            Rect::from_min_max(pos2(shown.left(), crop.top()), pos2(crop.left(), crop.bottom())),
            Rect::from_min_max(pos2(crop.right(), crop.top()), pos2(shown.right(), crop.bottom())),
        ] {
            if part.is_positive() {
                painter.rect_filled(part, 0.0, shade);
            }
        }

        // Rule-of-thirds guides only while adjusting.
        let guides = ui.ctx().animate_bool_with_time(ui.scope_id().with("crop-guides"), self.drag.is_some(), 0.15);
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
        painter.rect_stroke(crop, 0.0, Stroke::new(1.0, Color32::from_white_alpha(230)), egui::StrokeKind::Inside);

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

        // Size readout under the photo.
        let (w, h) = self.crop_size();
        let label = if note.is_empty() { format!("{w} × {h} px") } else { format!("{w} × {h} px  ·  {note}") };
        let galley = painter.layout_no_wrap(label, theme::font(12.0), p.text);
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 28.0), galley.size() + vec2(22.0, 10.0));
        painter.rect_filled(pill, CornerRadius::same(13), p.raised);
        painter.rect_stroke(pill, CornerRadius::same(13), Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
        painter.galley(pill.center() - galley.size() / 2.0, galley, p.text);
    }

    // ---- sidebar ----------------------------------------------------------

    fn preset_shapes(cfg: &Config) -> Vec<&Preset> {
        cfg.presets
            .iter()
            .filter(|preset| match preset.spec.mode {
                ResizeMode::Fill => preset.spec.is_valid(),
                // Plain ratios duplicate the built-in chips.
                ResizeMode::Ratio => {
                    preset.spec.is_valid()
                        && !BUILT_IN.iter().any(|(_, s)| match s {
                            Shape::Fixed(w, h) => {
                                reduce(*w, *h) == reduce(preset.spec.width, preset.spec.height)
                                    || reduce(*h, *w) == reduce(preset.spec.width, preset.spec.height)
                            }
                            _ => false,
                        })
                }
                _ => false,
            })
            .collect()
    }

    fn sidebar(&mut self, ui: &mut Ui, cfg: &Config, quick: bool, destination: &str, busy: bool) -> Option<Event> {
        let p = Palette::of(ui);
        let mut event = None;
        let ready = self.texture.is_some();

        egui::Panel::bottom("crop-actions")
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 12, bottom: 18 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                if quick {
                    widgets::caption(ui, destination);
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
                        if widgets::link(ui, "More resize options…").clicked() {
                            event = Some(Event::MoreOptions(self.edit()));
                        }
                    });
                }
            });

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 18, bottom: 8 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(egui::RichText::new("Crop").font(theme::bold(18.0)));
                let name = widgets::elided(ui, &self.name, theme::font(theme::SMALL), p.text2, ui.available_width());
                ui.label(name);
                ui.add_space(14.0);

                ui.add_enabled_ui(ready, |ui| {
                    widgets::section(ui, "Shape");
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for (label, shape) in BUILT_IN {
                            if widgets::chip(ui, label, self.shape_key == *label).clicked() {
                                self.set_shape(label, *shape);
                            }
                        }
                        for preset in Self::preset_shapes(cfg) {
                            let key = format!("preset:{}", preset.id);
                            let response = widgets::chip(ui, &preset.name, self.shape_key == key)
                                .on_hover_text(preset.spec.describe());
                            if response.clicked() {
                                let (w, h) = (preset.spec.width, preset.spec.height);
                                self.set_shape(&key, Shape::Fixed(w, h));
                                if preset.spec.mode == ResizeMode::Fill {
                                    self.resize_to = Some((w, h));
                                    self.resize_name = preset.name.clone();
                                }
                            }
                        }
                    });
                    if let Shape::Fixed(w, h) = self.shape {
                        if w != h && self.resize_to.is_none() {
                            ui.add_space(2.0);
                            let label = if w > h { "Make portrait" } else { "Make landscape" };
                            if Btn::ghost(label).icon(Icon::Swap).height(26.0).show(ui).clicked() {
                                self.shape = Shape::Fixed(h, w);
                                self.apply_shape();
                            }
                        }
                    }

                    ui.add_space(14.0);
                    widgets::section(ui, "Size");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (fw, fh) = self.dims();
                        let (mut w, mut h) = if ready { self.crop_size() } else { (0, 0) };
                        if widgets::number_field(ui, "crop-w", &mut w, 68.0, "W", fw as u32).changed() && w > 0 {
                            self.set_size(Some(w), None);
                        }
                        ui.label(egui::RichText::new("×").color(p.text3));
                        if widgets::number_field(ui, "crop-h", &mut h, 68.0, "H", fh as u32).changed() && h > 0 {
                            self.set_size(None, Some(h));
                        }
                        ui.label(egui::RichText::new("px").color(p.text2));
                    });

                    ui.add_space(14.0);
                    widgets::section(ui, "Rotate & flip");
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let ctx = ui.ctx().clone();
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
                    });

                    if !self.is_pristine() {
                        ui.add_space(10.0);
                        if widgets::link(ui, "Reset").clicked() {
                            let ctx = ui.ctx().clone();
                            self.reset(&ctx);
                        }
                    }
                });
            });
        });
        event
    }

    /// Draw the editor over the whole window.
    pub fn show(&mut self, ui: &mut Ui, cfg: &Config, quick: bool, destination: &str, busy: bool) -> Option<Event> {
        self.poll(ui.ctx());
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
                event = self.sidebar(ui, cfg, quick, destination, busy);
            });

        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            let note = match (quick, self.resize_to) {
                (true, Some((w, h))) => format!("saves as {w} × {h}"),
                _ => String::new(),
            };
            self.canvas(ui, rect, &note);
        });

        if !busy && event.is_none() && !typing && !ui.ctx().text_edit_focused() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                event = Some(Event::Cancel);
            } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.texture.is_some() {
                event = Some(Event::Done(self.edit()));
            }
        }
        event
    }
}

/// Where a selection ends up when the `fw` x `fh` photo under it is rotated or flipped.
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
    fn built_in_ratios_reduce() {
        assert_eq!(reduce(1920, 1080), (16, 9));
        assert_eq!(reduce(1080, 1080), (1, 1));
    }
}
