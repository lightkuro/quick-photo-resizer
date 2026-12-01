//! Preset manager and settings sheets.

use super::theme::{self, Palette};
use super::widgets::{self, Btn, Icon};
use crate::core::config::{
    Config, Conflict, FileOutput, FolderOutput, Preset, ResizeMode, ResizeSpec, ThemeChoice, MAX_PINNED,
};
use crate::shell;
use eframe::egui::{self, vec2, Ui};

const MODES: &[(ResizeMode, &str)] = &[
    (ResizeMode::Fit, "Fit inside"),
    (ResizeMode::Fill, "Crop to exact size"),
    (ResizeMode::Stretch, "Stretch to exact size"),
    (ResizeMode::Pad, "Exact size with bars"),
    (ResizeMode::Ratio, "Crop to shape"),
    (ResizeMode::Percent, "Scale by percent"),
    (ResizeMode::Original, "Keep original size"),
];

/// Identifier that drives the sheet fade; the app resets it while no sheet is open.
pub fn sheet_fade_id() -> egui::Id {
    egui::Id::unique("sheet-fade")
}

fn sheet<R>(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let p = Palette::new(ctx.theme() == egui::Theme::Dark);
    // Sheets are occasional, so they get a short entrance; closing is immediate.
    let t = widgets::animate(ctx, sheet_fade_id(), true, 0.2);
    let frame = egui::Frame::new()
        .fill(p.raised)
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(14)
        .shadow(ctx.style_of(ctx.theme()).visuals.window_shadow)
        .inner_margin(22)
        .multiply_with_opacity(t);
    let backdrop = if p.dark { 150.0 } else { 70.0 };
    let response = egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha((backdrop * t) as u8))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_opacity(t);
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui)
        });
    let close = response.should_close();
    (response.inner, close)
}

/// Label on the left, control on the right. Resting on the label explains the setting.
fn row(ui: &mut Ui, label: &str, help: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(150.0, 32.0), egui::Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            theme::font(theme::BODY),
            Palette::of(ui).text,
        );
        if !help.is_empty() {
            widgets::tip(response, help);
        }
        add(ui);
    });
}

/// Pop-up choice between a few named options.
fn choice<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], help: &str) -> bool {
    let current = options.iter().find(|(v, _)| v == value).map(|(_, l)| *l).unwrap_or("");
    let before = *value;
    let button = widgets::popup_button(ui, current, "");
    widgets::popup_menu(ui, &button, 0.0, |ui| {
        for (option, label) in options {
            if widgets::menu_row(ui, label, "", *value == *option).clicked() {
                *value = *option;
            }
        }
    });
    if !help.is_empty() {
        // The sheet's right-hand column: explain on the outside edge.
        widgets::tip_at(button, help, egui::RectAlign::RIGHT_START);
    }
    *value != before
}

// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct PresetsDialog {
    editing: Option<String>,
    focus_name: bool,
}

impl PresetsDialog {
    /// Open with a brand new preset ready to be named.
    pub fn with_new(cfg: &mut Config, spec: ResizeSpec) -> Self {
        let id = cfg.new_preset_id();
        cfg.presets.push(Preset { id: id.clone(), name: spec.describe(), spec, pinned: false });
        Self { editing: Some(id), focus_name: true }
    }

