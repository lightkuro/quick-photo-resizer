//! The main window.

use super::crop::{self, CropEditor};
use super::dialogs::{self, PresetsDialog, SettingsDialog};
use super::theme::{self, mix, Palette};
use super::thumbs::Loader;
use super::widgets::{self, Btn, Icon};
use crate::core::config::{Config, FormatChoice, PadColor, ResizeMode, ResizeSpec};
use crate::core::output::{self, Outcome, Source};
use crate::core::pipeline::{self, Edit, Op, RenderOptions};
use crate::shell;
use crate::update::{self, Updater};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Rect, Sense, Stroke, Ui};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

pub const SIDEBAR_WIDTH: f32 = 304.0;

pub enum Launch {
    /// Open the window, optionally with photos or folders.
    Open(Vec<PathBuf>),
    /// Go straight to cropping one photo and save on confirm.
    Crop(PathBuf),
}

enum Thumb {
    None,
    Requested,
    Ready(egui::TextureHandle),
    Failed(String),
}

enum Status {
    Idle,
    /// Where the resized copy was written.
    Saved(PathBuf),
    Skipped,
    Failed(String),
}

struct Item {
    id: u64,
    source: Source,
    name: String,
    /// Full size with orientation applied; known once the thumbnail loads.
    natural: Option<(u32, u32)>,
    edit: Edit,
    generation: u32,
    thumb: Thumb,
    last_seen: u64,
    status: Status,
}

#[derive(Default)]
struct Summary {
    saved: usize,
    skipped: usize,
    failed: Vec<(String, String)>,
    bytes_in: u64,
    bytes_out: u64,
    reveal: Option<PathBuf>,
    cancelled: bool,
}

struct Job {
    rx: Receiver<(u64, Result<Outcome, String>)>,
    cancel: Arc<AtomicBool>,
    total: usize,
    finished: usize,
    summary: Summary,
    close_when_done: bool,
}

/// What a right-click menu in the photo grid asked for.
enum GridAction {
    Crop(usize),
    Turn(usize, Op),
    ResetEdit(usize),
    /// Resize just this photo: with the current size, or with the preset of the given id.
    Resize(usize, Option<String>),
    Reveal(PathBuf),
    CopyPath(PathBuf),
    Remove(usize),
    RemoveOthers(usize),
    AddPhotos,
    AddFolder,
    ResetAllEdits,
    Clear,
    Presets,
    Settings,
    Help,
}

enum View {
    Main,
    Crop(Box<CropEditor>),
}

enum Sheet {
    Presets(PresetsDialog),
    Settings(SettingsDialog),
    Help,
}

