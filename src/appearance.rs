//! Following the desktop's appearance: light/dark, Reduce motion and
//! Increase contrast. libadwaita tracks the OS colour scheme on its own —
//! on macOS it watches `AppleInterfaceThemeChangedNotification`, so an
//! explicit Light/Dark switch restyles the app live (Auto is not detected;
//! see the README). What needs wiring here is the accessibility side:
//! GTK's macOS settings backend does not read the universal-access
//! preferences, so we query them ourselves and keep watching for changes.

use gtk4::prelude::*;
use libadwaita as adw;

/// The accessibility preferences that change how the UI behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Accessibility {
    /// macOS "Reduce motion": animated transitions must be disabled.
    pub reduce_motion: bool,
    /// macOS "Increase contrast": stronger borders and dimmed text.
    pub increase_contrast: bool,
}

/// Reads the current preferences. Only macOS exposes them today; other
/// platforms keep the defaults and rely on libadwaita's own handling
/// (the settings portal on Linux).
pub fn query() -> Accessibility {
    #[cfg(target_os = "macos")]
    {
        Accessibility {
            reduce_motion: macos::universal_access("reduceMotion"),
            increase_contrast: macos::universal_access("increaseContrast"),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Accessibility::default()
    }
}

/// Applies the preferences to the running app:
/// - Reduce motion flips GtkSettings:gtk-enable-animations, which every
///   GTK/libadwaita animation follows — including the transcript folds.
/// - Increase contrast flips AdwStyleManager's high-contrast state (its
///   stylesheet ships a `.high-contrast` variant) and adds our own class
///   to the window for the custom CSS in `window.rs`.
pub fn apply(window: &impl IsA<gtk4::Widget>, prefs: Accessibility) {
    let settings = gtk4::Settings::for_display(&window.display());
    settings.set_gtk_enable_animations(!prefs.reduce_motion);
    let manager = adw::StyleManager::for_display(&window.display());
    // No C setter exists; high-contrast is a writable GObject property.
    manager.set_property("high-contrast", prefs.increase_contrast);
    if prefs.increase_contrast {
        window.add_css_class("high-contrast");
    } else {
        window.remove_css_class("high-contrast");
    }
}

/// Applies the current preferences and keeps following them while the
/// app runs. On macOS the universal-access defaults are observed through
/// KVO; everywhere the GtkSettings property is watched too, so a settings
/// portal (or a test) flipping gtk-enable-animations reaches the window.
pub fn follow(window: &impl IsA<gtk4::Widget>) {
    apply(window, query());
    #[cfg(target_os = "macos")]
    macos::observe(window);
    let settings = gtk4::Settings::for_display(&window.display());
    let weak = window.as_ref().downgrade();
    settings.connect_gtk_enable_animations_notify(move |settings| {
        let Some(window) = weak.upgrade() else { return };
        let mut prefs = query();
        // Off-OS sources (portal, tests) speak through GtkSettings itself.
        prefs.reduce_motion |= !settings.is_gtk_enable_animations();
        apply(&window, prefs);
    });
}

/// macOS universal-access preferences, read with `defaults` and observed
/// with a tiny KVO helper compiled from `src/macos_accessibility.m`.
#[cfg(target_os = "macos")]
mod macos {
    use gtk4::prelude::*;
    use std::process::Command;

    /// Reads one boolean from the universal-access domain. Missing keys
    /// mean the preference is off; failures stay silent (best-effort).
    pub fn universal_access(key: &str) -> bool {
        Command::new("defaults")
            .args(["read", "com.apple.universalaccess", key])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "1")
    }

    unsafe extern "C" {
        /// Installs KVO observers on the shared NSUserDefaultsController;
        /// `callback` runs on the main thread whenever either value changes.
        fn hsv_observe_accessibility(
            callback: extern "C" fn(*mut std::ffi::c_void),
            data: *mut std::ffi::c_void,
        );
    }

    /// Bridges the KVO callback (main thread = GTK thread) back to the
    /// window. A strong ref is boxed into the callback data; the observer
    /// lives for the process, like the app's single window.
    pub fn observe(window: &impl IsA<gtk4::Widget>) {
        let window: gtk4::Widget = window.clone().upcast();
        let data = Box::into_raw(Box::new(window)).cast::<std::ffi::c_void>();
        // SAFETY: `data` is a leaked Box holding a GObject reference; the
        // callback only ever runs on the main thread, where GTK objects
        // may be touched, and borrows the box without freeing it.
        unsafe { hsv_observe_accessibility(on_change, data) };
    }

    extern "C" fn on_change(data: *mut std::ffi::c_void) {
        // SAFETY: see `observe`; the box is never dropped, just borrowed.
        let window = unsafe { &*data.cast::<gtk4::Widget>() };
        super::apply(window, super::query());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_animations_and_normal_contrast() {
        // Arrange & Act
        let prefs = Accessibility::default();

        // Assert
        assert!(!prefs.reduce_motion);
        assert!(!prefs.increase_contrast);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn other_platforms_leave_the_preferences_to_libadwaita() {
        // Arrange & Act
        let prefs = query();

        // Assert: no OS query happens off macOS.
        assert_eq!(prefs, Accessibility::default());
    }

    /// Widget-level checks run on Linux CI under Xvfb; macOS worker
    /// threads and headless runners skip them (see test_util).
    mod widget_tests {
        use super::*;
        use crate::test_util::with_gtk;
        use gtk4::glib;

        /// A realised window plus its display's settings and style manager.
        struct Scene {
            window: gtk4::Window,
            settings: gtk4::Settings,
            manager: adw::StyleManager,
        }

        fn scene() -> Option<Scene> {
            adw::init().ok()?;
            let display = gtk4::gdk::Display::default()?;
            Some(Scene {
                window: gtk4::Window::new(),
                settings: gtk4::Settings::for_display(&display),
                manager: adw::StyleManager::for_display(&display),
            })
        }

        fn pump() {
            let ctx = glib::MainContext::default();
            for _ in 0..20 {
                while ctx.iteration(false) {}
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        #[test]
        fn apply_maps_preferences_onto_gtk_and_adwaita() {
            with_gtk(|| {
                let Some(s) = scene() else { return };
                // Act: both accessibility preferences on.
                apply(
                    &s.window,
                    Accessibility {
                        reduce_motion: true,
                        increase_contrast: true,
                    },
                );
                // Assert: animations off, high contrast on, class added.
                assert!(!s.settings.is_gtk_enable_animations());
                assert!(s.manager.is_high_contrast());
                assert!(s.window.has_css_class("high-contrast"));
                // Act: back to the defaults.
                apply(&s.window, Accessibility::default());
                // Assert: everything restored.
                assert!(s.settings.is_gtk_enable_animations());
                assert!(!s.manager.is_high_contrast());
                assert!(!s.window.has_css_class("high-contrast"));
                s.window.close();
            });
        }

        #[test]
        fn follow_reacts_to_animation_setting_changes() {
            with_gtk(|| {
                let Some(s) = scene() else { return };
                // Arrange: following starts from the current preferences.
                follow(&s.window);
                let baseline = s.settings.is_gtk_enable_animations();
                // Act: a portal-like source disables animations.
                s.settings.set_gtk_enable_animations(false);
                pump();
                // Assert: the handler kept them disabled…
                assert!(!s.settings.is_gtk_enable_animations());
                // …and re-enabling restores the baseline.
                s.settings.set_gtk_enable_animations(true);
                pump();
                assert_eq!(s.settings.is_gtk_enable_animations(), baseline);
                s.window.close();
            });
        }
    }
}
