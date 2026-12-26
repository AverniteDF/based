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
    app.add_main_option(
        "wait",
        glib::Char::try_from('w').expect("ASCII short option"),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "Wait for opened tab(s) to close before exiting",
        None,
    );

    app.connect_startup(ui::initialize);

    app.connect_activate(|app| {
        ui::window::activate_window(app);
    });

    app.connect_command_line(|app, command_line| {
        let args = command_line.arguments();
        let cwd = command_line.cwd();
        let options = command_line.options_dict();
        let compare = options.contains("compare");
        let wait = options.contains("wait");

        match parse_command_line(&args, cwd.as_deref(), compare, wait) {
            Ok(cmd) => {
                let wait_handle = (cmd.wait && command_line.is_remote())
                    .then(|| ui::window::WaitHandle::new(command_line.clone()));
                match cmd.action {
                    CliAction::Activate => {
                        ui::window::activate_window(app);
                        glib::ExitCode::SUCCESS
                    }
                    CliAction::OpenPaths(paths) => {
                        let opened_file = ui::window::open_paths(app, &paths, wait_handle);
                        if cmd.wait && !opened_file {
                            glib::ExitCode::FAILURE
                        } else {
                            glib::ExitCode::SUCCESS
                        }
                    }
                    CliAction::Compare(pair) => {
                        let opened =
                            ui::window::open_compare(app, &pair.left, &pair.right, wait_handle);
                        if opened {
                            glib::ExitCode::SUCCESS
                        } else {
                            glib::ExitCode::FAILURE
                        }
                    }
                }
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
