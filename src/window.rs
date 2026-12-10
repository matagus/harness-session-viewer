//! The main window: session sidebar and a reader for the model's replies.

use gtk4::prelude::*;
use libadwaita as adw;

use crate::shell::Shell;

/// Shows the app window, or brings the existing one forward.
pub fn present(app: &adw::Application) {
    if let Some(window) = app.active_window() {
        window.present();
        return;
    }
    let placeholder = adw::StatusPage::builder()
        .title("Session Viewer")
        .description("Under construction")
        .build();
    let _shell = Shell::new(app, &placeholder);
}