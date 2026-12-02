//! Small custom-drawn controls shared by every screen.

use super::theme::{self, mix, Palette};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Painter, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Close,
    Check,
    Ellipsis,
    Crop,
    RotateCw,
    RotateCcw,
    FlipH,
    FlipV,
    Photo,
    Trash,
    ChevronDown,
    ChevronUp,
    Swap,
    Menu,
    Warning,
    Gear,
    Info,
    Angle,
    ChevronLeft,
    ChevronRight,
}

/// Paint `icon` centred in `rect`, drawn on a `size` point grid.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, size: f32, color: Color32) {
    let origin = rect.center() - Vec2::splat(size / 2.0);
    let p = |x: f32, y: f32| origin + vec2(x * size, y * size);
    let stroke = Stroke::new((size / 11.0).clamp(1.3, 2.0), color);
    let line = |points: &[(f32, f32)]| {
        painter.line(points.iter().map(|&(x, y)| p(x, y)).collect(), stroke);
    };
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| -> Vec<Pos2> {
        (0..=20)
            .map(|i| {
                let a = from + (to - from) * i as f32 / 20.0;
                p(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect()
    };
    match icon {
        Icon::Plus => {
            line(&[(0.5, 0.14), (0.5, 0.86)]);
            line(&[(0.14, 0.5), (0.86, 0.5)]);
        }
        Icon::Close => {
            line(&[(0.2, 0.2), (0.8, 0.8)]);
            line(&[(0.8, 0.2), (0.2, 0.8)]);
        }
        Icon::Check => line(&[(0.16, 0.54), (0.4, 0.77), (0.84, 0.26)]),
        Icon::Ellipsis => {
            for x in [0.18, 0.5, 0.82] {
                painter.circle_filled(p(x, 0.5), size * 0.085, color);
            }
        }
        Icon::Crop => {
            line(&[(0.27, 0.04), (0.27, 0.73), (0.96, 0.73)]);
            line(&[(0.04, 0.27), (0.73, 0.27), (0.73, 0.96)]);
        }
        Icon::RotateCw | Icon::RotateCcw => {
            // Three-quarter ring ending in an arrowhead at the top right;
            // mirrored for the counter-clockwise variant.
            let mirror = icon == Icon::RotateCcw;
            let fx = |q: Pos2| if mirror { pos2(2.0 * rect.center().x - q.x, q.y) } else { q };
            let (cx, cy, r) = (0.5f32, 0.54f32, 0.36f32);
            let (from, to) = (40f32.to_radians(), 300f32.to_radians());
            let ring: Vec<Pos2> = arc(cx, cy, r, from, to).into_iter().map(fx).collect();
            painter.line(ring, stroke);
            let tip = (cx + r * to.cos(), cy + r * to.sin());
            // Direction of travel at the tip, then two barbs swept back from it.
            let (tx, ty) = (-to.sin(), to.cos());
            let barb = |turn: f32| {
                let (s, c) = turn.to_radians().sin_cos();
                let (bx, by) = (-(tx * c - ty * s), -(tx * s + ty * c));
                fx(p(tip.0 + bx * 0.3, tip.1 + by * 0.3))
            };
            painter.line(vec![barb(38.0), fx(p(tip.0, tip.1)), barb(-52.0)], stroke);
        }
        Icon::FlipH | Icon::FlipV => {
            let t = |x: f32, y: f32| if icon == Icon::FlipH { p(x, y) } else { p(y, x) };
            painter.line(vec![t(0.5, 0.06), t(0.5, 0.94)], Stroke::new(stroke.width * 0.8, color));
            painter.line(vec![t(0.36, 0.24), t(0.06, 0.78), t(0.36, 0.78), t(0.36, 0.24)], stroke);
            painter.add(egui::Shape::convex_polygon(
                vec![t(0.64, 0.24), t(0.94, 0.78), t(0.64, 0.78)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Photo => {
            let r = Rect::from_min_max(p(0.06, 0.14), p(0.94, 0.86));
            painter.rect_stroke(r, size * 0.14, stroke, StrokeKind::Middle);
            painter.circle_filled(p(0.33, 0.38), size * 0.075, color);
            line(&[(0.1, 0.78), (0.4, 0.52), (0.56, 0.66), (0.7, 0.54), (0.9, 0.74)]);
        }
        Icon::Trash => {
            line(&[(0.1, 0.24), (0.9, 0.24)]);
            line(&[(0.38, 0.24), (0.38, 0.1), (0.62, 0.1), (0.62, 0.24)]);
            line(&[(0.2, 0.24), (0.26, 0.92), (0.74, 0.92), (0.8, 0.24)]);
        }
        Icon::ChevronDown => line(&[(0.22, 0.38), (0.5, 0.66), (0.78, 0.38)]),
        Icon::ChevronUp => line(&[(0.22, 0.62), (0.5, 0.34), (0.78, 0.62)]),
        Icon::Swap => {
            line(&[(0.1, 0.34), (0.9, 0.34)]);
            line(&[(0.7, 0.14), (0.9, 0.34), (0.7, 0.54)]);
            line(&[(0.9, 0.7), (0.1, 0.7)]);
            line(&[(0.3, 0.5), (0.1, 0.7), (0.3, 0.9)]);
        }
        Icon::Menu => {
            let r = Rect::from_min_max(p(0.08, 0.08), p(0.92, 0.92));
            painter.rect_stroke(r, size * 0.16, stroke, StrokeKind::Middle);
            line(&[(0.28, 0.36), (0.72, 0.36)]);
            line(&[(0.28, 0.64), (0.72, 0.64)]);
        }
        Icon::Warning => {
            line(&[(0.5, 0.1), (0.95, 0.88), (0.05, 0.88), (0.5, 0.1)]);
            line(&[(0.5, 0.4), (0.5, 0.62)]);
            painter.circle_filled(p(0.5, 0.75), size * 0.05, color);
        }
        Icon::Gear => {
            // A ring with eight teeth and a hub.
            painter.line(arc(0.5, 0.5, 0.27, 0.0, std::f32::consts::TAU), stroke);
            painter.circle_filled(p(0.5, 0.5), size * 0.08, color);
            for i in 0..6 {
                let a = i as f32 / 6.0 * std::f32::consts::TAU;
                let (sin, cos) = a.sin_cos();
                painter.line_segment(
                    [p(0.5 + 0.29 * cos, 0.5 + 0.29 * sin), p(0.5 + 0.47 * cos, 0.5 + 0.47 * sin)],
                    Stroke::new(stroke.width * 2.1, color),
                );
            }
        }
        Icon::Info => {
            painter.line(arc(0.5, 0.5, 0.44, 0.0, std::f32::consts::TAU), Stroke::new(stroke.width * 0.85, color));
            painter.circle_filled(p(0.5, 0.29), size * 0.07, color);
            painter.line_segment([p(0.5, 0.45), p(0.5, 0.74)], stroke);
        }
        Icon::Angle => {
            // Two arms of an angle with an arc between them.
            line(&[(0.92, 0.84), (0.1, 0.84), (0.66, 0.14)]);
            painter.line(arc(0.1, 0.84, 0.42, -0.9, 0.0), Stroke::new(stroke.width * 0.85, color));
        }
        Icon::ChevronLeft => line(&[(0.62, 0.22), (0.34, 0.5), (0.62, 0.78)]),
        Icon::ChevronRight => line(&[(0.38, 0.22), (0.66, 0.5), (0.38, 0.78)]),
    }
}

/// One line of text cut off with an ellipsis at `max_width`.
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// Roughly cubic-bezier(0.23, 1, 0.32, 1): a fast start and a long, soft
/// landing. Used for anything that appears or responds to a press.
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(5)
}

/// Eased 0..1 value following `on`.
pub fn animate(ctx: &egui::Context, id: egui::Id, on: bool, seconds: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, seconds, ease_out)
}

fn hover_t(ui: &Ui, response: &Response) -> f32 {
    ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), 0.12)
}

/// Pressable things shrink to 97% while held, which makes clicks feel physical.
fn pressed_rect(ui: &Ui, response: &Response, rect: Rect) -> Rect {
    let t = animate(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on(), 0.12);
    Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.03 * t))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub struct Btn<'a> {
    text: &'a str,
    kind: Kind,
    icon: Option<Icon>,
    full_width: bool,
    enabled: bool,
    height: f32,
    min_width: f32,
}

