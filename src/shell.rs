//! Windows integration: the File Explorer right-click menu, revealing files
//! and message boxes for the windowless modes.

use crate::core::config::Config;
use std::path::Path;

/// One entry of the "Quick Resize" submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    pub key: String,
    pub title: String,
    /// Arguments placed before the quoted path.
    pub args: String,
    pub folders: bool,
    pub separator_before: bool,
    /// Only offered when a single item is selected.
    pub single: bool,
}

/// The submenu as currently configured: Resize, Crop, then pinned presets.
pub fn menu_entries(cfg: &Config) -> Vec<MenuEntry> {
    let mut entries = vec![
        MenuEntry {
            key: "10open".into(),
            title: "Resize…".into(),
            args: String::new(),
            folders: true,
            separator_before: false,
            single: false,
        },
        MenuEntry {
            key: "20crop".into(),
            title: "Crop…".into(),
            args: "--crop".into(),
            folders: false,
            separator_before: false,
            single: true,
        },
    ];
    for (i, preset) in cfg.pinned().enumerate() {
        let id: String = preset.id.chars().filter(|c| *c != '"' && *c != '%').collect();
        entries.push(MenuEntry {
            key: format!("3{i}preset"),
            title: format!("{}  ({})", preset.name.trim(), preset.spec.describe()),
            args: format!("--preset \"{id}\""),
            folders: true,
            separator_before: i == 0,
            single: false,
        });
    }
    entries
}

pub fn supported() -> bool {
    cfg!(windows)
}

/// Make the registry match `cfg.settings.context_menu`.
pub fn sync(cfg: &Config) -> anyhow::Result<()> {
    if cfg.settings.context_menu {
        imp::register(&menu_entries(cfg))
    } else {
        imp::unregister()
    }
}

/// Open the containing folder with the file selected.
pub fn reveal(path: &Path) {
    imp::reveal(path);
}

/// Open a file with whatever program the system uses for it.
pub fn open(path: &Path) {
    imp::open(path);
}

/// The licence notices of the components this app is built from. They are
/// part of the program so that they travel with every copy of it.
pub const NOTICES: &str = include_str!("../THIRD-PARTY-NOTICES.txt");

/// Write the notices to a text file and open it.
pub fn show_notices() -> std::io::Result<()> {
    let path = std::env::temp_dir().join("Quick Photo Resizer - Third-Party Notices.txt");
    // Notepad on older Windows only breaks lines at CR LF.
    let text = if cfg!(windows) { NOTICES.replace("\r\n", "\n").replace('\n', "\r\n") } else { NOTICES.to_owned() };
    std::fs::write(&path, text)?;
    open(&path);
    Ok(())
}

/// Blocking message box, for modes that have no window of their own.
pub fn message(title: &str, text: &str, error: bool) {
    eprintln!("{title}: {text}");
    if cfg!(windows) || std::env::var_os("DISPLAY").is_some() {
        rfd::MessageDialog::new()
            .set_title(title)
            .set_description(text)
            .set_level(if error { rfd::MessageLevel::Error } else { rfd::MessageLevel::Info })
            .show();
    }
}

#[cfg(windows)]
mod imp {
    use super::MenuEntry;
    use crate::core::pipeline::all_extensions;
    use anyhow::{Context, Result};
    use std::path::Path;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    const VERB: &str = "QuickPhotoResizer";
    /// Read by the optional Windows 11 shell extension.
    const SHARED: &str = "Software\\QuickPhotoResizer\\Menu";

    fn parents() -> Vec<String> {
        let mut keys: Vec<String> = all_extensions()
            .map(|ext| format!("Software\\Classes\\SystemFileAssociations\\.{ext}\\shell\\{VERB}"))
            .collect();
        keys.push(format!("Software\\Classes\\Directory\\shell\\{VERB}"));
        keys
    }

