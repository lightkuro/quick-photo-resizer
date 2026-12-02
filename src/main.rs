// No console window in release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cli;
mod core;
mod instance;
mod shell;
mod ui;
mod update;

use cli::Command;
use ui::app::Launch;

fn main() {
    let code = match cli::parse(std::env::args_os().skip(1).collect()) {
        Command::Open(paths) => match instance::acquire(&paths) {
            instance::Role::Forwarded => 0,
            instance::Role::Primary(incoming) => window(Launch::Open(paths), Some(incoming)),
            instance::Role::Standalone => window(Launch::Open(paths), None),
        },
        Command::Crop(path) if !path.is_file() || !core::pipeline::is_supported(&path) => {
            shell::message(
                "Quick Photo Resizer",
                &format!("“{}” isn't a photo this app can open.", path.display()),
                true,
            );
            1
        }
        Command::Crop(path) => window(Launch::Crop(path), None),
        Command::Preset { id, paths } => cli::run_preset(&id, &paths),
        Command::Register => cli::set_menu(true),
        Command::Unregister => cli::set_menu(false),
        Command::Help => {
            shell::message("Quick Photo Resizer", cli::USAGE, false);
            0
        }
        Command::Invalid(reason) => {
            shell::message("Quick Photo Resizer", &format!("{reason}\n\n{}", cli::USAGE), true);
            2
        }
    };
    std::process::exit(code);
}

fn window(launch: Launch, incoming: Option<std::sync::mpsc::Receiver<Vec<std::path::PathBuf>>>) -> i32 {
    match ui::app::run(launch, incoming) {
        Ok(()) => 0,
        Err(error) => {
            shell::message(
                "Quick Photo Resizer",
                &format!("The window couldn't be opened.\n\n{error}\n\nUpdating your graphics driver usually fixes this."),
                true,
            );
            1
        }
    }
}
