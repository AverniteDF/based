mod core;
mod ui;

use std::path::PathBuf;

use adw::prelude::*;
use gtk::glib;

const APP_ID: &str = "io.github.AverniteDF.Based";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk::gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_startup(ui::initialize);

    app.connect_activate(|app| {
        ui::window::activate_window(app);
    });

    app.connect_open(|app, files, _hint| {
        let paths: Vec<PathBuf> = files.iter().filter_map(|file| file.path()).collect();
        if paths.is_empty() {
            ui::window::activate_window(app);
            return;
        }
        ui::window::open_paths(app, &paths);
    });

    // Pass argv through so GTK can parse its own options.
    let Ok(args): Result<Vec<_>, _> = std::env::args_os().map(|arg| arg.into_string()).collect()
    else {
        eprintln!("based: command-line arguments must be valid UTF-8");
        return glib::ExitCode::FAILURE;
    };
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    app.run_with_args(&refs)
}