    fn delete_tree(root: &RegKey, path: &str) -> Result<()> {
        match root.delete_subkey_all(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("deleting {path}")),
        }
    }

    pub fn register(entries: &[MenuEntry]) -> Result<()> {
        let exe = std::env::current_exe().context("locating the app")?;
        let exe = exe.to_string_lossy().into_owned();
        let root = RegKey::predef(HKEY_CURRENT_USER);

        // Nothing to do when the menu already matches (checked on every launch).
        let signature = format!("{exe}|{entries:?}");
        let current: Option<String> = root.open_subkey(SHARED).ok().and_then(|key| key.get_value("Signature").ok());
        let installed = parents().iter().all(|parent| root.open_subkey(parent).is_ok());
        if installed && current.as_deref() == Some(signature.as_str()) {
            return Ok(());
        }

        for parent in parents() {
            let for_folders = parent.contains("\\Directory\\");
            delete_tree(&root, &parent)?;
            let (key, _) = root.create_subkey(&parent).with_context(|| format!("creating {parent}"))?;
            key.set_value("MUIVerb", &"Quick Resize")?;
            key.set_value("Icon", &format!("\"{exe}\",0"))?;
            key.set_value("SubCommands", &"")?;
            key.set_value("MultiSelectModel", &"Player")?;
            let mut pending_separator = false;
            for entry in entries {
                if for_folders && !entry.folders {
                    pending_separator |= entry.separator_before;
                    continue;
                }
                let (item, _) = key.create_subkey(format!("shell\\{}", entry.key))?;
                // "&" would otherwise underline the next letter.
                item.set_value("MUIVerb", &entry.title.replace('&', "&&"))?;
                item.set_value("MultiSelectModel", &if entry.single { "Single" } else { "Player" })?;
                if entry.separator_before || pending_separator {
                    item.set_value("CommandFlags", &0x20u32)?;
                    pending_separator = false;
                }
                let (command, _) = item.create_subkey("command")?;
                let line = if entry.args.is_empty() {
                    format!("\"{exe}\" \"%1\"")
                } else {
                    format!("\"{exe}\" {} \"%1\"", entry.args)
                };
                command.set_value("", &line)?;
            }
        }

        delete_tree(&root, SHARED)?;
        let (shared, _) = root.create_subkey(SHARED)?;
        shared.set_value("Exe", &exe)?;
        shared.set_value("Signature", &signature)?;
        for entry in entries {
            let (item, _) = shared.create_subkey(&entry.key)?;
            item.set_value("Title", &entry.title)?;
            item.set_value("Args", &entry.args)?;
            item.set_value("Folders", &(entry.folders as u32))?;
            item.set_value("Separator", &(entry.separator_before as u32))?;
            item.set_value("Single", &(entry.single as u32))?;
        }
        Ok(())
    }

    pub fn unregister() -> Result<()> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        for parent in parents() {
            delete_tree(&root, &parent)?;
        }
        delete_tree(&root, SHARED)?;
        Ok(())
    }

    pub fn reveal(path: &Path) {
        use std::os::windows::process::CommandExt;
        // explorer.exe parses its own command line, so pass the argument raw.
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }

    pub fn open(path: &Path) {
        // Given a file, Explorer hands it to the program registered for its type.
        let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    }
}

#[cfg(not(windows))]
mod imp {
    use super::MenuEntry;
    use anyhow::{bail, Result};
    use std::path::Path;

    pub fn register(_entries: &[MenuEntry]) -> Result<()> {
        bail!("The right-click menu is only available on Windows")
    }

    pub fn unregister() -> Result<()> {
        Ok(())
    }

    pub fn reveal(path: &Path) {
        let folder = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(opener).arg(folder).spawn();
    }

    pub fn open(path: &Path) {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let _ = std::process::Command::new(opener).arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_licence_notices_are_built_in() {
        // Spot checks that the generated file is whole: a permissive licence, the copyleft
        // one, the fonts, and the C library that cargo's metadata doesn't cover.
        for expected in ["MIT License", "GNU AFFERO GENERAL PUBLIC LICENSE", "SIL Open Font License", "libwebp", "Copyright (c) 2010, Google Inc."] {
            assert!(NOTICES.contains(expected), "notices are missing {expected:?}");
        }
        assert!(NOTICES.len() > 100_000);
    }

    #[test]
    fn menu_lists_resize_crop_and_pinned_presets() {
        let cfg = Config::default();
        let entries = menu_entries(&cfg);
        assert_eq!(entries[0].title, "Resize…");
        assert_eq!(entries[1].args, "--crop");
        assert!(entries[1].single && !entries[1].folders);
        let presets = &entries[2..];
        assert_eq!(presets.len(), 4);
        assert!(presets[0].separator_before && !presets[1].separator_before);
        assert_eq!(presets[0].args, "--preset \"large\"");
        assert!(presets[0].title.starts_with("Large"));
        // Keys sort in display order.
        let mut keys: Vec<_> = entries.iter().map(|e| e.key.clone()).collect();
        let ordered = keys.clone();
        keys.sort();
        assert_eq!(keys, ordered);
    }

    #[test]
    fn preset_ids_cannot_break_out_of_the_command_line() {
        let mut cfg = Config::default();
        cfg.presets[0].id = "a\" --evil %1".into();
        let entries = menu_entries(&cfg);
        assert_eq!(entries[2].args, "--preset \"a --evil 1\"");
    }
}