pub struct App {
    cfg: Config,
    saved_cfg: Config,
    items: Vec<Item>,
    next_id: u64,
    loader: Loader,
    view: View,
    quick_crop: bool,
    sheet: Option<Sheet>,
    job: Option<Job>,
    result: Option<Summary>,
    show_errors: bool,
    incoming: Option<Receiver<Vec<PathBuf>>>,
    updater: Updater,
    frame: u64,
    /// A menu was showing when this frame began, so a click now is dismissing it.
    menu_was_open: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch, incoming: Option<Receiver<Vec<PathBuf>>>) -> Self {
        let cfg = Config::load();
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, cfg.settings.theme);
        let waker = cc.egui_ctx.clone();
        crate::instance::set_waker(move || waker.request_repaint());
        let mut app = Self {
            saved_cfg: cfg.clone(),
            cfg,
            items: Vec::new(),
            next_id: 1,
            loader: Loader::new(&cc.egui_ctx),
            view: View::Main,
            quick_crop: false,
            sheet: None,
            job: None,
            result: None,
            show_errors: false,
            incoming,
            updater: Updater::default(),
            frame: 0,
            menu_was_open: false,
        };
        // Keyboard zoom would fight the interface-size setting.
        cc.egui_ctx.options_mut(|options| options.zoom_with_keyboard = false);
        cc.egui_ctx.set_zoom_factor(app.cfg.settings.ui_scale.clamp(0.75, 2.0));
        update::tidy();
        // Heal the right-click menu if the app was moved since it was registered.
        if app.cfg.settings.context_menu {
            let _ = shell::sync(&app.cfg);
        }
        match launch {
            Launch::Open(paths) => app.add_paths(&paths),
            Launch::Crop(path) => {
                app.add_paths(&[path]);
                if let Some(item) = app.items.first() {
                    // Cropping from File Explorer keeps the photo's size unless a size is picked here;
                    // that choice stays with this window (see `persist`).
                    app.cfg.settings.selected_preset = None;
                    app.cfg.settings.custom = ResizeSpec::ORIGINAL;
                    let editor =
                        CropEditor::open(&cc.egui_ctx, item.id, item.source.path.clone(), item.name.clone(), &item.edit, &app.cfg);
                    app.view = View::Crop(Box::new(editor));
                    app.quick_crop = true;
                }
            }
        }
        app
    }

    fn add_paths(&mut self, paths: &[PathBuf]) {
        let known: std::collections::HashSet<PathBuf> = self.items.iter().map(|i| i.source.path.clone()).collect();
        for source in output::collect(paths, &self.cfg.settings) {
            if known.contains(&source.path) {
                continue;
            }
            let name = source.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.items.push(Item {
                id: self.next_id,
                source,
                name,
                natural: None,
                edit: Edit::default(),
                generation: 0,
                thumb: Thumb::None,
                last_seen: 0,
                status: Status::Idle,
            });
            self.next_id += 1;
        }
        self.result = None;
    }

    fn sources(&self) -> Vec<Source> {
        self.items.iter().map(|i| i.source.clone()).collect()
    }

    fn pick_photos(&mut self) {
        let extensions: Vec<&str> = pipeline::all_extensions().collect();
        let picked = rfd::FileDialog::new().add_filter("Photos", &extensions).pick_files();
        if let Some(paths) = picked {
            self.add_paths(&paths);
        }
    }

    fn pick_folder(&mut self) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            self.add_paths(&[folder]);
        }
    }

    fn clear(&mut self) {
        self.items.clear();
        self.loader.clear();
        self.result = None;
    }

    // ---- jobs -------------------------------------------------------------

    fn start_job(&mut self, ctx: &egui::Context, only: Option<u64>, spec: ResizeSpec, preset_name: String, close_when_done: bool) {
        if self.job.is_some() {
            return;
        }
        let work: Vec<(u64, Source, Edit)> = self
            .items
            .iter()
            .filter(|item| only.is_none_or(|id| id == item.id))
            .map(|item| (item.id, item.source.clone(), item.edit.clone()))
            .collect();
        if work.is_empty() {
            return;
        }
        for item in &mut self.items {
            item.status = Status::Idle;
        }
        let settings = self.cfg.settings.clone();
        let opts = RenderOptions::from_settings(&settings, spec);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let total = work.len();
        let (flag, ctx) = (cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            use rayon::prelude::*;
            work.into_par_iter().for_each_with(tx, |tx, (id, source, edit)| {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let result = output::process(&source, &edit, &opts, &settings, &preset_name).map_err(|e| format!("{e:#}"));
                let _ = tx.send((id, result));
                ctx.request_repaint();
            });
            ctx.request_repaint();
        });
        self.result = None;
        self.show_errors = false;
        self.job = Some(Job { rx, cancel, total, finished: 0, summary: Summary::default(), close_when_done });
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.job else { return };
        let mut done = false;
        loop {
            match job.rx.try_recv() {
                Ok((id, result)) => {
                    job.finished += 1;
                    let item = self.items.iter_mut().find(|i| i.id == id);
                    match result {
                        Ok(outcome) => {
                            job.summary.bytes_in += outcome.bytes_in;
                            job.summary.bytes_out += outcome.bytes_out;
                            match outcome.path {
                                Some(path) => {
                                    job.summary.saved += 1;
                                    job.summary.reveal.get_or_insert(path.clone());
                                    if let Some(item) = item {
                                        item.status = Status::Saved(path);
                                    }
                                }
                                None => {
                                    job.summary.skipped += 1;
                                    if let Some(item) = item {
                                        item.status = Status::Skipped;
                                    }
                                }
                            }
                        }
                        Err(error) => {
                            let name = item.as_ref().map(|i| i.name.clone()).unwrap_or_default();
                            job.summary.failed.push((name, error.clone()));
                            if let Some(item) = item {
                                item.status = Status::Failed(error);
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            let mut job = self.job.take().unwrap();
            job.summary.cancelled = job.cancel.load(Ordering::Relaxed);
            let clean = job.summary.failed.is_empty() && !job.summary.cancelled;
            // A quick crop only counts as done if the file was really written.
            let closes = job.close_when_done && clean && job.summary.saved > 0;
            if self.cfg.settings.open_when_done && clean {
                if let Some(path) = &job.summary.reveal {
                    shell::reveal(path);
                }
            }
            if closes {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if job.close_when_done {
                // Quick crop didn't save: fall back to the full window so the reason is visible.
                self.quick_crop = false;
                self.view = View::Main;
            }
            self.result = Some(job.summary);
        }
    }

    // ---- per-frame housekeeping -------------------------------------------

    fn poll_thumbs(&mut self, ctx: &egui::Context) {
        for loaded in self.loader.poll() {
            let Some(item) = self.items.iter_mut().find(|i| i.id == loaded.id) else { continue };
            if item.generation != loaded.generation {
                continue;
            }
            match loaded.result {
                Ok((image, natural)) => {
                    item.natural = Some(natural);
                    let texture = ctx.load_texture(format!("thumb-{}", item.id), image, egui::TextureOptions::LINEAR);
                    item.thumb = Thumb::Ready(texture);
                }
                Err(error) => item.thumb = Thumb::Failed(error),
            }
        }
        // Keep texture memory bounded for very large batches.
        if self.frame % 120 == 0 {
            let ready = self.items.iter().filter(|i| matches!(i.thumb, Thumb::Ready(_))).count();
            if ready > 500 {
                let cutoff = self.frame.saturating_sub(600);
                for item in &mut self.items {
                    if item.last_seen < cutoff && matches!(item.thumb, Thumb::Ready(_)) {
                        item.thumb = Thumb::None;
                    }
                }
            }
        }
    }

    fn persist(&mut self, ctx: &egui::Context) {
        // The interface scale applies as soon as it changes.
        let scale = self.cfg.settings.ui_scale.clamp(0.75, 2.0);
        if (ctx.zoom_factor() - scale).abs() > 0.001 {
            ctx.set_zoom_factor(scale);
        }
        let mut wanted = self.cfg.clone();
        if self.quick_crop {
            // A size chosen while cropping one photo from File Explorer is for that photo only.
            wanted.settings.selected_preset = self.saved_cfg.settings.selected_preset.clone();
            wanted.settings.custom = self.saved_cfg.settings.custom;
        }
        if wanted == self.saved_cfg || ctx.egui_is_using_pointer() || ctx.text_edit_focused() {
            return;
        }
        if wanted.settings.theme != self.saved_cfg.settings.theme {
            theme::apply(ctx, wanted.settings.theme);
        }
        let menu_changed = wanted.settings.context_menu != self.saved_cfg.settings.context_menu
            || (wanted.settings.context_menu && wanted.presets != self.saved_cfg.presets);
        if menu_changed {
            if let Err(error) = shell::sync(&wanted) {
                wanted.settings.context_menu = self.saved_cfg.settings.context_menu;
                self.cfg.settings.context_menu = self.saved_cfg.settings.context_menu;
                if let Some(Sheet::Settings(dialog)) = &mut self.sheet {
                    dialog.set_shell_error(Some(format!("Couldn't update the right-click menu: {error:#}")));
                }
            }
        }
        let _ = wanted.save();
        self.saved_cfg = wanted;
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() && self.job.is_none() {
            if self.quick_crop {
                return;
            }
            self.add_paths(&dropped);
        }
        if let Some(rx) = &self.incoming {
            let batches: Vec<Vec<PathBuf>> = rx.try_iter().collect();
            if !batches.is_empty() {
                for paths in batches {
                    self.add_paths(&paths);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
    }

    // ---- main view --------------------------------------------------------

    fn menu_button(&mut self, ui: &mut Ui) {
        let response = widgets::icon_button(ui, Icon::Ellipsis, "");
        widgets::popup_menu(ui, &response, 180.0, |ui| {
            if widgets::menu_row(ui, "Presets…", "", false).clicked() {
                self.sheet = Some(Sheet::Presets(PresetsDialog::default()));
            }
            if widgets::menu_row(ui, "Settings…", "", false).clicked() {
                self.sheet = Some(Sheet::Settings(SettingsDialog::default()));
            }
            widgets::menu_separator(ui);
            if widgets::menu_row(ui, "Help", "", false).clicked() {
                self.sheet = Some(Sheet::Help);
            }
        });
    }

    /// One-click way into Settings, next to the menu.
    fn settings_button(&mut self, ui: &mut Ui) {
        if widgets::icon_button(ui, Icon::Gear, "Settings").clicked() {
            self.sheet = Some(Sheet::Settings(SettingsDialog::default()));
        }
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let full = ui.available_rect_before_wrap();
        let mut action = None;
        let background = ui.interact(full, ui.scope_id().with("empty-background"), Sense::click());
        widgets::context_menu(ui, &background, 210.0, |ui| Self::window_menu_rows(ui, &mut action, false, false));
        // Menu in the corner.
        let corner = Rect::from_min_size(pos2(full.right() - 76.0, full.top() + 12.0), vec2(62.0, 30.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(corner), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                self.settings_button(ui);
                self.menu_button(ui);
            });
        });

        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let t = ui.ctx().animate_bool_with_time(ui.scope_id().with("drop-hover"), hovering, 0.15);
        let zone = Rect::from_center_size(full.center(), vec2((full.width() - 96.0).min(560.0), (full.height() - 110.0).min(340.0)));
        let zone = zone.expand(t * 4.0);
        ui.painter().rect_filled(zone, 18.0, mix(p.surface, p.accent_soft, t));
        widgets::dashed_rect(ui.painter(), zone, 18.0, Stroke::new(1.5, mix(p.text3.gamma_multiply(0.7), p.accent, t)));

        let centre = zone.center() + vec2(0.0, 12.0);
        let icon = Rect::from_center_size(centre - vec2(0.0, 74.0), vec2(44.0, 44.0));
        widgets::paint_icon(ui.painter(), icon, Icon::Photo, 40.0, mix(p.text3, p.accent, t));
        ui.painter().text(
            centre - vec2(0.0, 28.0),
            Align2::CENTER_CENTER,
            if hovering { "Drop to add" } else { "Drop photos or a folder here" },
            theme::bold(17.0),
            p.text,
        );
        ui.painter().text(
            centre - vec2(0.0, 4.0),
            Align2::CENTER_CENTER,
            "JPEG, PNG, HEIC, WebP, AVIF, TIFF and more",
            theme::font(theme::SMALL),
            p.text2,
        );
        let buttons = Rect::from_center_size(centre + vec2(0.0, 48.0), vec2(292.0, 36.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if Btn::primary("Choose Photos").min_width(140.0).height(36.0).show(ui).clicked() {
                    self.pick_photos();
                }
                if Btn::new("Choose Folder").min_width(140.0).height(36.0).show(ui).clicked() {
                    self.pick_folder();
                }
            });
        });
        if let Some(action) = action {
            self.run_grid_action(ui.ctx(), action);
        }
    }

    /// The rows every right-click menu in the main window ends with.
    fn window_menu_rows(ui: &mut Ui, action: &mut Option<GridAction>, has_photos: bool, any_edited: bool) {
        if widgets::menu_row(ui, "Add Photos…", "Ctrl+O", false).clicked() {
            *action = Some(GridAction::AddPhotos);
        }
        if widgets::menu_row(ui, "Add Folder…", "", false).clicked() {
            *action = Some(GridAction::AddFolder);
        }
        if has_photos {
            widgets::menu_separator(ui);
            if any_edited && widgets::menu_row(ui, "Reset All Crops", "", false).clicked() {
                *action = Some(GridAction::ResetAllEdits);
            }
            if widgets::menu_row(ui, "Clear All Photos", "", false).clicked() {
                *action = Some(GridAction::Clear);
            }
        }
        widgets::menu_separator(ui);
        if widgets::menu_row(ui, "Presets…", "", false).clicked() {
            *action = Some(GridAction::Presets);
        }
        if widgets::menu_row(ui, "Settings…", "", false).clicked() {
            *action = Some(GridAction::Settings);
        }
        if widgets::menu_row(ui, "Help", "", false).clicked() {
            *action = Some(GridAction::Help);
        }
    }

    fn set_edit(&mut self, index: usize, edit: Edit) {
        let Some(item) = self.items.get_mut(index) else { return };
        if item.edit != edit {
            item.edit = edit;
            item.generation += 1;
            item.thumb = Thumb::None;
            item.status = Status::Idle;
            self.result = None;
        }
    }

    fn run_grid_action(&mut self, ctx: &egui::Context, action: GridAction) {
        match action {
            GridAction::Crop(index) => self.open_editor(ctx, index),
            GridAction::Turn(index, op) => {
                let Some(item) = self.items.get(index) else { return };
                let mut edit = item.edit.clone();
                if crop::turn(&mut edit, op, item.natural) {
                    self.set_edit(index, edit);
                }
            }
            GridAction::ResetEdit(index) => self.set_edit(index, Edit::default()),
            GridAction::Resize(index, preset) => {
                let Some(id) = self.items.get(index).map(|item| item.id) else { return };
                let (spec, name) = match preset.and_then(|id| self.cfg.presets.iter().find(|p| p.id == id)) {
                    Some(preset) => (preset.spec, preset.name.clone()),
                    None => {
                        let (spec, preset) = self.cfg.active_spec();
                        (spec, preset.map(|p| p.name.clone()).unwrap_or_else(|| "Custom".into()))
                    }
                };
                self.start_job(ctx, Some(id), spec, name, false);
            }
            GridAction::Reveal(path) => shell::reveal(&path),
            GridAction::CopyPath(path) => ctx.copy_text(path.display().to_string()),
            GridAction::Remove(index) => {
                if index < self.items.len() {
                    let item = self.items.remove(index);
                    self.loader.forget(item.id);
                    self.result = None;
                }
            }
            GridAction::RemoveOthers(index) => {
                if index < self.items.len() {
                    let keep = self.items.swap_remove(index);
                    for item in self.items.drain(..) {
                        self.loader.forget(item.id);
                    }
                    self.items.push(keep);
                    self.result = None;
                }
            }
            GridAction::AddPhotos => self.pick_photos(),
            GridAction::AddFolder => self.pick_folder(),
            GridAction::ResetAllEdits => {
                for index in 0..self.items.len() {
                    self.set_edit(index, Edit::default());
                }
            }
            GridAction::Clear => self.clear(),
            GridAction::Presets => self.sheet = Some(Sheet::Presets(PresetsDialog::default())),
            GridAction::Settings => self.sheet = Some(Sheet::Settings(SettingsDialog::default())),
            GridAction::Help => self.sheet = Some(Sheet::Help),
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            let count = self.items.len();
            let title = if count == 1 { "1 photo".to_owned() } else { format!("{count} photos") };
            ui.label(egui::RichText::new(title).font(theme::bold(16.0)));
            let edited = self.items.iter().filter(|i| !i.edit.is_empty()).count();
            if edited > 0 {
                ui.label(egui::RichText::new(format!("{edited} edited")).size(theme::SMALL).color(p.text2));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                self.menu_button(ui);
                self.settings_button(ui);
                let busy = self.job.is_some();
                if Btn::ghost("Clear").enabled(!busy).show(ui).clicked() {
                    self.clear();
                }
                if Btn::ghost("Folder").icon(Icon::Plus).enabled(!busy).show(ui).clicked() {
                    self.pick_folder();
                }
                if Btn::ghost("Photos").icon(Icon::Plus).enabled(!busy).show(ui).clicked() {
                    self.pick_photos();
                }
            });
        });
    }

    fn grid(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let (spec, _) = self.cfg.active_spec();
        let no_upscale = self.cfg.settings.no_upscale;
        let busy = self.job.is_some();
        let gap = 14.0;
        // Leave a gutter so the scroll bar never covers the last column.
        let width = ui.available_width() - 10.0;
        let columns = ((width + gap) / (150.0 + gap)).floor().max(1.0) as usize;
        let card = (width - gap * (columns as f32 - 1.0)) / columns as f32;
        let row_height = card + 46.0;
        let rows = self.items.len().div_ceil(columns);
        let mut action: Option<GridAction> = None;
        let frame = self.frame;
        let count = self.items.len();
        let any_edited = self.items.iter().any(|i| !i.edit.is_empty());
        let (current_size, _) = self.cfg.active_spec();
        let current_size = current_size.short();
        let pinned: Vec<(String, String, String)> =
            self.cfg.pinned().map(|p| (p.id.clone(), p.name.clone(), p.spec.short())).collect();

        // Behind the cards: right-clicking the gaps gives the window's own menu.
        let background = ui.interact(ui.available_rect_before_wrap(), ui.scope_id().with("grid-background"), Sense::click());
        if !busy {
            widgets::context_menu(ui, &background, 210.0, |ui| Self::window_menu_rows(ui, &mut action, true, any_edited));
        }

        ui.spacing_mut().item_spacing.y = gap;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_height, rows, |ui, range| {
            for row in range {
                let (row_rect, _) = ui.allocate_exact_size(vec2(width + 10.0, row_height), Sense::hover());
                for col in 0..columns {
                    let index = row * columns + col;
                    let Some(item) = self.items.get_mut(index) else { break };
                    item.last_seen = frame;
                    let origin = row_rect.min + vec2(col as f32 * (card + gap), 0.0);
                    let tile = Rect::from_min_size(origin, vec2(card, card));
                    let whole = Rect::from_min_size(origin, vec2(card, row_height));
                    let response = ui.interact(whole, egui::Id::unique(("card", item.id)), Sense::click());
                    // `hovered()` turns false while the pointer is on the remove button, which sits on
                    // top of the card; that used to hide the button just as it was about to be clicked.
                    let menu_open = widgets::context_menu_open(&response);
                    let hover =
                        ui.ctx().animate_bool_with_time(response.id.with("h"), response.contains_pointer() || menu_open, 0.12);

                    if matches!(item.thumb, Thumb::None) {
                        self.loader.request(
                            item.id,
                            item.generation,
                            item.source.path.clone(),
                            item.edit.clone(),
                            self.cfg.settings.bar_color,
                        );
                        item.thumb = Thumb::Requested;
                    }

                    let painter = ui.painter();
                    painter.rect_filled(tile, 12.0, mix(p.well, p.control, hover * 0.6));
                    match &item.thumb {
                        Thumb::Ready(texture) => {
                            let size = texture.size_vec2();
                            let scale = ((card - 16.0) / size.x).min((card - 16.0) / size.y);
                            let shown = Rect::from_center_size(tile.center(), size * scale);
                            let appear = ui.ctx().animate_bool_with_time(response.id.with(("in", item.generation)), true, 0.2);
                            egui::Image::new(texture)
                                .corner_radius(5)
                                .tint(Color32::WHITE.gamma_multiply(appear))
                                .paint_at(ui, shown);
                        }
                        Thumb::Failed(_) => {
                            let icon = Rect::from_center_size(tile.center(), vec2(24.0, 24.0));
                            widgets::paint_icon(painter, icon, Icon::Warning, 22.0, p.text3);
                        }
                        _ => {}
                    }

                    // Name and sizes.
                    let painter = ui.painter();
                    let name = widgets::elided(ui, &item.name, theme::font(12.5), p.text, card - 4.0);
                    painter.galley(pos2(origin.x + 2.0, tile.bottom() + 7.0), name, p.text);
                    let detail = match (&item.thumb, item.natural) {
                        (Thumb::Failed(error), _) => error.clone(),
                        (_, Some((w, h))) => {
                            let (ow, oh) = pipeline::predicted_size(w, h, &item.edit, &spec, no_upscale);
                            if (ow, oh) == (w, h) { format!("{w} × {h}") } else { format!("{w} × {h}  →  {ow} × {oh}") }
                        }
                        _ => String::new(),
                    };
                    let detail = widgets::elided(ui, &detail, theme::font(11.5), p.text2, card - 4.0);
                    painter.galley(pos2(origin.x + 2.0, tile.bottom() + 24.0), detail, p.text2);

                    // Badges.
                    if !item.edit.is_empty() {
                        let badge = Rect::from_min_size(tile.min + vec2(8.0, 8.0), vec2(24.0, 24.0));
                        painter.rect_filled(badge, 12.0, p.accent);
                        widgets::paint_icon(painter, badge, Icon::Crop, 12.0, p.on_accent);
                    }
                    let status_badge = Rect::from_min_size(tile.max - vec2(32.0, 32.0), vec2(24.0, 24.0));
                    match &item.status {
                        Status::Saved(_) => {
                            painter.rect_filled(status_badge, 12.0, p.success);
                            widgets::paint_icon(painter, status_badge, Icon::Check, 12.0, Color32::WHITE);
                        }
                        Status::Failed(_) => {
                            painter.rect_filled(status_badge, 12.0, p.danger);
                            widgets::paint_icon(painter, status_badge, Icon::Close, 10.0, Color32::WHITE);
                        }
                        Status::Skipped => {
                            painter.rect_filled(status_badge, 12.0, p.text3);
                            painter.text(status_badge.center(), Align2::CENTER_CENTER, "–", theme::bold(13.0), Color32::WHITE);
                        }
                        Status::Idle => {}
                    }

                    // Remove button appears on hover.
                    if hover > 0.0 && !busy {
                        let close = Rect::from_min_size(pos2(tile.right() - 32.0, tile.top() + 8.0), vec2(24.0, 24.0));
                        let close_response = ui.interact(close, response.id.with("x"), Sense::click());
                        let painter = ui.painter();
                        let strong = if close_response.hovered() { 200 } else { 130 };
                        painter.rect_filled(close, 12.0, Color32::from_black_alpha((strong as f32 * hover) as u8));
                        widgets::paint_icon(painter, close, Icon::Close, 9.0, Color32::WHITE.gamma_multiply(hover));
                        if widgets::tip(close_response.on_hover_cursor(egui::CursorIcon::PointingHand), "Remove from the list")
                            .clicked()
                        {
                            action = Some(GridAction::Remove(index));
                        }
                    }

                    let openable = !matches!(item.thumb, Thumb::Failed(_));
                    if !busy {
                        widgets::context_menu(ui, &response, 240.0, |ui| {
                            if openable {
                                if widgets::menu_row(ui, "Crop & Rotate…", "", false).clicked() {
                                    action = Some(GridAction::Crop(index));
                                }
                                if widgets::menu_row(ui, "Rotate Left", "", false).clicked() {
                                    action = Some(GridAction::Turn(index, Op::RotateCcw));
                                }
                                if widgets::menu_row(ui, "Rotate Right", "", false).clicked() {
                                    action = Some(GridAction::Turn(index, Op::RotateCw));
                                }
                                if !item.edit.is_empty() && widgets::menu_row(ui, "Reset Crop & Rotation", "", false).clicked() {
                                    action = Some(GridAction::ResetEdit(index));
                                }
                                widgets::menu_separator(ui);
                                if widgets::menu_row(ui, "Resize This Photo", &current_size, false).clicked() {
                                    action = Some(GridAction::Resize(index, None));
                                }
                                for (id, name, size) in &pinned {
                                    if widgets::menu_row(ui, &format!("Resize to {name}"), size, false).clicked() {
                                        action = Some(GridAction::Resize(index, Some(id.clone())));
                                    }
                                }
                                widgets::menu_separator(ui);
                            }
                            if widgets::menu_row(ui, "Show in File Explorer", "", false).clicked() {
                                action = Some(GridAction::Reveal(item.source.path.clone()));
                            }
                            if let Status::Saved(saved) = &item.status {
                                if widgets::menu_row(ui, "Show Resized Copy", "", false).clicked() {
                                    action = Some(GridAction::Reveal(saved.clone()));
                                }
                            }
                            if widgets::menu_row(ui, "Copy File Path", "", false).clicked() {
                                action = Some(GridAction::CopyPath(item.source.path.clone()));
                            }
                            widgets::menu_separator(ui);
                            if widgets::menu_row(ui, "Remove from List", "", false).clicked() {
                                action = Some(GridAction::Remove(index));
                            }
                            if count > 1 && widgets::menu_row(ui, "Remove All Others", "", false).clicked() {
                                action = Some(GridAction::RemoveOthers(index));
                            }
                        });
                    }

                    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let response = match &item.status {
                        Status::Failed(error) => response.on_hover_text(error),
                        _ => response.on_hover_text("Click to crop or rotate. Right-click for more."),
                    };
                    // The click that dismisses a menu shouldn't also open the photo under it.
                    if response.clicked() && !busy && action.is_none() && openable && !self.menu_was_open {
                        action = Some(GridAction::Crop(index));
                    }
                }
            }
        });

        if let Some(action) = action {
            self.run_grid_action(ui.ctx(), action);
        }
    }

    fn size_section(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        widgets::section_info(
            ui,
            "Size",
            "The pixel size photos are saved at. Pick a preset or type a size; Fit, Crop, Stretch and Bars decide \
             what happens when a photo's shape doesn't match.",
        );

        // One pop-up holds every preset, however many there are.
        let (spec, preset) = self.cfg.active_spec();
        let original = preset.is_none() && spec.mode == ResizeMode::Original;
        let (title, detail) = match preset {
            Some(preset) => (preset.name.clone(), preset.spec.short()),
            None if original => ("Original size".to_owned(), String::new()),
            None => ("Custom".to_owned(), if spec.is_valid() { spec.short() } else { String::new() }),
        };
        enum Pick {
            Preset(String),
            Original,
            Custom,
        }
        let button = widgets::popup_button(ui, &title, &detail);
        let mut pick: Option<Pick> = None;
        let mut edit_presets = false;
        widgets::popup_menu(ui, &button, 0.0, |ui| {
            for preset in &self.cfg.presets {
                let selected = self.cfg.settings.selected_preset.as_deref() == Some(preset.id.as_str());
                if widgets::menu_row(ui, &preset.name, &preset.spec.short(), selected).clicked() {
                    pick = Some(Pick::Preset(preset.id.clone()));
                }
            }
            widgets::menu_separator(ui);
            if widgets::menu_row(ui, "Original size", "", original).clicked() {
                pick = Some(Pick::Original);
            }
            let custom = self.cfg.settings.selected_preset.is_none() && !original;
            if widgets::menu_row(ui, "Custom", "", custom).clicked() {
                pick = Some(Pick::Custom);
            }
            widgets::menu_separator(ui);
            if widgets::menu_row(ui, "Edit presets…", "", false).clicked() {
                edit_presets = true;
            }
        });
        if edit_presets {
            self.sheet = Some(Sheet::Presets(PresetsDialog::default()));
        }
        let picked = pick.is_some();
        match pick {
            Some(Pick::Preset(id)) => self.cfg.settings.selected_preset = Some(id),
            Some(Pick::Original) => {
                self.cfg.settings.selected_preset = None;
                self.cfg.settings.custom = ResizeSpec::ORIGINAL;
            }
            Some(Pick::Custom) => {
                // Start the custom size from whatever was selected, if that can be typed in.
                if preset_is_editable(&spec) {
                    self.cfg.settings.custom = spec;
                } else if !preset_is_editable(&self.cfg.settings.custom) {
                    self.cfg.settings.custom = ResizeSpec::fit(1920, 1920);
                }
                self.cfg.settings.selected_preset = None;
            }
            None => {}
        }
        if picked {
            self.result = None;
        }

        // The numbers are always in reach: typing here turns any preset into a custom size.
        let (spec, _) = self.cfg.active_spec();
        let mut edited = spec;
        if preset_is_editable(&edited) {
            let percent = edited.mode == ResizeMode::Percent;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if percent {
                    let mut value = edited.percent.round().clamp(0.0, 1000.0) as u32;
                    if widgets::number_field(ui, "size-pct", &mut value, 70.0, "50", 1000).changed() {
                        edited.percent = value as f32;
                    }
                } else {
                    let hint = if edited.mode == ResizeMode::Fit { "Auto" } else { "" };
                    widgets::number_field(ui, "size-w", &mut edited.width, 70.0, hint, 30_000);
                    ui.label(egui::RichText::new("×").color(p.text3));
                    widgets::number_field(ui, "size-h", &mut edited.height, 70.0, hint, 30_000);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut unit = percent as usize;
                    let tips = ["Set the size in pixels.", "Scale every photo by a percentage of its own size."];
                    if widgets::segmented_with(ui, "size-unit", &["px", "%"], &tips, &mut unit, Some(72.0)) {
                        edited.mode = if unit == 1 { ResizeMode::Percent } else { ResizeMode::Fit };
                        // Presets carry 100% as a placeholder; start somewhere useful.
                        if unit == 1 && !(edited.percent > 0.0 && edited.percent < 100.0) {
                            edited.percent = 50.0;
                        }
                    }
                });
            });
            if !percent {
                let modes = [ResizeMode::Fit, ResizeMode::Fill, ResizeMode::Stretch, ResizeMode::Pad];
                let mut index = modes.iter().position(|m| *m == edited.mode).unwrap_or(0);
                let tips = [
                    "Fit: the whole photo, scaled to fit inside the size. Proportions are kept, so one side may come out smaller.",
                    "Crop: exactly this size. The photo fills it and whatever sticks out is trimmed from the edges.",
                    "Stretch: exactly this size. Nothing is trimmed, but the photo is squashed or stretched to fit.",
                    "Bars: exactly this size. The whole photo is kept and the empty space is filled with bars.",
                ];
                if widgets::segmented_with(ui, "size-mode", &["Fit", "Crop", "Stretch", "Bars"], &tips, &mut index, None) {
                    edited.mode = modes[index];
                }
                if edited.mode == ResizeMode::Pad {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Bar colour").color(p.text2));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let colors = [PadColor::Black, PadColor::White, PadColor::Transparent];
                            let mut index = colors.iter().position(|c| *c == self.cfg.settings.bar_color).unwrap_or(0);
                            let tips = [
                                "Black bars.",
                                "White bars.",
                                "See-through bars. Kept in PNG, WebP and AVIF; they turn white in JPEG.",
                            ];
                            if widgets::segmented_with(ui, "bar-color", &["Black", "White", "Clear"], &tips, &mut index, Some(168.0)) {
                                self.cfg.settings.bar_color = colors[index];
                            }
                        });
                    });
                }
            }
        }
        if edited != spec {
            self.cfg.settings.custom = edited;
            self.cfg.settings.selected_preset = None;
            self.result = None;
        }

        widgets::caption(ui, &dialogs::mode_help(&edited));
        if self.cfg.settings.selected_preset.is_none()
            && edited.is_valid()
            && edited.mode != ResizeMode::Original
            && widgets::link(ui, "Save as preset…").clicked()
        {
            self.sheet = Some(Sheet::Presets(PresetsDialog::with_new(&mut self.cfg, edited)));
        }
    }

    fn format_section(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let s = &mut self.cfg.settings;
        widgets::section(ui, "Format");
        let button = widgets::popup_button(ui, s.format.label(), "");
        widgets::popup_menu(ui, &button, 0.0, |ui| {
            for (index, (format, label)) in FormatChoice::ALL.iter().enumerate() {
                if index == 1 {
                    widgets::menu_separator(ui);
                }
                if widgets::menu_row(ui, label, "", s.format == *format).clicked() {
                    s.format = *format;
                }
            }
        });
        widgets::tip(
            button,
            "The file type to save. “Same as original” keeps each photo's own type; types that can only be opened \
             (HEIC, JPEG XL, camera RAW) are saved as JPEG.",
        );
        if s.format.has_quality() {
            ui.add_space(2.0);
            let row = ui
                .horizontal(|ui| {
                    ui.label(egui::RichText::new("Quality").size(theme::BODY));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{}", s.quality)).color(p.text2));
                    });
                })
                .response;
            widgets::slider(ui, &mut s.quality, 30, 100);
            widgets::tip(
                row.interact(Sense::hover()),
                "Lower quality makes smaller files. Between 80 and 90 is hard to tell apart from the original. \
                 Applies to JPEG, WebP and AVIF.",
            );
        }
    }

    fn more_section(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let open = self.cfg.settings.more_open;
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
        let turn = widgets::animate(ui.ctx(), response.id.with("turn"), open, 0.18);
        let color = mix(p.text2, p.text, hover);
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, "More options", theme::bold(12.5), color);
        let chevron = Rect::from_center_size(rect.right_center() - vec2(8.0, 0.0), vec2(14.0, 14.0));
        let rotation = egui::emath::Rot2::from_angle(turn * std::f32::consts::FRAC_PI_2);
        let points: Vec<egui::Pos2> = [vec2(-2.5, -4.5), vec2(2.0, 0.0), vec2(-2.5, 4.5)]
            .iter()
            .map(|v| chevron.center() + rotation * *v)
            .collect();
        ui.painter().line(points, Stroke::new(1.5, color));
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.cfg.settings.more_open = !open;
        }

        // Fades in when opened; closing is immediate.
        let shown = widgets::animate(ui.ctx(), ui.scope_id().with("more-open"), open, 0.18);
        if open {
            ui.scope(|ui| {
                ui.set_opacity(shown);
                ui.spacing_mut().item_spacing.y = 4.0;
                let s = &mut self.cfg.settings;
                let limit = widgets::check_row(ui, "Limit file size", &mut s.limit_size);
                widgets::tip(
                    limit,
                    "Keeps every saved photo under the size you set. Quality is lowered first; if that isn't enough \
                     the photo is made a little smaller.",
                );
                if s.limit_size {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add_space(28.0);
                        ui.label(egui::RichText::new("At most").color(p.text2));
                        widgets::number_field(ui, "limit-kb", &mut s.limit_kb, 64.0, "500", 100_000);
                        ui.label(egui::RichText::new("KB").color(p.text2));
                    });
                    s.limit_kb = s.limit_kb.max(1);
                }
                let details = widgets::check_row(ui, "Keep photo details (EXIF)", &mut s.keep_metadata);
                widgets::tip(
                    details,
                    "Keeps the camera, date and location saved inside each photo. Turn off to remove them, \
                     for example before sharing online.",
                );
                let enlarge = widgets::check_row(ui, "Don't enlarge small photos", &mut s.no_upscale);
                widgets::tip(
                    enlarge,
                    "Photos already smaller than the chosen size keep their own size instead of being blown up \
                     and blurred. Crop and Stretch still produce the exact size.",
                );
                ui.add_space(2.0);
                if widgets::link(ui, "Saving and file names…").clicked() {
                    self.sheet = Some(Sheet::Settings(SettingsDialog::default()));
                }
            });
        }
    }

    fn action_area(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let count = self.items.len();
        let (spec, preset) = self.cfg.active_spec();
        let preset_name = preset.map(|p| p.name.clone()).unwrap_or_default();
        let replaces = output::replaces_originals(&self.sources(), &self.cfg.settings);

        if let Some(job) = &self.job {
            let fraction = job.finished as f32 / job.total.max(1) as f32;
            let shown = ui.ctx().animate_value_with_time(ui.scope_id().with("progress"), fraction, 0.2);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{} of {}", job.finished, job.total)).color(p.text2));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::link(ui, "Cancel").clicked() {
                        job.cancel.store(true, Ordering::Relaxed);
                    }
                });
            });
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().rect_filled(bar, 3.0, p.control);
            let mut fill = bar;
            fill.set_width((bar.width() * shown).max(6.0));
            ui.painter().rect_filled(fill, 3.0, p.accent);
            ui.add_space(26.0);
            ui.ctx().request_repaint();
            return;
        }

        if let Some(summary) = &self.result {
            let mut reveal = false;
            let mut toggle_errors = false;
            egui::Frame::new().fill(p.raised).stroke(Stroke::new(1.0, p.line)).corner_radius(10).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                let headline = if summary.cancelled {
                    format!("Stopped after {}", plural(summary.saved, "photo"))
                } else if summary.saved == 0 {
                    "Nothing was saved".to_owned()
                } else {
                    format!("{} saved", plural(summary.saved, "photo"))
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ok = summary.saved > 0 && summary.failed.is_empty();
                    let (dot, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 9.0, if ok { p.success } else { p.danger });
                    widgets::paint_icon(ui.painter(), dot, if ok { Icon::Check } else { Icon::Close }, 9.0, Color32::WHITE);
                    ui.label(egui::RichText::new(headline).font(theme::bold(theme::BODY)));
                });
                let mut detail = Vec::new();
                if summary.saved > 0 && summary.bytes_out > 0 {
                    detail.push(format!("{} → {}", output::human_size(summary.bytes_in), output::human_size(summary.bytes_out)));
                }
                if summary.skipped > 0 {
                    detail.push(format!("{} skipped", summary.skipped));
                }
                if !detail.is_empty() {
                    widgets::caption(ui, &detail.join("  ·  "));
                }
                ui.horizontal(|ui| {
                    if summary.reveal.is_some() && widgets::link(ui, "Show in folder").clicked() {
                        reveal = true;
                    }
                    if !summary.failed.is_empty() {
                        let label = format!("{} failed", plural(summary.failed.len(), "photo"));
                        if widgets::link(ui, &label).clicked() {
                            toggle_errors = true;
                        }
                    }
                });
                if self.show_errors {
                    egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                        for (name, error) in &summary.failed {
                            widgets::caption(ui, &format!("{name}: {error}"));
                        }
                    });
                }
            });
            if reveal {
                if let Some(path) = &summary.reveal {
                    shell::reveal(path);
                }
            }
            if toggle_errors {
                self.show_errors = !self.show_errors;
            }
            ui.add_space(4.0);
        } else {
            let destination = output::describe_destination(&self.sources(), &self.cfg.settings);
            let link = if replaces {
                widgets::link_colored(ui, &destination, p.danger)
            } else {
                widgets::link(ui, &destination)
            };
            if link.on_hover_text("Change where photos are saved").clicked() {
                self.sheet = Some(Sheet::Settings(SettingsDialog::default()));
            }
        }

        // Say plainly when pressing the button destroys the originals.
        let verb = if replaces {
            "Replace"
        } else if spec.mode == ResizeMode::Original {
            "Save"
        } else {
            "Resize"
        };
        let label = if count == 1 { format!("{verb} Photo") } else { format!("{verb} {count} Photos") };
        let ready = count > 0 && spec.is_valid();
        if Btn::primary(&label).full_width().height(40.0).enabled(ready).show(ui).clicked() {
            let ctx = ui.ctx().clone();
            self.start_job(&ctx, None, spec, preset_name, false);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        egui::Panel::bottom("actions")
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 10, bottom: 18 }))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                self.action_area(ui);
            });
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 18, bottom: 8 }).show(ui, |ui| {
                ui.add_enabled_ui(self.job.is_none(), |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    self.size_section(ui);
                    ui.add_space(12.0);
                    self.format_section(ui);
                    ui.add_space(10.0);
                    self.more_section(ui);
                });
            });
        });
    }

    fn main_view(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        if self.items.is_empty() {
            egui::CentralPanel::no_frame().show(ui, |ui| self.empty_state(ui));
            return;
        }
        egui::Panel::right("sidebar")
            .exact_size(SIDEBAR_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.surface))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 6, top: 14, bottom: 0 }).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 12, top: 0, bottom: 6 }).show(ui, |ui| self.header(ui));
                egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 14, top: 0, bottom: 0 }).show(ui, |ui| self.grid(ui));
            });
            // Drop highlight over the photo area.
            let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
            let t = ui.ctx().animate_bool_with_time(ui.scope_id().with("drop"), hovering, 0.15);
            if t > 0.0 {
                let rect = ui.max_rect().shrink(10.0);
                ui.painter().rect_filled(rect, 14.0, p.accent_soft.gamma_multiply(0.85 * t));
                widgets::dashed_rect(ui.painter(), rect, 14.0, Stroke::new(1.5, p.accent.gamma_multiply(t)));
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Drop to add", theme::bold(17.0), p.accent.gamma_multiply(t));
            }
        });
    }

    fn open_editor(&mut self, ctx: &egui::Context, index: usize) {
        let Some(item) = self.items.get(index) else { return };
        let editor = CropEditor::open(ctx, item.id, item.source.path.clone(), item.name.clone(), &item.edit, &self.cfg);
        self.view = View::Crop(Box::new(editor));
    }

    /// The preset list shown on the editor's Presets tab. Returns true when one was picked.
    fn preset_list(&mut self, ui: &mut Ui) -> bool {
        widgets::section_info(
            ui,
            "Presets",
            "Click a preset to use it, just as the right-click menu would: it sets the size, and if the preset \
             crops to a shape the selection takes that shape.",
        );
        let mut picked = false;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let (spec, _) = self.cfg.active_spec();
            let original = self.cfg.settings.selected_preset.is_none() && spec.mode == ResizeMode::Original;
            let mut choice: Option<Option<String>> = None;
            for preset in &self.cfg.presets {
                let selected = self.cfg.settings.selected_preset.as_deref() == Some(preset.id.as_str());
                let row = widgets::menu_row(ui, &preset.name, &preset.spec.short(), selected);
                if row.clicked() {
                    choice = Some(Some(preset.id.clone()));
                }
                widgets::tip(row, &preset.spec.describe());
            }
            if widgets::menu_row(ui, "Original size", "", original).clicked() {
                choice = Some(None);
            }
            match choice {
                Some(Some(id)) => {
                    self.cfg.settings.selected_preset = Some(id);
                    picked = true;
                }
                Some(None) => {
                    self.cfg.settings.selected_preset = None;
                    self.cfg.settings.custom = ResizeSpec::ORIGINAL;
                    picked = true;
                }
                None => {}
            }
        });
        if picked {
            self.result = None;
        }
        ui.add_space(8.0);
        if Btn::new("Edit Presets…").icon(Icon::Gear).show(ui).clicked() {
            self.sheet = Some(Sheet::Presets(PresetsDialog::default()));
        }
        picked
    }

    fn crop_view(&mut self, ui: &mut Ui) {
        // The editor is lifted out while it draws so it can call back into the window.
        let View::Crop(mut editor) = std::mem::replace(&mut self.view, View::Main) else { return };
        let quick = self.quick_crop;
        let item_id = editor.item_id;
        let index = self.items.iter().position(|i| i.id == item_id).unwrap_or(0);
        let destination = output::describe_destination(
            &self.items.iter().filter(|i| i.id == item_id).map(|i| i.source.clone()).collect::<Vec<_>>(),
            &self.cfg.settings,
        );
        let scene = crop::Scene {
            quick,
            busy: self.job.is_some(),
            destination: &destination,
            position: (index, self.items.len()),
        };
        let event = editor.show(ui, self, &scene);
        let ctx = ui.ctx().clone();
        let apply = |app: &mut Self, edit: Edit| {
            if let Some(item) = app.items.iter_mut().find(|i| i.id == item_id) {
                if item.edit != edit {
                    item.edit = edit;
                    item.generation += 1;
                    item.thumb = Thumb::None;
                    item.status = Status::Idle;
                }
            }
        };
        match event {
            None => self.view = View::Crop(editor),
            Some(crop::Event::Cancel) => {
                if quick {
                    self.view = View::Crop(editor);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Some(crop::Event::Done(edit)) => {
                apply(self, edit);
                if quick {
                    self.view = View::Crop(editor);
                    let (spec, preset) = self.cfg.active_spec();
                    let name = preset.map(|p| p.name.clone()).unwrap_or_else(|| "Crop".into());
                    self.start_job(&ctx, Some(item_id), spec, name, true);
                } else {
                    self.result = None;
                }
            }
            Some(crop::Event::MoreOptions(edit)) => {
                apply(self, edit);
                self.quick_crop = false;
            }
            Some(crop::Event::Step(edit, delta)) => {
                apply(self, edit);
                let count = self.items.len() as isize;
                if count > 0 {
                    let next = (index as isize + delta).rem_euclid(count) as usize;
                    self.open_editor(&ctx, next);
                }
            }
        }
    }

    fn sheets(&mut self, ctx: &egui::Context) {
        let keep = match &mut self.sheet {
            Some(Sheet::Presets(dialog)) => dialog.show(ctx, &mut self.cfg),
            Some(Sheet::Settings(dialog)) => dialog.show(ctx, &mut self.cfg, &mut self.updater),
            Some(Sheet::Help) => dialogs::help(ctx),
            None => {
                // Rewind the entrance so the next sheet fades in again.
                widgets::animate(ctx, dialogs::sheet_fade_id(), false, 0.0);
                return;
            }
        };
        if !keep {
            self.sheet = None;
            self.cfg.sanitize();
        }
    }
}

/// Sizes that can be typed straight into the sidebar fields.
fn preset_is_editable(spec: &ResizeSpec) -> bool {
    !matches!(spec.mode, ResizeMode::Original | ResizeMode::Ratio)
}

impl crop::Host for App {
    fn config(&self) -> &Config {
        &self.cfg
    }

    fn size_tab(&mut self, ui: &mut Ui) {
        self.size_section(ui);
    }

    fn presets_tab(&mut self, ui: &mut Ui) -> bool {
        self.preset_list(ui)
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.frame += 1;
        let ctx = ui.ctx().clone();
        self.menu_was_open = egui::Popup::is_any_open(&ctx);
        self.handle_drops(&ctx);
        let open_shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O);
        if ctx.input_mut(|i| i.consume_shortcut(&open_shortcut))
            && self.job.is_none()
            && self.sheet.is_none()
            && matches!(self.view, View::Main)
        {
            self.pick_photos();
        }
        self.poll_thumbs(&ctx);
        self.poll_job(&ctx);
        self.updater.poll();

        let p = Palette::of(ui);
        ui.painter().rect_filled(ui.max_rect(), CornerRadius::ZERO, p.bg);
        match self.view {
            View::Main => self.main_view(ui),
            View::Crop(_) => self.crop_view(ui),
        }
        self.sheets(&ctx);
        self.persist(&ctx);
    }
}

fn window_icon() -> Option<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../../assets/icon.png")).ok()?.to_rgba8();
    Some(egui::IconData { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

pub fn run(launch: Launch, incoming: Option<Receiver<Vec<PathBuf>>>) -> eframe::Result {
    let quick = matches!(launch, Launch::Crop(_));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(if quick { "Crop – Quick Photo Resizer" } else { "Quick Photo Resizer" })
        .with_inner_size(if quick { [940.0, 680.0] } else { [960.0, 660.0] })
        .with_min_inner_size([720.0, 520.0])
        .with_drag_and_drop(true);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        "Quick Photo Resizer",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, launch, incoming)))),
    )
}
