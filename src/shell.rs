//! The one window the app lives in.

use std::rc::Rc;

use gtk4 as gtk;
use libadwaita as adw;

use adw::prelude::*;

/// The window, and what it is showing.
pub struct Shell {
    /// The window. It is created here and never replaced.
    #[allow(dead_code)] // kept so the shell owns the window for its lifetime
    pub window: adw::ApplicationWindow,
}

impl Shell {
    /// Creates the window around `content` and presents it.
    pub fn new(app: &adw::Application, content: &impl IsA<gtk::Widget>) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Session Viewer")
            .default_width(1000)
            .default_height(700)
            .width_request(360)
            .content(content)
            .build();
        window.present();
        Rc::new(Self { window })
    }
}
