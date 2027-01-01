//! UCleaner, a simple one-click cleaner for Ubuntu.

mod app;
mod i18n;
mod icon;
mod page;
mod progress;
mod settings;
mod style;
mod view;
mod work;

use app::App;
use iced::window;

/// Must match the name of the desktop entry.
const APPLICATION_ID: &str = "io.github.cookiepiano.UCleaner";

const HELP: &str = "\
UCleaner, a simple one-click cleaner for Ubuntu

Usage: ucleaner

Options:
  -h, --help     Show this help
  -V, --version  Show the version";

fn main() -> iced::Result {
    let mut arguments = std::env::args_os().skip(1);
    if let Some(argument) = arguments.next() {
        if let Some(extra) = arguments.next() {
            eprintln!("unknown argument: {}\n\n{HELP}", extra.display());
            std::process::exit(2);
        }
        match argument.to_str() {
            Some("-h" | "--help") => println!("{HELP}"),
            Some("-V" | "--version") => println!("ucleaner {}", env!("CARGO_PKG_VERSION")),
            _ => {
                eprintln!("unknown argument: {}\n\n{HELP}", argument.display());
                std::process::exit(2);
            }
        }
        return Ok(());
    }
    let mut application = iced::application(App::start, App::update, App::view)
        .title("UCleaner")
        .theme(App::theme)
        .subscription(App::subscription)
        .settings(iced::Settings {
            default_font: style::REGULAR,
            default_text_size: 15.into(),
            antialiasing: true,
            vsync: false,
            ..iced::Settings::default()
        })
        .window(window::Settings {
            size: view::WINDOW,
            min_size: Some(iced::Size::new(380.0, 380.0)),
            platform_specific: window::settings::PlatformSpecific {
                application_id: APPLICATION_ID.to_owned(),
                ..window::settings::PlatformSpecific::default()
            },
            ..window::Settings::default()
        })
        // The password window has to close together with this one.
        .exit_on_close_request(false)
        .font(icon::FONT);
    for font in style::FONTS {
        application = application.font(font);
    }
    application.run()
}
