//! Preset manager and settings sheets.

use super::theme::{self, Palette};
use super::widgets::{self, Btn, Icon};
use crate::core::config::{
    Config, Conflict, FileOutput, FolderOutput, Preset, ResizeMode, ResizeSpec, ThemeChoice, MAX_PINNED,
};
use crate::shell;
use crate::update::{self, Updater};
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

/// Label with an (i) on the left, control on the right.
fn row(ui: &mut Ui, label: &str, help: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(150.0, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(150.0);
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(egui::RichText::new(label).size(theme::BODY));
            if !help.is_empty() {
                widgets::info(ui, help);
            }
        });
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
                                widgets::check_row_info(
                                    ui,
                                    "Show in right-click menu",
                                    &mut preset.pinned,
                                    "Adds this preset to the File Explorer right-click menu, where it runs at once without opening the app. Up to four presets fit.",
                                );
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
    tab: usize,
}

const SCALES: &[(u32, &str)] =
    &[(80, "80%"), (90, "90%"), (100, "100%"), (110, "110%"), (125, "125%"), (150, "150%"), (175, "175%")];

impl SettingsDialog {
    pub fn show(&mut self, ctx: &egui::Context, cfg: &mut Config, updater: &mut Updater) -> bool {
        let mut open = true;
        let (_, dismissed) = sheet(ctx, "settings", 470.0, |ui| {
            let p = Palette::of(ui);
            ui.label(egui::RichText::new("Settings").font(theme::bold(18.0)));
            ui.add_space(4.0);
            let tips = [
                "Where resized photos go and what they are called.",
                "How the app looks, and the File Explorer right-click menu.",
                "See your version and get new ones.",
            ];
            widgets::segmented_with(ui, "settings-tabs", &["Saving", "Interface", "Updates"], &tips, &mut self.tab, None);
            ui.add_space(8.0);

            // Same height on every tab so the sheet doesn't jump when switching.
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 360.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_height(360.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                match self.tab {
                    0 => self.saving(ui, cfg),
                    1 => self.interface(ui, cfg),
                    _ => updates(ui, cfg, updater),
                }
            });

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

    fn saving(&mut self, ui: &mut Ui, cfg: &mut Config) {
        let p = Palette::of(ui);
        let s = &mut cfg.settings;
        row(ui, "Single photos", "Where the result goes when you add photos one by one. “Next to the original” adds the size to the name, so nothing is overwritten.", |ui| {
            choice(
                ui,
                &mut s.file_output,
                &[
                    (FileOutput::Suffix, "Next to the original"),
                    (FileOutput::Subfolder, "In a subfolder"),
                    (FileOutput::Custom, "In a folder I choose"),
                    (FileOutput::Overwrite, "Replace the original"),
                ],
                "",
            );
        });
        row(ui, "Folders", "Where results go when you add a whole folder. “A new folder beside it” turns Trip into Trip_resized and keeps every file name and subfolder.", |ui| {
            choice(
                ui,
                &mut s.folder_output,
                &[
                    (FolderOutput::Sibling, "In a new folder beside it"),
                    (FolderOutput::Subfolder, "In a subfolder inside it"),
                    (FolderOutput::Custom, "In a folder I choose"),
                    (FolderOutput::Overwrite, "Replace the originals"),
                ],
                "",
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
            let sample = crate::core::output::apply_pattern(&s.name_pattern, "IMG_2041", 1920, 1280, "Large");
            widgets::caption(ui, &format!("Example: {sample}.jpg"));
        });
        row(ui, "If a file exists", "What to do when a file with the new name is already there. “Keep both” adds (2), (3)… to the new file's name.", |ui| {
            choice(
                ui,
                &mut s.conflict,
                &[(Conflict::KeepBoth, "Keep both"), (Conflict::Replace, "Replace it"), (Conflict::Skip, "Skip the photo")],
                "",
            );
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            widgets::check_row_info(
                ui,
                "Use the file name pattern inside folders too",
                &mut s.rename_in_folders,
                "Photos saved into a separate folder normally keep their original names. Turn this on to add the size to those names as well.",
            );
            widgets::check_row_info(
                ui,
                "Include subfolders when adding a folder",
                &mut s.include_subfolders,
                "Also picks up photos in folders inside the folder you add. Applies the next time you add a folder.",
            );
            widgets::check_row_info(
                ui,
                "Show the folder when finished",
                &mut s.open_when_done,
                "Opens File Explorer on the saved photos as soon as a resize completes.",
            );
        });
        if s.file_output == FileOutput::Overwrite || s.folder_output == FolderOutput::Overwrite {
            ui.label(egui::RichText::new("Replaced originals can't be recovered.").size(theme::SMALL).color(p.danger));
        }
    }

    fn interface(&mut self, ui: &mut Ui, cfg: &mut Config) {
        let p = Palette::of(ui);
        let s = &mut cfg.settings;
        row(ui, "Appearance", "Automatic follows the Windows light or dark setting.", |ui| {
            let mut index = match s.theme {
                ThemeChoice::System => 0,
                ThemeChoice::Light => 1,
                ThemeChoice::Dark => 2,
            };
            if widgets::segmented_with(ui, "theme", &["Automatic", "Light", "Dark"], &[], &mut index, None) {
                s.theme = [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][index];
            }
        });
        row(ui, "Interface size", "Makes all text and controls larger or smaller. 100% follows your Windows display scaling.", |ui| {
            let mut percent = SCALES
                .iter()
                .map(|(value, _)| *value)
                .min_by_key(|value| (*value as f32 - s.ui_scale * 100.0).abs() as u32)
                .unwrap_or(100);
            if choice(ui, &mut percent, SCALES, "") {
                s.ui_scale = percent as f32 / 100.0;
            }
        });

        ui.add_space(8.0);
        widgets::section(ui, "File Explorer");
        if shell::supported() {
            let menu = widgets::check_row_info(
                ui,
                "Show “Quick Resize” when right-clicking photos",
                &mut s.context_menu,
                "Adds Resize…, Crop… and your pinned presets to the right-click menu of photos and folders. \
                 On Windows 11 it is under “Show more options” (or hold Shift while right-clicking). \
                 Only your user account is changed; no administrator rights are needed.",
            );
            if menu.changed() {
                self.shell_error = None;
            }
        } else {
            widgets::caption(ui, "The right-click menu is available on Windows.");
        }
        if let Some(error) = &self.shell_error {
            ui.label(egui::RichText::new(error).size(theme::SMALL).color(p.danger));
        }
    }

    pub fn set_shell_error(&mut self, error: Option<String>) {
        self.shell_error = error;
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

fn updates(ui: &mut Ui, cfg: &mut Config, updater: &mut Updater) {
    let p = Palette::of(ui);
    let ctx = ui.ctx().clone();
    ui.label(egui::RichText::new(format!("You have version {}", env!("CARGO_PKG_VERSION"))).size(theme::BODY));
    ui.add_space(2.0);

    // Someone already running a test version keeps getting test versions.
    let on_test_version = update::Version::current().is_prerelease();
    match &updater.state {
        update::State::Idle | update::State::UpToDate | update::State::Failed(_) => {
            if Btn::new("Check for Updates").show(ui).clicked() {
                let wake = ctx.clone();
                updater.check(cfg.settings.test_updates || on_test_version, move || wake.request_repaint());
            }
        }
        update::State::Checking => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(16.0).color(p.text2));
                ui.label(egui::RichText::new("Checking…").color(p.text2));
            });
        }
        update::State::Available(release) => {
            let kind = if release.prerelease { " (test version)" } else { "" };
            ui.label(egui::RichText::new(format!("Version {} is available{kind}.", release.version)).font(theme::bold(theme::BODY)));
            if update::supported() {
                let label = if release.size > 0 { format!("Update Now  ·  {}", megabytes(release.size)) } else { "Update Now".to_owned() };
                if Btn::primary(&label).show(ui).clicked() {
                    let wake = ctx.clone();
                    updater.install(move || wake.request_repaint());
                }
            } else {
                widgets::caption(ui, "Installing updates from inside the app works on Windows.");
            }
        }
        update::State::Downloading { release, done } => {
            let done = done.load(std::sync::atomic::Ordering::Relaxed);
            let fraction = if release.size > 0 { (done as f32 / release.size as f32).clamp(0.0, 1.0) } else { 0.0 };
            ui.label(egui::RichText::new(format!("Downloading version {}…", release.version)).color(p.text2));
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 3.0, p.control);
            let mut filled = bar;
            filled.set_width((bar.width() * fraction).max(6.0));
            ui.painter().rect_filled(filled, 3.0, p.accent);
            widgets::caption(ui, &format!("{} of {}", megabytes(done), megabytes(release.size)));
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        update::State::Installed(version) => {
            ui.label(egui::RichText::new(format!("Version {version} is installed.")).font(theme::bold(theme::BODY)));
            widgets::caption(ui, "Restart the app to start using it.");
            if Btn::primary("Restart Now").show(ui).clicked() {
                match update::relaunch() {
                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(error) => updater.state = update::State::Failed(format!("{error:#}")),
                }
            }
        }
    }
    match &updater.state {
        update::State::UpToDate => widgets::caption(ui, "You have the newest version."),
        update::State::Failed(error) => {
            ui.add(egui::Label::new(egui::RichText::new(error).size(theme::SMALL).color(p.danger)).wrap());
        }
        _ => {}
    }

    ui.add_space(8.0);
    if on_test_version {
        widgets::caption(ui, "This is a test version, so newer test versions are offered as well as finished ones.");
    } else {
        widgets::check_row_info(
            ui,
            "Include test versions",
            &mut cfg.settings.test_updates,
            "Also offers pre-release builds, which arrive sooner but have had less use. Leave off to get finished versions only.",
        );
    }
    ui.add_space(4.0);
    widgets::caption(
        ui,
        "Updates come from the project's releases page on GitHub. Nothing is contacted until you press the button. \
         The new version replaces this app's .exe in place; your settings and presets are kept.",
    );
}

// ---------------------------------------------------------------------------

const HELP: &[(&str, &[&str])] = &[
    (
        "Resizing",
        &[
            "Drop photos or a folder on the window, pick a size, press Resize.",
            "Fit keeps the whole photo inside the size. Crop, Stretch and Bars all produce exactly the size you typed: Crop trims the edges, Stretch squashes, Bars keeps the whole photo and fills the gap.",
            "Click any photo to crop, rotate or straighten it first.",
        ],
    ),
    (
        "The right-click menu",
        &[
            "Turn it on under Settings → Interface → “Show Quick Resize when right-clicking photos”. No administrator rights are needed.",
            "Then right-click any photo or folder in File Explorer and choose Quick Resize. On Windows 11 it is under “Show more options”; holding Shift while right-clicking opens that menu directly.",
            "Resize… opens this window with the photos loaded. Crop… opens the crop editor for one photo. The entries below them are your pinned presets: they run at once, without opening a window.",
            "Choose which presets appear (up to four) in the three-dot menu → Presets, with the Menu button beside each preset.",
            "If you move the .exe, just open the app once: the menu is repaired automatically.",
        ],
    ),
    (
        "Where photos are saved",
        &[
            "Single photos are saved next to the original with the size in the name, for example IMG_2041_1920x1280.jpg.",
            "A folder is saved into a new folder beside it: Trip becomes Trip_resized.",
            "Originals are never changed unless you choose “Replace” under Settings → Saving.",
        ],
    ),
    (
        "Cropping",
        &[
            "Crop tab: pick a shape, drag the frame, rotate or flip. “Allow empty space” lets the frame reach past the photo; the empty part is filled with the bar colour.",
            "Scale tab: the pixel size the result is saved at. Presets tab: apply a saved preset.",
            "With several photos loaded, the Crop tab changes only the photo on screen; Scale and Presets change all of them. Use the arrows above the photo, or ← and →, to move between photos.",
        ],
    ),
    (
        "File types",
        &[
            "Opens JPEG, PNG, WebP, HEIC (iPhone), AVIF, JPEG XL, GIF, BMP, TIFF and more. Saves JPEG, PNG, WebP, AVIF, TIFF, BMP or GIF.",
            "Types that can only be opened, such as HEIC, are saved as JPEG when Format is “Same as original”.",
            "Camera RAW files need the free “Raw Image Extension” from the Microsoft Store.",
        ],
    ),
    (
        "Updates",
        &[
            "Settings → Updates → Check for Updates downloads and installs a newer version in place. Your settings and presets are kept.",
            "The app is not code-signed, so the first launch of a fresh download may show “Windows protected your PC”. Choose More info → Run anyway.",
        ],
    ),
    (
        "Shortcuts",
        &[
            "Ctrl+O adds photos. In the crop editor: Enter confirms, Esc cancels, ← and → change photo.",
            "Right-click a photo, the space around the photos, or the picture in the crop editor for a menu of quick actions.",
        ],
    ),
    (
        "Your settings",
        &[
            "Settings and presets are stored in %APPDATA%\\QuickPhotoResizer\\config.json.",
            "For a portable setup, put a file named quick-photo-resizer.json next to the .exe and it is used instead.",
        ],
    ),
];

/// The Help sheet: the parts of the manual people actually need. Returns false once closed.
pub fn help(ctx: &egui::Context) -> bool {
    let mut open = true;
    let (_, dismissed) = sheet(ctx, "help", 500.0, |ui| {
        let p = Palette::of(ui);
        ui.label(egui::RichText::new("Help").font(theme::bold(18.0)));
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height(430.0).auto_shrink([false, true]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            for (index, (title, lines)) in HELP.iter().enumerate() {
                if index > 0 {
                    ui.add_space(10.0);
                }
                ui.label(egui::RichText::new(*title).font(theme::bold(theme::BODY)));
                for line in *lines {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(egui::RichText::new("•").color(p.text3));
                        ui.add(egui::Label::new(egui::RichText::new(*line).size(theme::BODY).color(p.text2)).wrap());
                    });
                }
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.label(
                egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).size(theme::SMALL).color(p.text3),
            );
            let licences = widgets::link(ui, "Open-source licences");
            if licences.clicked() {
                if let Err(error) = crate::shell::show_notices() {
                    crate::shell::message("Quick Photo Resizer", &format!("Couldn't open the licence notices.\n\n{error}"), true);
                }
            }
            widgets::tip(
                licences,
                "Opens a text file with the licence of every open-source component this app is built from.",
            );
            let source = widgets::link(ui, "Source code");
            if source.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(env!("CARGO_PKG_REPOSITORY")));
            }
            widgets::tip(source, "This app is free software under the AGPL-3.0 licence. Opens its page on GitHub.");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if Btn::primary("Done").min_width(84.0).show(ui).clicked() {
                    open = false;
                }
            });
        });
    });
    open && !dismissed
}
