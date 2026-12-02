//! Persistent settings and presets.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How a target size is applied to a photo.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ResizeMode {
    /// Leave the pixel size alone (useful for crop / convert / compress only).
    Original,
    /// Scale to fit inside `width` x `height`, keeping proportions. A zero
    /// dimension is unconstrained.
    #[default]
    Fit,
    /// Centre-crop to the target proportions, then scale to exactly
    /// `width` x `height`.
    Fill,
    /// Scale to exactly `width` x `height`, ignoring proportions.
    Stretch,
    /// Fit inside `width` x `height`, then fill the rest with bars so the
    /// result is exactly that size.
    Pad,
    /// Centre-crop to the `width`:`height` ratio without scaling.
    Ratio,
    /// Scale by `percent`.
    Percent,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct ResizeSpec {
    pub mode: ResizeMode,
    pub width: u32,
    pub height: u32,
    pub percent: f32,
}

impl Default for ResizeSpec {
    fn default() -> Self {
        Self { mode: ResizeMode::Fit, width: 1920, height: 1920, percent: 50.0 }
    }
}

impl ResizeSpec {
    pub const ORIGINAL: Self =
        Self { mode: ResizeMode::Original, width: 0, height: 0, percent: 100.0 };

    pub fn fit(width: u32, height: u32) -> Self {
        Self { mode: ResizeMode::Fit, width, height, percent: 100.0 }
    }
    pub fn fill(width: u32, height: u32) -> Self {
        Self { mode: ResizeMode::Fill, width, height, percent: 100.0 }
    }
    pub fn ratio(width: u32, height: u32) -> Self {
        Self { mode: ResizeMode::Ratio, width, height, percent: 100.0 }
    }
    pub fn percent(percent: f32) -> Self {
        Self { mode: ResizeMode::Percent, width: 0, height: 0, percent }
    }

    /// Whether the spec has enough information to run.
    pub fn is_valid(&self) -> bool {
        match self.mode {
            ResizeMode::Original => true,
            ResizeMode::Fit => self.width > 0 || self.height > 0,
            ResizeMode::Fill | ResizeMode::Stretch | ResizeMode::Pad | ResizeMode::Ratio => {
                self.width > 0 && self.height > 0
            }
            ResizeMode::Percent => self.percent > 0.0,
        }
    }

    /// Short human description, e.g. "Fit 1920 × 1080".
    pub fn describe(&self) -> String {
        match self.mode {
            ResizeMode::Original => "Original size".into(),
            ResizeMode::Fit => match (self.width, self.height) {
                (w, 0) => format!("Width {w} px"),
                (0, h) => format!("Height {h} px"),
                (w, h) if w == h => format!("Longest side {w} px"),
                (w, h) => format!("Fit {w} × {h}"),
            },
            ResizeMode::Fill => format!("Crop to {} × {}", self.width, self.height),
            ResizeMode::Stretch => format!("Stretch to {} × {}", self.width, self.height),
            ResizeMode::Pad => format!("{} × {} with bars", self.width, self.height),
            ResizeMode::Ratio => format!("Crop to {}:{}", self.width, self.height),
            ResizeMode::Percent => format!("{}%", trim_float(self.percent)),
        }
    }
}

impl ResizeSpec {
    /// Compact form for menus, e.g. "1920 px" or "1080 × 1080".
    pub fn short(&self) -> String {
        match self.mode {
            ResizeMode::Original => "Original".into(),
            ResizeMode::Fit => match (self.width, self.height) {
                (w, 0) => format!("{w} wide"),
                (0, h) => format!("{h} tall"),
                (w, h) if w == h => format!("{w} px"),
                (w, h) => format!("{w} × {h}"),
            },
            ResizeMode::Fill | ResizeMode::Stretch | ResizeMode::Pad => format!("{} × {}", self.width, self.height),
            ResizeMode::Ratio => format!("{}:{}", self.width, self.height),
            ResizeMode::Percent => format!("{}%", trim_float(self.percent)),
        }
    }
}

pub fn trim_float(v: f32) -> String {
    if (v - v.round()).abs() < 0.005 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Preset {
    /// Stable identifier, used by the Explorer menu (`--preset <id>`).
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub spec: ResizeSpec,
    /// Shown in the Explorer right-click menu (at most [`MAX_PINNED`]).
    #[serde(default)]
    pub pinned: bool,
}

pub const MAX_PINNED: usize = 4;

/// Where individually added photos are saved.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileOutput {
    /// Next to the original, with the name pattern applied.
    #[default]
    Suffix,
    /// In a subfolder next to the original.
    Subfolder,
    /// In one chosen folder.
    Custom,
    /// Replace the original.
    Overwrite,
}