    /// Returns false once the sheet should close.
    pub fn show(&mut self, ctx: &egui::Context, cfg: &mut Config) -> bool {
        let mut open = true;
        let (_, dismissed) = sheet(ctx, "presets", 430.0, |ui| {
            let p = Palette::of(ui);
            ui.label(egui::RichText::new("Presets").font(theme::bold(18.0)));
            widgets::caption(ui, &format!("Pin up to {MAX_PINNED} presets to the File Explorer right-click menu."));
            ui.add_space(4.0);

            let mut remove = None;
            let mut swap = None;
            let count = cfg.presets.len();
            let pinned = cfg.pinned_count();
            egui::ScrollArea::vertical().max_height(400.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in 0..count {
                    let editing = self.editing.as_deref() == Some(cfg.presets[i].id.as_str());
                    if i > 0 {
                        widgets::hairline(ui);
                    }
                    if editing {
                        egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 12)).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            let preset = &mut cfg.presets[i];
                            let name = widgets::text_field(ui, &mut preset.name, ui.available_width(), "Name");
                            if self.focus_name {
                                name.request_focus();
                                self.focus_name = false;
                            }
                            choice(ui, &mut preset.spec.mode, MODES, "");
                            spec_fields(ui, &mut preset.spec, "preset");
                            let can_pin = preset.pinned || pinned < MAX_PINNED;
                            ui.add_enabled_ui(can_pin, |ui| {
                                widgets::check_row(ui, "Show in right-click menu", &mut preset.pinned);
                            });
                            if !can_pin {
                                widgets::caption(ui, "The menu is full. Turn this off for another preset first.");
                            }
                            ui.horizontal(|ui| {
                                if Btn::danger("Delete").icon(Icon::Trash).show(ui).clicked() {
                                    remove = Some(i);
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if Btn::new("Done").show(ui).clicked() {
                                        self.editing = None;
                                    }
                                });
                            });
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.set_min_height(50.0);
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let preset = &cfg.presets[i];
                            // Pin pill + two arrows + gaps + scroll bar gutter.
                            let text_width = ui.available_width() - (58.0 + 26.0 * 2.0 + 4.0 * 3.0 + 12.0);
                            let (rect, response) = ui.allocate_exact_size(vec2(text_width, 50.0), egui::Sense::click());
                            let hover = ui.ctx().animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
                            ui.painter().rect_filled(
                                rect.expand2(vec2(6.0, -4.0)),
                                8.0,
                                theme::mix(egui::Color32::TRANSPARENT, p.control, hover * 0.7),
                            );
                            let name = widgets::elided(ui, &preset.name, theme::bold(theme::BODY), p.text, text_width);
                            let about = widgets::elided(ui, &preset.spec.describe(), theme::font(theme::SMALL), p.text2, text_width);
                            ui.painter().galley(rect.left_top() + vec2(0.0, 8.0), name, p.text);
                            ui.painter().galley(rect.left_top() + vec2(0.0, 27.0), about, p.text2);
                            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                self.editing = Some(preset.id.clone());
                            }

                            let can_pin = preset.pinned || pinned < MAX_PINNED;
                            let tip = if preset.pinned {
                                "Shown in the right-click menu"
                            } else if can_pin {
                                "Show in the right-click menu"
                            } else {
                                "The right-click menu is full"
                            };
                            if pin_button(ui, preset.pinned, can_pin, tip) {
                                cfg.presets[i].pinned = !cfg.presets[i].pinned;
                            }
                            if widgets::icon_button_sized(ui, Icon::ChevronUp, "Move up", 26.0, false).clicked() && i > 0 {
                                swap = Some((i, i - 1));
                            }
                            if widgets::icon_button_sized(ui, Icon::ChevronDown, "Move down", 26.0, false).clicked() && i + 1 < count {
                                swap = Some((i, i + 1));
                            }
                        });
                    }
                }
            });
            if let Some(i) = remove {
                let removed = cfg.presets.remove(i);
                if cfg.settings.selected_preset.as_deref() == Some(removed.id.as_str()) {
                    cfg.settings.custom = removed.spec;
                    cfg.settings.selected_preset = None;
                }
                self.editing = None;
            }
            if let Some((a, b)) = swap {
                cfg.presets.swap(a, b);
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if Btn::new("New Preset").icon(Icon::Plus).show(ui).clicked() {
                    let id = cfg.new_preset_id();
                    cfg.presets.push(Preset {
                        id: id.clone(),
                        name: "New preset".into(),
                        spec: ResizeSpec::fit(1600, 1600),
                        pinned: false,
                    });
                    self.editing = Some(id);
                    self.focus_name = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Btn::primary("Done").min_width(84.0).show(ui).clicked() {
                        open = false;
                    }
                });
            });
        });
        // Drop presets left without a usable name.
        for preset in &mut cfg.presets {
            if preset.name.trim().is_empty() && self.editing.as_deref() != Some(preset.id.as_str()) {
                preset.name = preset.spec.describe();
            }
        }
        open && !dismissed
    }
}

fn pin_button(ui: &mut Ui, pinned: bool, enabled: bool, tip: &str) -> bool {
    let p = Palette::of(ui);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(58.0, 26.0), sense);
    let t = ui.ctx().animate_bool_with_time(response.id.with("on"), pinned, 0.14);
    let hover = ui.ctx().animate_bool_with_time(response.id.with("h"), response.hovered() && enabled, 0.12);
    let fill = theme::mix(theme::mix(egui::Color32::TRANSPARENT, p.control, hover), p.accent_soft, t);
    let color = theme::mix(if enabled { p.text2 } else { p.text3 }, p.accent, t);
    ui.painter().rect_filled(rect, 13.0, fill);
    let icon = egui::Rect::from_center_size(rect.left_center() + vec2(15.0, 0.0), vec2(14.0, 14.0));
    widgets::paint_icon(ui.painter(), icon, if pinned { Icon::Check } else { Icon::Menu }, 12.0, color);
    ui.painter().text(rect.left_center() + vec2(26.0, 0.0), egui::Align2::LEFT_CENTER, "Menu", theme::font(11.5), color);
    let clicked = response.clicked();
    let response = if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response };
    response.on_hover_text(tip);
    clicked
}