impl<'a> Btn<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, kind: Kind::Secondary, icon: None, full_width: false, enabled: true, height: 30.0, min_width: 0.0 }
    }
    pub fn primary(text: &'a str) -> Self {
        Self { kind: Kind::Primary, ..Self::new(text) }
    }
    pub fn ghost(text: &'a str) -> Self {
        Self { kind: Kind::Ghost, ..Self::new(text) }
    }
    pub fn danger(text: &'a str) -> Self {
        Self { kind: Kind::Danger, ..Self::new(text) }
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let p = Palette::of(ui);
        let font = if self.kind == Kind::Primary { theme::bold(theme::BODY) } else { theme::font(theme::BODY) };
        let galley = ui.painter().layout_no_wrap(self.text.to_owned(), font, Color32::PLACEHOLDER);
        let icon_w = if self.icon.is_some() { 14.0 + if self.text.is_empty() { 0.0 } else { 7.0 } } else { 0.0 };
        let pad = if self.kind == Kind::Ghost { 9.0 } else { 14.0 };
        let mut width = (galley.size().x + icon_w + pad * 2.0).max(self.min_width);
        if self.full_width {
            width = ui.available_width();
        }
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(vec2(width, self.height), sense);
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let t = if self.enabled { hover_t(ui, &response) } else { 0.0 };
        let (fill, text_color) = match self.kind {
            Kind::Primary => (mix(p.accent, p.accent_hover, t), p.on_accent),
            Kind::Secondary => (mix(p.control, p.control_hover, t), p.text),
            Kind::Ghost => (mix(Color32::TRANSPARENT, p.control, t), p.text),
            Kind::Danger => (mix(p.control, p.control_hover, t), p.danger),
        };
        let fade = if self.enabled { 1.0 } else { 0.4 };
        let body = pressed_rect(ui, &response, rect);
        let radius = CornerRadius::same(if self.height >= 38.0 { 10 } else { 8 });
        let painter = ui.painter();
        painter.rect_filled(body, radius, fill.gamma_multiply(fade));
        let content_w = galley.size().x + icon_w;
        let mut x = body.center().x - content_w / 2.0;
        if let Some(icon) = self.icon {
            let r = Rect::from_min_size(pos2(x, body.center().y - 7.0), Vec2::splat(14.0));
            paint_icon(painter, r, icon, 13.0, text_color.gamma_multiply(fade));
            x += icon_w;
        }
        painter.galley(pos2(x, body.center().y - galley.size().y / 2.0), galley, text_color.gamma_multiply(fade));
        if self.enabled {
            response.clone().on_hover_cursor(CursorIcon::PointingHand);
        }
        response
    }
}