/// Where photos that came from an added folder are saved.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FolderOutput {
    /// A new folder next to the source folder, e.g. `Trip` -> `Trip_resized`.
    #[default]
    Sibling,
    /// A subfolder inside the source folder.
    Subfolder,
    /// In one chosen folder.
    Custom,
    /// Replace the originals.
    Overwrite,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FormatChoice {
    /// Keep each photo's own format.
    #[default]
    Same,
    Jpeg,
    Png,
    WebP,
    Avif,
    Tiff,
    Bmp,
    Gif,
}

impl FormatChoice {
    pub const ALL: [(Self, &'static str); 8] = [
        (Self::Same, "Same as original"),
        (Self::Jpeg, "JPEG"),
        (Self::Png, "PNG"),
        (Self::WebP, "WebP"),
        (Self::Avif, "AVIF"),
        (Self::Tiff, "TIFF"),
        (Self::Bmp, "BMP"),
        (Self::Gif, "GIF"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(f, _)| *f == self).map(|(_, l)| *l).unwrap_or("")
    }

    /// Whether the quality slider does anything for this choice.
    pub fn has_quality(self) -> bool {
        matches!(self, Self::Same | Self::Jpeg | Self::WebP | Self::Avif)
    }
}

/// Colour of the bars added by [`ResizeMode::Pad`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PadColor {
    #[default]
    Black,
    White,
    /// Kept in PNG, WebP and AVIF; becomes white in formats without transparency.
    Transparent,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Conflict {
    /// Add " (2)", " (3)" ... to the new file.
    #[default]
    KeepBoth,
    /// Replace the existing file.
    Replace,
    /// Leave the existing file and skip this photo.
    Skip,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    // Saving
    pub file_output: FileOutput,
    pub folder_output: FolderOutput,
    pub custom_folder: Option<PathBuf>,
    pub subfolder_name: String,
    pub folder_suffix: String,
    /// Tokens: {name} {w} {h} {preset}
    pub name_pattern: String,
    /// Also apply the name pattern when saving into a separate folder.
    pub rename_in_folders: bool,
    pub conflict: Conflict,
    pub include_subfolders: bool,
    pub open_when_done: bool,

    // Encoding
    pub format: FormatChoice,
    pub quality: u8,
    pub limit_size: bool,
    pub limit_kb: u32,
    pub keep_metadata: bool,
    pub no_upscale: bool,
    pub bar_color: PadColor,

    // App
    pub theme: ThemeChoice,
    /// Size of the whole interface; 1.0 is the system's own scale.
    pub ui_scale: f32,
    /// Offer test builds (pre-releases) when checking for updates.
    pub test_updates: bool,
    pub context_menu: bool,
    /// Preset selected in the main window (`None` = custom size).
    pub selected_preset: Option<String>,
    pub custom: ResizeSpec,
    pub more_open: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            file_output: FileOutput::Suffix,
            folder_output: FolderOutput::Sibling,
            custom_folder: None,
            subfolder_name: "Resized".into(),
            folder_suffix: "_resized".into(),
            name_pattern: "{name}_{w}x{h}".into(),
            rename_in_folders: false,
            conflict: Conflict::KeepBoth,
            include_subfolders: false,
            open_when_done: false,
            format: FormatChoice::Same,
            quality: 85,
            limit_size: false,
            limit_kb: 500,
            keep_metadata: true,
            no_upscale: true,
            bar_color: PadColor::Black,
            theme: ThemeChoice::System,
            ui_scale: 1.0,
            test_updates: false,
            context_menu: false,
            selected_preset: Some("large".into()),
            custom: ResizeSpec::fit(1920, 1080),
            more_open: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub presets: Vec<Preset>,
    pub settings: Settings,
}

impl Default for Config {
    fn default() -> Self {
        let p = |id: &str, name: &str, spec: ResizeSpec, pinned: bool| Preset {
            id: id.into(),
            name: name.into(),
            spec,
            pinned,
        };
        Self {
            version: 1,
            presets: vec![
                p("large", "Large", ResizeSpec::fit(1920, 1920), true),
                p("medium", "Medium", ResizeSpec::fit(1280, 1280), true),
                p("small", "Small", ResizeSpec::fit(800, 800), false),
                p("fullhd", "Full HD", ResizeSpec::fill(1920, 1080), false),
                p("square", "Square", ResizeSpec::fill(1080, 1080), true),
                p("wide", "16:9", ResizeSpec::ratio(16, 9), true),
                p("half", "Half", ResizeSpec::percent(50.0), false),
            ],
            settings: Settings::default(),
        }
    }
}

impl Config {
    /// Directory holding `config.json`. A `quick-photo-resizer.json` next to
    /// the executable switches to portable mode.
    pub fn path() -> PathBuf {
        if let Some(dir) = std::env::var_os("QPR_CONFIG_DIR") {
            return PathBuf::from(dir).join("config.json");
        }
        if let Some(portable) = portable_path() {
            if portable.exists() {
                return portable;
            }
        }
        data_dir().join("config.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        let mut cfg: Config = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        cfg.sanitize();
        cfg
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    /// Repair anything a hand-edited or older config could get wrong.
    pub fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for p in &mut self.presets {
            if p.id.trim().is_empty() || !seen.insert(p.id.clone()) {
                p.id = self_unique_id(&seen);
                seen.insert(p.id.clone());
            }
        }
        let mut pinned = 0;
        for p in &mut self.presets {
            if p.pinned {
                pinned += 1;
                if pinned > MAX_PINNED {
                    p.pinned = false;
                }
            }
        }
        let s = &mut self.settings;
        s.quality = s.quality.clamp(1, 100);
        if !s.ui_scale.is_finite() {
            s.ui_scale = 1.0;
        }
        s.ui_scale = s.ui_scale.clamp(0.75, 2.0);
        s.limit_kb = s.limit_kb.max(1);
        if s.subfolder_name.trim().is_empty() {
            s.subfolder_name = "Resized".into();
        }
        if s.folder_suffix.trim().is_empty() {
            s.folder_suffix = "_resized".into();
        }
        if !s.name_pattern.contains("{name}") {
            s.name_pattern = "{name}_{w}x{h}".into();
        }
        if let Some(id) = &s.selected_preset {
            if !self.presets.iter().any(|p| &p.id == id) {
                s.selected_preset = None;
            }
        }
    }

    pub fn preset(&self, id: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == id)
    }