/// Width/height/percent inputs matching the spec's mode.
pub fn spec_fields(ui: &mut Ui, spec: &mut ResizeSpec, id: &str) -> bool {
    let p = Palette::of(ui);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        match spec.mode {
            ResizeMode::Original => {
                ui.label(egui::RichText::new("Photos keep their pixel size.").color(p.text2));
            }
            ResizeMode::Percent => {
                let mut value = spec.percent.round().clamp(0.0, 1000.0) as u32;
                if widgets::number_field(ui, (id, "pct"), &mut value, 68.0, "50", 1000).changed() {
                    spec.percent = value as f32;
                    changed = true;
                }
                ui.label(egui::RichText::new("%").color(p.text2));
            }
            mode => {
                let ratio = mode == ResizeMode::Ratio;
                let hint = if mode == ResizeMode::Fit { "Auto" } else { "" };
                changed |= widgets::number_field(ui, (id, "w"), &mut spec.width, 72.0, hint, 30_000).changed();
                ui.label(egui::RichText::new(if ratio { ":" } else { "×" }).color(p.text3));
                changed |= widgets::number_field(ui, (id, "h"), &mut spec.height, 72.0, hint, 30_000).changed();
                if !ratio {
                    ui.label(egui::RichText::new("px").color(p.text2));
                }
            }
        }
    });
    changed
}

pub fn mode_help(spec: &ResizeSpec) -> String {
    let (w, h) = (spec.width, spec.height);
    match spec.mode {
        ResizeMode::Original => "Keeps every photo at its current pixel size.".into(),
        ResizeMode::Fit => match (w, h) {
            (0, 0) => "Enter a width, a height, or both.".into(),
            (w, 0) => format!("Makes photos {w} px wide. Height follows."),
            (0, h) => format!("Makes photos {h} px tall. Width follows."),
            (w, h) => format!("Fits photos inside {w} × {h} px without cropping."),
        },
        ResizeMode::Fill if w > 0 && h > 0 => format!("Every photo comes out exactly {w} × {h} px. Edges are cropped to fit."),
        ResizeMode::Stretch if w > 0 && h > 0 => format!("Every photo comes out exactly {w} × {h} px. May look squashed."),
        ResizeMode::Pad if w > 0 && h > 0 => format!("Every photo comes out exactly {w} × {h} px. Nothing is cropped; empty space becomes bars."),
        ResizeMode::Ratio if w > 0 && h > 0 => format!("Crops photos to a {w}:{h} shape at full quality."),
        ResizeMode::Percent => format!("Scales photos to {}% of their size.", crate::core::config::trim_float(spec.percent)),
        _ => "Enter both a width and a height.".into(),
    }
}

// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SettingsDialog {
    shell_error: Option<String>,
}