/// Square button holding just an icon.
pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    icon_button_sized(ui, icon, tip, 30.0, false)
}

pub fn icon_button_sized(ui: &mut Ui, icon: Icon, tip: &str, size: f32, filled: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let t = hover_t(ui, &response);
        let base = if filled { p.control } else { Color32::TRANSPARENT };
        let hover = if filled { p.control_hover } else { p.control };
        let body = pressed_rect(ui, &response, rect);
        ui.painter().rect_filled(body, CornerRadius::same(8), mix(base, hover, t));
        paint_icon(ui.painter(), body, icon, (size * 0.47).min(16.0), mix(p.text2, p.text, t));
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tip.is_empty() { response } else { response.on_hover_text(tip) }
}

/// Square icon button that stays highlighted while its mode is on.
pub fn icon_button_toggle(ui: &mut Ui, icon: Icon, tip: &str, size: f32, on: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover = hover_t(ui, &response);
        let t = animate(ui.ctx(), response.id.with("on"), on, 0.14);
        let body = pressed_rect(ui, &response, rect);
        ui.painter().rect_filled(body, CornerRadius::same(8), mix(mix(p.control, p.control_hover, hover), p.accent, t));
        paint_icon(ui.painter(), body, icon, (size * 0.47).min(16.0), mix(mix(p.text2, p.text, hover), p.on_accent, t));
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tip.is_empty() { response } else { response.on_hover_text(tip) }
}

