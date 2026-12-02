//! Colours, fonts and egui style.

use crate::core::config::ThemeChoice;
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Main content background.
    pub bg: Color32,
    /// Sidebar / secondary surface.
    pub surface: Color32,
    /// Raised elements such as menus and cards.
    pub raised: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    pub line: Color32,
    /// Resting fill of controls (fields, chips, segmented track).
    pub control: Color32,
    pub control_hover: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub success: Color32,
    /// Background behind photos.
    pub well: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let rgb = Color32::from_rgb;
        if dark {
            Self {
                dark,
                bg: rgb(28, 28, 30),
                surface: rgb(36, 36, 38),
                raised: rgb(50, 50, 53),
                text: rgb(245, 245, 247),
                text2: rgb(165, 165, 172),
                text3: rgb(110, 110, 118),
                line: rgb(56, 56, 60),
                control: rgb(58, 58, 62),
                control_hover: rgb(70, 70, 75),
                accent: rgb(10, 132, 255),
                accent_hover: rgb(50, 152, 255),
                accent_soft: rgb(24, 52, 86),
                on_accent: Color32::WHITE,
                danger: rgb(255, 105, 97),
                success: rgb(48, 209, 88),
                well: rgb(20, 20, 22),
            }
        } else {
            Self {
                dark,
                bg: rgb(255, 255, 255),
                surface: rgb(246, 246, 248),
                raised: rgb(255, 255, 255),
                text: rgb(29, 29, 31),
                text2: rgb(108, 108, 114),
                text3: rgb(160, 160, 166),
                line: rgb(226, 226, 231),
                control: rgb(234, 234, 238),
                control_hover: rgb(224, 224, 229),
                accent: rgb(0, 113, 227),
                accent_hover: rgb(0, 102, 208),
                accent_soft: rgb(229, 241, 255),
                on_accent: Color32::WHITE,
                danger: rgb(215, 0, 21),
                success: rgb(36, 138, 61),
                well: rgb(240, 240, 243),
            }
        }
    }

    pub fn of(ui: &egui::Ui) -> Self {
        Self::new(ui.visuals().dark_mode)
    }
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, semibold())
}

pub const BODY: f32 = 13.5;
pub const SMALL: f32 = 12.0;

/// Linear blend between two colours (`t` in 0..=1).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

fn read_first(candidates: &[std::path::PathBuf]) -> Option<Vec<u8>> {
    candidates.iter().find_map(|p| std::fs::read(p).ok())
}

/// Use the system UI font (Segoe UI on Windows) so nothing has to be bundled.
pub fn install_fonts(ctx: &egui::Context) {
    use std::path::PathBuf;
    let mut regular: Vec<PathBuf> = Vec::new();
    let mut strong: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
        regular.push(fonts.join("segoeui.ttf"));
        strong.push(fonts.join("seguisb.ttf"));
        strong.push(fonts.join("segoeuib.ttf"));
    } else {
        for dir in ["/usr/share/fonts/opentype/inter", "/usr/share/fonts/truetype/inter", "/usr/share/fonts/inter"] {
            regular.push(PathBuf::from(dir).join("Inter-Regular.otf"));
            regular.push(PathBuf::from(dir).join("Inter-Regular.ttf"));
            strong.push(PathBuf::from(dir).join("Inter-SemiBold.otf"));
            strong.push(PathBuf::from(dir).join("Inter-SemiBold.ttf"));
        }
        regular.push("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into());
        strong.push("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into());
    }

    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut strong_family = fallback.clone();
    if let Some(data) = read_first(&regular) {
        fonts.font_data.insert("ui".into(), egui::FontData::from_owned(data).into());
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
        strong_family.insert(0, "ui".into());
    }
    if let Some(data) = read_first(&strong) {
        fonts.font_data.insert("ui-strong".into(), egui::FontData::from_owned(data).into());
        strong_family.insert(0, "ui-strong".into());
    }
    fonts.families.insert(semibold(), strong_family);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_theme(match choice {
        ThemeChoice::System => egui::ThemePreference::System,
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
    });
    for theme in [Theme::Light, Theme::Dark] {
        let p = Palette::new(theme == Theme::Dark);
        ctx.style_mut_of(theme, |style| style_for(style, &p));
    }
}

fn style_for(style: &mut egui::Style, p: &Palette) {
    style.text_styles = [
        (TextStyle::Heading, bold(20.0)),
        (TextStyle::Body, font(BODY)),
        (TextStyle::Button, font(BODY)),
        (TextStyle::Small, font(SMALL)),
        (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
    ]
    .into();
    style.animation_time = 0.14;
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.5;

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 8.0);
    s.button_padding = egui::vec2(12.0, 6.0);
    s.interact_size = egui::vec2(32.0, 30.0);
    s.menu_margin = egui::Margin::same(6);
    s.combo_height = 320.0;
    s.scroll.bar_width = 8.0;
    s.scroll.floating = true;

    let v = &mut style.visuals;
    v.dark_mode = p.dark;
    v.override_text_color = Some(p.text);
    v.panel_fill = p.bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.control;
    v.text_edit_bg_color = Some(p.control);
    v.faint_bg_color = p.surface;
    v.hyperlink_color = p.accent;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = mix(p.accent, p.bg, if p.dark { 0.45 } else { 0.72 });
    v.selection.stroke = Stroke::new(1.5, p.accent);
    v.button_frame = true;
    v.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }),
    };
    v.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 140 } else { 55 }),
    };

    let radius = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.bg;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.control;
    w.inactive.weak_bg_fill = p.control;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;
    w.inactive.expansion = 0.0;

    w.hovered.bg_fill = p.control_hover;
    w.hovered.weak_bg_fill = p.control_hover;
    w.hovered.bg_stroke = Stroke::NONE;
    w.hovered.fg_stroke = Stroke::new(1.0, p.text);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = p.control_hover;
    w.active.weak_bg_fill = p.control_hover;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0, p.text);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open.bg_fill = p.control_hover;
    w.open.weak_bg_fill = p.control_hover;
    w.open.bg_stroke = Stroke::NONE;
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = radius;
}
