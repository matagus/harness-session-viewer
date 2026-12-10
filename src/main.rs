//! Harness Session Viewer: search Pi Coding Agent sessions, read the replies.

mod prefs;
mod shell;
mod transcript;
mod window;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;

/// The application ID.
const APP_ID: &str = "io.github.matagus.HarnessSessionViewer";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(window::present);
    app.run()
}