/// Segmented control with an optional fixed width and a hover explanation per
/// segment. Returns true when the selection changed.
pub fn segmented_with(
    ui: &mut Ui,
    id_salt: &str,
    labels: &[&str],
    tips: &[&str],
    selected: &mut usize,
    width: Option<f32>,
) -> bool {
    let p = Palette::of(ui);
    let id = ui.make_persistent_id(id_salt);
    let height = 30.0;
    let width = width.unwrap_or_else(|| ui.available_width());
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let n = labels.len().max(1) as f32;
    let inner = rect.shrink(2.0);
    let seg_w = inner.width() / n;
    let mut changed = false;

    ui.painter().rect_filled(rect, CornerRadius::same(8), p.control);
    let target = inner.left() + seg_w * *selected as f32;
    // Don't animate from x=0 on the first frame.
    let first = ui.ctx().data_mut(|d| !std::mem::replace(d.get_temp_mut_or_default::<bool>(id), true));
    let x = if first {
        ui.ctx().animate_value_with_time(id.with("x"), target, 0.0)
    } else {
        ui.ctx().animate_value_with_time(id.with("x"), target, 0.16)
    };
    let thumb = Rect::from_min_size(pos2(x, inner.top()), vec2(seg_w, inner.height()));
    let thumb_fill = if p.dark { Color32::from_rgb(99, 99, 104) } else { Color32::WHITE };
    ui.painter().rect_filled(thumb.translate(vec2(0.0, 1.0)), CornerRadius::same(6), Color32::from_black_alpha(22));
    ui.painter().rect_filled(thumb, CornerRadius::same(6), thumb_fill);

    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(inner.left() + seg_w * i as f32, inner.top()), vec2(seg_w, inner.height()));
        let response = ui.interact(seg, id.with(i), Sense::click());
        if response.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let active = *selected == i;
        let color = if active { p.text } else { mix(p.text2, p.text, hover_t(ui, &response)) };
        let font = if active { theme::bold(12.5) } else { theme::font(12.5) };
        ui.painter().text(seg.center(), Align2::CENTER_CENTER, label, font, color);
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if let Some(text) = tips.get(i) {
            tip_anchored(response, text, egui::RectAlign::LEFT_START, rect);
        }
    }
    changed
}

/// Checkbox with its label. The whole row is the click target.
pub fn check_row(ui: &mut Ui, label: &str, on: &mut bool) -> Response {
    let p = Palette::of(ui);
    let width = ui.available_width();
    let galley = elided(ui, label, theme::font(theme::BODY), p.text, width - 28.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = animate(ui.ctx(), response.id.with("on"), *on, 0.16);
        let hover = hover_t(ui, &response);
        let square = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(18.0));
        let square = pressed_rect(ui, &response, square);
        let painter = ui.painter();
        let empty = mix(p.bg, p.control, hover);
        painter.rect_filled(square, CornerRadius::same(5), mix(empty, p.accent, t));
        let outline = mix(mix(p.text3, p.text2, hover), p.accent, t);
        painter.rect_stroke(square, CornerRadius::same(5), Stroke::new(1.2, outline), StrokeKind::Inside);
        if t > 0.0 {
            // The tick draws itself in from left to right.
            let at = |x: f32, y: f32| square.min + vec2(x * square.width(), y * square.height());
            let (a, b, c) = (at(0.25, 0.52), at(0.43, 0.70), at(0.76, 0.31));
            let (first, second) = ((b - a).length(), (c - b).length());
            let drawn = t * (first + second);
            let mut points = vec![a];
            if drawn <= first {
                points.push(a + (b - a) * (drawn / first));
            } else {
                points.push(b);
                points.push(b + (c - b) * ((drawn - first) / second));
            }
            painter.line(points, Stroke::new(1.8, p.on_accent));
        }
        painter.galley(pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A checkbox row with an (i) at its right end.
pub fn check_row_info(ui: &mut Ui, label: &str, on: &mut bool, help: &str) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = ui.available_width() - 20.0;
        let row = ui
            .allocate_ui_with_layout(vec2(width, 26.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(width);
                check_row(ui, label, on)
            })
            .inner;
        info(ui, help);
        tip(row, help)
    })
    .inner
}