    pub fn pinned(&self) -> impl Iterator<Item = &Preset> {
        self.presets.iter().filter(|p| p.pinned).take(MAX_PINNED)
    }

    pub fn pinned_count(&self) -> usize {
        self.presets.iter().filter(|p| p.pinned).count()
    }

    pub fn new_preset_id(&self) -> String {
        let seen: std::collections::HashSet<String> =
            self.presets.iter().map(|p| p.id.clone()).collect();
        self_unique_id(&seen)
    }

    /// The size the main window currently applies, with its display name.
    pub fn active_spec(&self) -> (ResizeSpec, Option<&Preset>) {
        match self.settings.selected_preset.as_deref().and_then(|id| self.preset(id)) {
            Some(p) => (p.spec, Some(p)),
            None => (self.settings.custom, None),
        }
    }
}

fn self_unique_id(seen: &std::collections::HashSet<String>) -> String {
    let mut n = 1;
    loop {
        let id = format!("p{n}");
        if !seen.contains(&id) {
            return id;
        }
        n += 1;
    }
}

fn portable_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("quick-photo-resizer.json"))
}

/// Per-user data directory (`%APPDATA%\QuickPhotoResizer` on Windows).
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("QPR_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("QuickPhotoResizer")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = Config::default();
        cfg.settings.quality = 70;
        cfg.presets[0].name = "Huge".into();
        cfg.save_to(&path).unwrap();
        let back = Config::load_from(&path);
        assert_eq!(back, cfg);
    }

    #[test]
    fn tolerates_partial_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"settings":{"quality":250}}"#).unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.settings.quality, 100);
        assert!(!cfg.presets.is_empty());
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Config::load_from(&path), Config::default());
    }

    #[test]
    fn sanitize_caps_pins_and_fixes_ids() {
        let mut cfg = Config::default();
        for p in &mut cfg.presets {
            p.pinned = true;
            p.id = "dup".into();
        }
        cfg.sanitize();
        assert_eq!(cfg.pinned_count(), MAX_PINNED);
        let ids: std::collections::HashSet<_> = cfg.presets.iter().map(|p| &p.id).collect();
        assert_eq!(ids.len(), cfg.presets.len());
    }
}