impl SettingsDialog {
    pub fn show(&mut self, ctx: &egui::Context, cfg: &mut Config) -> bool {
        let mut open = true;
        let (_, dismissed) = sheet(ctx, "settings", 460.0, |ui| {
            let p = Palette::of(ui);
            let s = &mut cfg.settings;
            ui.label(egui::RichText::new("Settings").font(theme::bold(18.0)));
            ui.add_space(6.0);

            widgets::section(ui, "Saving");
            row(ui, "Single photos", "Where the result goes when you add photos one by one.", |ui| {
                choice(
                    ui,
                    &mut s.file_output,
                    &[
                        (FileOutput::Suffix, "Next to the original"),
                        (FileOutput::Subfolder, "In a subfolder"),
                        (FileOutput::Custom, "In a folder I choose"),
                        (FileOutput::Overwrite, "Replace the original"),
                    ],
                    "“Next to the original” adds the size to the name, e.g. IMG_2041_1920x1280.jpg, so nothing is overwritten.",
                );
            });
            row(ui, "Folders", "Where results go when you add a whole folder.", |ui| {
                choice(
                    ui,
                    &mut s.folder_output,
                    &[
                        (FolderOutput::Sibling, "In a new folder beside it"),
                        (FolderOutput::Subfolder, "In a subfolder inside it"),
                        (FolderOutput::Custom, "In a folder I choose"),
                        (FolderOutput::Overwrite, "Replace the originals"),
                    ],
                    "“A new folder beside it” turns Trip into Trip_resized and keeps every file name and subfolder as it was.",
                );
            });
            if s.file_output == FileOutput::Custom || s.folder_output == FolderOutput::Custom {
                row(ui, "Folder", "The folder used by “In a folder I choose”.", |ui| {
                    let label = match &s.custom_folder {
                        Some(path) => path.display().to_string(),
                        None => "Not chosen yet".into(),
                    };
                    if Btn::new("Choose…").show(ui).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            s.custom_folder = Some(folder);
                        }
                    }
                    let color = if s.custom_folder.is_some() { p.text2 } else { p.danger };
                    let galley = widgets::elided(ui, &label, theme::font(theme::SMALL), color, ui.available_width());
                    ui.label(galley);
                });
            }
            if s.folder_output == FolderOutput::Sibling {
                row(ui, "New folder ending", "Added to the folder's name: Trip becomes Trip_resized.", |ui| {
                    widgets::text_field(ui, &mut s.folder_suffix, ui.available_width(), "_resized");
                });
            }
            if s.file_output == FileOutput::Subfolder || s.folder_output == FolderOutput::Subfolder {
                row(ui, "Subfolder name", "The name of the subfolder that results are saved in.", |ui| {
                    widgets::text_field(ui, &mut s.subfolder_name, ui.available_width(), "Resized");
                });
            }
            row(
                ui,
                "File name",
                "How saved photos are named. {name} is the original name, {w} and {h} the new size in pixels, {preset} the preset's name.",
                |ui| {
                    widgets::text_field(ui, &mut s.name_pattern, ui.available_width(), "{name}_{w}x{h}");
                },
            );
            ui.horizontal(|ui| {
                ui.add_space(158.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let sample = crate::core::output::apply_pattern(&s.name_pattern, "IMG_2041", 1920, 1280, "Large");
                    widgets::caption(ui, &format!("Example: {sample}.jpg"));
                });
            });
            row(ui, "If a file exists", "What to do when a file with the new name is already there.", |ui| {
                choice(
                    ui,
                    &mut s.conflict,
                    &[(Conflict::KeepBoth, "Keep both"), (Conflict::Replace, "Replace it"), (Conflict::Skip, "Skip the photo")],
                    "“Keep both” adds (2), (3)… to the new file's name.",
                );
            });
            ui.add_space(2.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let pattern = widgets::check_row(ui, "Use the file name pattern inside folders too", &mut s.rename_in_folders);
                widgets::tip(
                    pattern,
                    "Photos saved into a separate folder normally keep their original names. Turn this on to add the size to those names as well.",
                );
                let subfolders = widgets::check_row(ui, "Include subfolders when adding a folder", &mut s.include_subfolders);
                widgets::tip(subfolders, "Also picks up photos in folders inside the folder you add. Applies the next time you add a folder.");
                let reveal = widgets::check_row(ui, "Show the folder when finished", &mut s.open_when_done);
                widgets::tip(reveal, "Opens File Explorer on the saved photos as soon as a resize completes.");
            });
            if s.file_output == FileOutput::Overwrite || s.folder_output == FolderOutput::Overwrite {
                ui.label(
                    egui::RichText::new("Replaced originals can't be recovered.")
                        .size(theme::SMALL)
                        .color(p.danger),
                );
            }

            ui.add_space(8.0);
            widgets::section(ui, "File Explorer");
            if shell::supported() {
                let menu = widgets::check_row(ui, "Show “Quick Resize” when right-clicking photos", &mut s.context_menu);
                if menu.changed() {
                    self.shell_error = None;
                }
                widgets::tip(
                    menu,
                    "Adds Resize…, Crop… and your pinned presets to the right-click menu of photos and folders. \
                     On Windows 11 it is under “Show more options”. Only your user account is changed.",
                );
            } else {
                widgets::caption(ui, "The right-click menu is available on Windows.");
            }
            if let Some(error) = &self.shell_error {
                ui.label(egui::RichText::new(error).size(theme::SMALL).color(p.danger));
            }

            ui.add_space(8.0);
            widgets::section(ui, "Appearance");
            let mut index = match s.theme {
                ThemeChoice::System => 0,
                ThemeChoice::Light => 1,
                ThemeChoice::Dark => 2,
            };
            let tips = ["Follows the Windows light or dark setting.", "Always light.", "Always dark."];
            if widgets::segmented_with(ui, "theme", &["Automatic", "Light", "Dark"], &tips, &mut index, None) {
                s.theme = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][index];
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                        .size(theme::SMALL)
                        .color(p.text3),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Btn::primary("Done").min_width(84.0).show(ui).clicked() {
                        open = false;
                    }
                });
            });
        });
        open && !dismissed
    }

    pub fn set_shell_error(&mut self, error: Option<String>) {
        self.shell_error = error;
    }
}
