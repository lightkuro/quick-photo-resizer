//! Command line handling and the windowless modes used by the Explorer menu.

use crate::core::config::Config;
use crate::core::output;
use crate::core::pipeline::{Edit, RenderOptions};
use crate::{instance, shell};
use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "\
Usage:
  quick-photo-resizer [photos or folders…]      Open the window
  quick-photo-resizer --crop <photo>            Crop one photo
  quick-photo-resizer --preset <id> <paths…>    Apply a saved preset, no window
  quick-photo-resizer --register                Add the File Explorer right-click menu
  quick-photo-resizer --unregister              Remove it";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Open(Vec<PathBuf>),
    Crop(PathBuf),
    Preset { id: String, paths: Vec<PathBuf> },
    Register,
    Unregister,
    Help,
    Invalid(String),
}

pub fn parse(args: Vec<OsString>) -> Command {
    let mut args = args.into_iter();
    let Some(first) = args.next() else { return Command::Open(Vec::new()) };
    let rest = |args: std::vec::IntoIter<OsString>| args.map(PathBuf::from).collect::<Vec<_>>();
    match first.to_str() {
        Some("--crop") => match args.next() {
            Some(path) => Command::Crop(PathBuf::from(path)),
            None => Command::Invalid("--crop needs a photo.".into()),
        },
        Some("--preset") => {
            let Some(id) = args.next() else { return Command::Invalid("--preset needs a preset id.".into()) };
            let paths = rest(args);
            if paths.is_empty() {
                return Command::Invalid("--preset needs at least one photo or folder.".into());
            }
            Command::Preset { id: id.to_string_lossy().into_owned(), paths }
        }
        Some("--register") => Command::Register,
        Some("--unregister") => Command::Unregister,
        Some("--help" | "-h" | "/?") => Command::Help,
        Some(flag) if flag.starts_with("--") => Command::Invalid(format!("Unknown option {flag}.")),
        _ => {
            let mut paths = vec![PathBuf::from(first)];
            paths.extend(rest(args));
            Command::Open(paths)
        }
    }
}

/// Apply a preset to files and folders without showing a window.
pub fn run_preset(id: &str, paths: &[PathBuf]) -> i32 {
    let cfg = Config::load();
    let Some(preset) = cfg.preset(id) else {
        shell::message(
            "Quick Photo Resizer",
            "That preset no longer exists. Open Quick Photo Resizer to refresh the right-click menu.",
            true,
        );
        return 2;
    };
    let sources = output::collect(paths, &cfg.settings);
    if sources.is_empty() {
        shell::message("Quick Photo Resizer", "There are no photos to resize here.", true);
        return 1;
    }
    let _slot = instance::work_slot();
    let opts = RenderOptions::from_settings(&cfg.settings, preset.spec);
    let failures: Vec<String> = {
        use rayon::prelude::*;
        sources
            .par_iter()
            .filter_map(|source| {
                output::process(source, &Edit::default(), &opts, &cfg.settings, &preset.name)
                    .err()
                    .map(|e| format!("{}: {e:#}", source.path.file_name().unwrap_or_default().to_string_lossy()))
            })
            .collect()
    };
    if failures.is_empty() {
        return 0;
    }
    let mut text = failures.iter().take(8).cloned().collect::<Vec<_>>().join("\n");
    if failures.len() > 8 {
        text.push_str(&format!("\n…and {} more", failures.len() - 8));
    }
    shell::message("Some photos couldn't be resized", &text, true);
    1
}

/// `--register` / `--unregister`: switch the Explorer menu on or off.
pub fn set_menu(enabled: bool) -> i32 {
    let mut cfg = Config::load();
    cfg.settings.context_menu = enabled;
    match shell::sync(&cfg) {
        Ok(()) => {
            let _ = cfg.save();
            0
        }
        Err(error) => {
            shell::message("Quick Photo Resizer", &format!("Couldn't update the right-click menu.\n\n{error:#}"), true);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_every_mode() {
        assert_eq!(parse(args(&[])), Command::Open(vec![]));
        assert_eq!(parse(args(&["a.jpg", "dir"])), Command::Open(vec!["a.jpg".into(), "dir".into()]));
        assert_eq!(parse(args(&["--crop", "a.jpg"])), Command::Crop("a.jpg".into()));
        assert_eq!(
            parse(args(&["--preset", "large", "a.jpg", "b.jpg"])),
            Command::Preset { id: "large".into(), paths: vec!["a.jpg".into(), "b.jpg".into()] }
        );
        assert_eq!(parse(args(&["--register"])), Command::Register);
        assert_eq!(parse(args(&["--unregister"])), Command::Unregister);
        assert!(matches!(parse(args(&["--crop"])), Command::Invalid(_)));
        assert!(matches!(parse(args(&["--preset", "x"])), Command::Invalid(_)));
        assert!(matches!(parse(args(&["--nope"])), Command::Invalid(_)));
    }
}