// ---- tooltips -------------------------------------------------------------

/// How long the pointer must rest before an explanation appears.
const TIP_DELAY: f64 = 3.0;
/// After one explanation was shown, the next ones appear at once for this long.
const TIP_WARM: f64 = 1.2;

#[derive(Clone, Copy, Default)]
struct TipState {
    hovered: Option<(egui::Id, f64)>,
    last_shown: f64,
}

/// Explain a control after the pointer has rested on it for three seconds.
/// Once one explanation is open, moving to a neighbour shows its explanation
/// immediately instead of making the user wait again.
pub fn tip(response: Response, text: &str) -> Response {
    tip_at(response, text, egui::RectAlign::LEFT_START)
}

/// Like [`tip`], preferring a particular side of the control. The explanation
/// goes beside the control rather than over its neighbours.
pub fn tip_at(response: Response, text: &str, side: egui::RectAlign) -> Response {
    let anchor = response.rect;
    tip_anchored(response, text, side, anchor)
}

/// Like [`tip_at`], positioned against `anchor` instead of the hovered
/// control itself (e.g. the whole segmented control rather than one segment).
fn tip_anchored(response: Response, text: &str, side: egui::RectAlign, anchor: Rect) -> Response {
    let ctx = response.ctx.clone();
    let store = egui::Id::unique("delayed-tips");
    let mut state = ctx.data(|d| d.get_temp::<TipState>(store)).unwrap_or_default();
    let now = ctx.input(|i| i.time);
    let resting = response.hovered() && !ctx.input(|i| i.pointer.any_down());
    if resting {
        let since = match state.hovered {
            Some((id, since)) if id == response.id => since,
            _ => now,
        };
        state.hovered = Some((response.id, since));
        let warm = state.last_shown > 0.0 && now - state.last_shown < TIP_WARM;
        if warm || now - since >= TIP_DELAY {
            state.last_shown = now;
            let p = Palette::new(ctx.theme() == egui::Theme::Dark);
            use egui::RectAlign;
            let fallbacks = [RectAlign::LEFT_START, RectAlign::RIGHT_START, RectAlign::TOP_START, RectAlign::BOTTOM_START];
            let mut tooltip =
                egui::Tooltip::always_open(ctx.clone(), response.layer_id, response.id, anchor).gap(10.0).width(240.0);
            tooltip.popup = tooltip.popup.align(side).align_alternatives(&fallbacks);
            tooltip.show(|ui| {
                ui.add(egui::Label::new(egui::RichText::new(text).size(theme::SMALL).color(p.text)).wrap());
            });
            // Keeps `last_shown` fresh while the pointer stays put.
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(TIP_DELAY - (now - since) + 0.02));
        }
    } else if matches!(state.hovered, Some((id, _)) if id == response.id) {
        state.hovered = None;
    }
    ctx.data_mut(|d| d.insert_temp(store, state));
    response
}

// ---- pop-up menus ---------------------------------------------------------

