mod core;
mod ui;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::core::cli::{CliAction, parse_command_line};

const APP_ID: &str = "io.github.AverniteDF.Based";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.set_option_context_parameter_string(Some("[FILE|FOLDER…]"));
    app.set_option_context_summary(Some(
        "Open files or folders, or pass --compare <A> <B> to compare two files or two folders.",
    ));
    app.add_main_option(
        "compare",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Compare two files or two folders",
        None,
    );

    app.connect_startup(ui::initialize);

    app.connect_activate(|app| {
        ui::window::activate_window(app);
    });

    app.connect_command_line(|app, command_line| {
        let args = command_line.arguments();
        let cwd = command_line.cwd();
        let compare = command_line.options_dict().contains("compare");

        match parse_command_line(&args, cwd.as_deref(), compare) {
            Ok(CliAction::Activate) => {
                ui::window::activate_window(app);
                glib::ExitCode::SUCCESS
            }
            Ok(CliAction::OpenPaths(paths)) => {
                ui::window::open_paths(app, &paths);
                glib::ExitCode::SUCCESS
            }
            Ok(CliAction::Compare(pair)) => {
                ui::window::open_compare(app, &pair.left, &pair.right);
                glib::ExitCode::SUCCESS
            }
            Err(err) => {
                command_line.printerr_literal(&format!("based: {err}\n"));
                glib::ExitCode::FAILURE
            }
        }
    });

    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    app.run_with_args_os(&args)
}
