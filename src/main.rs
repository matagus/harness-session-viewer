//! Harness Session Viewer: search Pi Coding Agent sessions, read the replies.

mod prefs;
mod shell;
mod transcript;
mod window;

#[cfg(test)]
#[path = "test_util.rs"]
mod test_util;

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;

/// The application ID.
const APP_ID: &str = "io.github.matagus.HarnessSessionViewer";

fn main() -> glib::ExitCode {
    workaround_macos_dialog_flicker();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(window::present);
    app.run()
}

/// GTK's macOS backend reports broken partial-damage regions, so the window
/// flickers (blanking and repainting) while an AdwDialog animates in — e.g.
/// the delete confirmation (GNOME/gtk#8416). Forcing full redraws avoids it.
/// Must run before GTK initialises: GSK_DEBUG is parsed once, lazily.
fn workaround_macos_dialog_flicker() {
    if !cfg!(target_os = "macos") {
        return;
    }
    // Respect an explicit user choice, including an empty GSK_DEBUG.
    if std::env::var_os("GSK_DEBUG").is_some() {
        return;
    }
    // SAFETY: single-threaded here; no other thread reads the environment yet.
    unsafe { std::env::set_var("GSK_DEBUG", "full-redraw") };
}