/// A button that shows the current choice and opens a menu of alternatives.
pub fn popup_button(ui: &mut Ui, title: &str, detail: &str) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let t = hover_t(ui, &response);
        let body = pressed_rect(ui, &response, rect);
        ui.painter().rect_filled(body, CornerRadius::same(8), mix(p.control, p.control_hover, t));
        let chevron = Rect::from_center_size(pos2(body.right() - 15.0, body.center().y), Vec2::splat(14.0));
        paint_icon(ui.painter(), chevron, Icon::ChevronDown, 12.0, p.text2);
        let room = body.width() - 12.0 - 30.0;
        let detail = elided(ui, detail, theme::font(theme::SMALL), p.text2, room * 0.55);
        let detail_width = detail.size().x;
        let title = elided(ui, title, theme::font(theme::BODY), p.text, room - detail_width - 10.0);
        ui.painter().galley(pos2(body.left() + 12.0, body.center().y - title.size().y / 2.0), title, p.text);
        ui.painter().galley(
            pos2(body.right() - 30.0 - detail_width, body.center().y - detail.size().y / 2.0),
            detail,
            p.text2,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The menu belonging to `button`. It fades in over 150 ms and closes at once.
pub fn popup_menu<R>(ui: &Ui, button: &Response, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let p = Palette::of(ui);
    let id = egui::Popup::default_response_id(button);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    let t = animate(ui.ctx(), id.with("fade"), open, 0.15);
    let frame = egui::Frame::popup(ui.style())
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(5)
        .multiply_with_opacity(t);
    egui::Popup::menu(button)
        .width(width.max(button.rect.width()))
        .gap(5.0)
        .frame(frame)
        .show(|ui| {
            ui.set_opacity(t);
            ui.spacing_mut().item_spacing.y = 1.0;
            add(ui)
        })
        .map(|inner| inner.inner)
}

/// Identity of `target`'s right-click menu. It changes each time the menu is
/// reopened while already showing (see [`context_menu`]).
fn context_menu_id(target: &Response) -> egui::Id {
    let base = egui::Popup::default_response_id(target);
    let generation: u32 = target.ctx.data(|d| d.get_temp(base.with("generation"))).unwrap_or(0);
    base.with(generation)
}

/// Whether `target`'s right-click menu is showing.
pub fn context_menu_open(target: &Response) -> bool {
    egui::Popup::is_id_open(&target.ctx, context_menu_id(target))
}

/// The menu shown when `target` is right-clicked, opening at the pointer.
pub fn context_menu<R>(ui: &Ui, target: &Response, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let p = Palette::of(ui);
    if target.secondary_clicked() && context_menu_open(target) {
        // Right-clicking again moves the menu to the pointer, as Windows menus do. egui would
        // treat that click as a click outside the open menu and close it, so the reopened menu
        // gets a fresh identity.
        let key = egui::Popup::default_response_id(target).with("generation");
        ui.ctx().data_mut(|d| {
            let generation: u32 = d.get_temp(key).unwrap_or(0);
            d.insert_temp(key, generation.wrapping_add(1));
        });
    }
    let id = context_menu_id(target);
    let open = egui::Popup::is_id_open(ui.ctx(), id) || target.secondary_clicked();
    let t = animate(ui.ctx(), id.with("fade"), open, 0.12);
    let frame = egui::Frame::popup(ui.style())
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.line))
        .inner_margin(5)
        .multiply_with_opacity(t);
    egui::Popup::context_menu(target)
        .id(id)
        .width(width)
        .gap(2.0)
        .frame(frame)
        .show(|ui| {
            ui.set_opacity(t);
            ui.spacing_mut().item_spacing.y = 1.0;
            add(ui)
        })
        .map(|inner| inner.inner)
}

/// One line of a pop-up menu, with a tick when it is the current choice.
pub fn menu_row(ui: &mut Ui, label: &str, detail: &str, selected: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        // No hover animation: menus are scanned quickly and should track the pointer exactly.
        if response.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(6), p.control);
        }
        if selected {
            let tick = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(12.0));
            paint_icon(ui.painter(), tick, Icon::Check, 11.0, p.accent);
        }
        let detail = elided(ui, detail, theme::font(theme::SMALL), p.text2, rect.width() * 0.5);
        let detail_width = detail.size().x;
        let font = if selected { theme::bold(theme::BODY) } else { theme::font(theme::BODY) };
        let label = elided(ui, label, font, p.text, rect.width() - 28.0 - detail_width - 20.0);
        ui.painter().galley(pos2(rect.left() + 28.0, rect.center().y - label.size().y / 2.0), label, p.text);
        ui.painter().galley(
            pos2(rect.right() - 10.0 - detail_width, rect.center().y - detail.size().y / 2.0),
            detail,
            p.text2,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn menu_separator(ui: &mut Ui) {
    ui.add_space(4.0);
    hairline(ui);
    ui.add_space(4.0);
}

/// Slim slider for whole numbers. Returns true while the value changes.
pub fn slider(ui: &mut Ui, value: &mut u8, min: u8, max: u8) -> bool {
    let mut v = *value as f32;
    let changed = slider_f32(ui, &mut v, min as f32, max as f32, 1.0);
    *value = v.round().clamp(min as f32, max as f32) as u8;
    changed
}

/// Slim slider snapping to multiples of `step`. Returns true while the value changes.
pub fn slider_f32(ui: &mut Ui, value: &mut f32, min: f32, max: f32, step: f32) -> bool {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2(rect.width() - 16.0, 4.0));
    let mut changed = false;
    if let Some(pos) = response.interact_pointer_pos() {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let raw = min + t * (max - min);
        let new = ((raw / step).round() * step).clamp(min, max);
        if (new - *value).abs() > f32::EPSILON {
            *value = new;
            changed = true;
        }
    }
    if ui.is_rect_visible(rect) {
        let t = ((*value - min) / (max - min).max(f32::EPSILON)).clamp(0.0, 1.0);
        let x = track.left() + t * track.width();
        // Sliders that cross zero fill from the middle, so "no change" reads as empty.
        let origin = if min < 0.0 && max > 0.0 { track.left() + (-min / (max - min)) * track.width() } else { track.left() };
        let painter = ui.painter();
        painter.rect_filled(track, CornerRadius::same(2), p.control_hover);
        let filled = Rect::from_min_max(pos2(origin.min(x), track.top()), pos2(origin.max(x), track.bottom()));
        painter.rect_filled(filled, CornerRadius::same(2), p.accent);
        let grow = ui.ctx().animate_bool_with_time(response.id.with("grab"), response.dragged(), 0.1);
        let r = 8.0 + grow;
        painter.circle_filled(pos2(x, rect.center().y + 1.0), r, Color32::from_black_alpha(40));
        painter.circle_filled(pos2(x, rect.center().y), r, Color32::WHITE);
        painter.circle_stroke(pos2(x, rect.center().y), r, Stroke::new(0.5, Color32::from_black_alpha(40)));
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
    changed
}

/// Text field for a whole number; empty means zero ("auto").
pub fn number_field(ui: &mut Ui, id_salt: impl egui::AsIdSalt, value: &mut u32, width: f32, hint: &str, max: u32) -> Response {
    let id = ui.make_persistent_id(id_salt);
    let shown = if *value == 0 { String::new() } else { value.to_string() };
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or(shown);
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id.with("edit"))
            .desired_width(width)
            .hint_text(hint)
            .margin(egui::Margin::symmetric(8, 6))
            .align(Align2::CENTER_CENTER),
    );
    if response.changed() {
        text.retain(|c| c.is_ascii_digit());
        text.truncate(6);
        *value = text.parse::<u32>().unwrap_or(0).min(max);
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    response
}

pub fn text_field(ui: &mut Ui, text: &mut String, width: f32, hint: &str) -> Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .desired_width(width)
            .hint_text(hint)
            .margin(egui::Margin::symmetric(8, 6)),
    )
}

/// Small uppercase-free section heading.
pub fn section(ui: &mut Ui, text: &str) {
    let p = Palette::of(ui);
    ui.label(egui::RichText::new(text).font(theme::bold(12.5)).color(p.text2));
}

/// Section heading followed by an (i) that explains the section.
pub fn section_info(ui: &mut Ui, text: &str, help: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        section(ui, text);
        info(ui, help);
    });
}

/// A small (i). Pointing at it shows `help` straight away, without the
/// three-second wait the controls themselves use.
pub fn info(ui: &mut Ui, help: &str) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let t = hover_t(ui, &response);
        paint_icon(ui.painter(), rect, Icon::Info, 13.0, mix(p.text3, p.accent, t));
    }
    if response.hovered() {
        use egui::RectAlign;
        let fallbacks = [RectAlign::LEFT_START, RectAlign::RIGHT_START, RectAlign::BOTTOM_START, RectAlign::TOP_START];
        let mut tooltip =
            egui::Tooltip::always_open(response.ctx.clone(), response.layer_id, response.id, response.rect).gap(8.0).width(250.0);
        tooltip.popup = tooltip.popup.align(RectAlign::LEFT_START).align_alternatives(&fallbacks);
        tooltip.show(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(help).size(theme::SMALL).color(p.text)).wrap());
        });
    }
    response
}

/// What a shape tile shows above its label.
#[derive(Clone, Copy, PartialEq)]
pub enum TileGlyph {
    /// A rectangle with these proportions.
    Ratio(f32),
    /// A dashed square: any shape.
    Free,
    Icon(Icon),
}

/// Fixed-size square button with a small picture and a label, used for crop shapes.
pub fn tile(ui: &mut Ui, size: f32, label: &str, glyph: TileGlyph, selected: bool) -> Response {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let hover = hover_t(ui, &response);
        let on = animate(ui.ctx(), response.id.with("on"), selected, 0.14);
        let body = pressed_rect(ui, &response, rect);
        let fill = mix(mix(p.control, p.control_hover, hover), p.accent, on);
        let color = mix(p.text, p.on_accent, on);
        let soft = mix(p.text2, p.on_accent, on);
        ui.painter().rect_filled(body, CornerRadius::same(10), fill);
        let picture = Rect::from_center_size(body.center() - vec2(0.0, size * 0.13), Vec2::splat(size * 0.4));
        match glyph {
            TileGlyph::Ratio(ratio) => {
                let ratio = ratio.clamp(0.4, 2.5);
                let (w, h) = if ratio >= 1.0 { (picture.width(), picture.width() / ratio) } else { (picture.height() * ratio, picture.height()) };
                let shape = Rect::from_center_size(picture.center(), vec2(w, h));
                ui.painter().rect_stroke(shape, CornerRadius::same(2), Stroke::new(1.5, soft), StrokeKind::Inside);
            }
            TileGlyph::Free => dashed_rect(ui.painter(), picture.shrink(1.0), 2.0, Stroke::new(1.4, soft)),
            TileGlyph::Icon(icon) => paint_icon(ui.painter(), picture, icon, size * 0.34, soft),
        }
        let font = if selected { theme::bold(11.5) } else { theme::font(11.5) };
        let galley = elided(ui, label, font, color, size - 8.0);
        ui.painter().galley(
            pos2(body.center().x - galley.size().x / 2.0, body.bottom() - size * 0.14 - galley.size().y),
            galley,
            color,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn caption(ui: &mut Ui, text: &str) {
    let p = Palette::of(ui);
    ui.add(egui::Label::new(egui::RichText::new(text).size(theme::SMALL).color(p.text2)).wrap());
}

/// Text that behaves like a link.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let color = Palette::of(ui).accent;
    link_colored(ui, text, color)
}

pub fn link_colored(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let response =
        ui.add(egui::Label::new(egui::RichText::new(text).size(theme::SMALL).color(color)).sense(Sense::click()));
    if response.hovered() {
        let y = response.rect.bottom() - 1.0;
        ui.painter().line_segment(
            [pos2(response.rect.left(), y), pos2(response.rect.right(), y)],
            Stroke::new(1.0, color),
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn hairline(ui: &mut Ui) {
    let p = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, p.line);
}

/// Dashed rounded rectangle (drop zone outline).
pub fn dashed_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    let mut points = Vec::new();
    let corners = [
        (rect.right() - radius, rect.top() + radius, -0.25),
        (rect.right() - radius, rect.bottom() - radius, 0.0),
        (rect.left() + radius, rect.bottom() - radius, 0.25),
        (rect.left() + radius, rect.top() + radius, 0.5),
    ];
    for (cx, cy, start) in corners {
        for i in 0..=8 {
            let a = (start + 0.25 * i as f32 / 8.0) * std::f32::consts::TAU;
            points.push(pos2(cx + radius * a.cos(), cy + radius * a.sin()));
        }
    }
    points.push(points[0]);
    painter.extend(egui::Shape::dashed_line(&points, stroke, 7.0, 6.0));
}
