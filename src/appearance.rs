//! Following the desktop's appearance: light/dark, Reduce motion and
//! Increase contrast. libadwaita tracks the OS colour scheme on its own —
//! on macOS it watches `AppleInterfaceThemeChangedNotification`, so an
//! explicit Light/Dark switch restyles the app live (Auto is not detected;
//! see the README). What needs wiring here is the accessibility side:
//! GTK's macOS settings backend does not read the universal-access
//! preferences, so we query them ourselves and keep watching for changes.

use gtk4::prelude::*;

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
    Accessibility {
        reduce_motion: read_bool("reduceMotion"),
        increase_contrast: read_bool("increaseContrast"),
    }
}

/// Reads one universal-access boolean. Only macOS has the domain; other
/// platforms report the preference as off.
fn read_bool(key: &str) -> bool {
    cfg!(target_os = "macos") && macos::universal_access(key)
}

/// Applies the preferences to the running app:
/// - Reduce motion flips GtkSettings:gtk-enable-animations, which every
///   GTK/libadwaita animation follows — including the transcript folds.
/// - Increase contrast adds a `.high-contrast` class to the window, which
///   libadwaita's stylesheet variant and our custom CSS in `window.rs`
///   both key on. (AdwStyleManager:high-contrast itself is read-only — it
///   mirrors the OS setting, which GTK's macOS backend never reports.)
pub fn apply(window: &impl IsA<gtk4::Widget>, prefs: Accessibility) {
    let settings = gtk4::Settings::for_display(&window.display());
    settings.set_gtk_enable_animations(!prefs.reduce_motion);
    apply_contrast(window, prefs.increase_contrast);
}

/// The increase-contrast half of `apply`, usable from the animations
/// notify handler without re-writing GtkSettings.
fn apply_contrast(window: &impl IsA<gtk4::Widget>, increase_contrast: bool) {
    if increase_contrast {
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
        // Only touch GtkSettings when it disagrees: writing the property
        // unconditionally re-emits notify and loops forever.
        if settings.is_gtk_enable_animations() == prefs.reduce_motion {
            settings.set_gtk_enable_animations(!prefs.reduce_motion);
        }
        apply_contrast(&window, prefs.increase_contrast);
    });
}

/// macOS universal-access preferences, read with `defaults` and observed
/// with a tiny KVO helper compiled from `src/macos_accessibility.m`.
mod macos {
    use std::process::Command;

    /// Reads one boolean from the universal-access domain. Missing keys
    /// mean the preference is off; failures stay silent (best-effort).
    pub fn universal_access(key: &str) -> bool {
        parse_bool(defaults_read(key).as_deref())
    }

    /// The raw `defaults` output, or None when the key/domain is missing.
    fn defaults_read(key: &str) -> Option<String> {
        let out = Command::new("defaults")
            .args(["read", "com.apple.universalaccess", key])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// `defaults` prints booleans as 1/0 (or true/false); anything else,
    /// including a missing value, means the preference is off.
    pub(super) fn parse_bool(value: Option<&str>) -> bool {
        matches!(value, Some("1" | "true"))
    }

    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        /// Installs KVO observers on the shared NSUserDefaultsController;
        /// `callback` runs on the main thread whenever either value changes.
        fn rappel_observe_accessibility(
            callback: extern "C" fn(*mut std::ffi::c_void),
            data: *mut std::ffi::c_void,
        );
    }

    /// Bridges the KVO callback (main thread = GTK thread) back to the
    /// window. A strong ref is boxed into the callback data; the observer
    /// lives for the process, like the app's single window.
    #[cfg(target_os = "macos")]
    pub fn observe(window: &impl gtk4::prelude::IsA<gtk4::Widget>) {
        use gtk4::prelude::*;
        let window: gtk4::Widget = window.clone().upcast();
        let data = Box::into_raw(Box::new(window)).cast::<std::ffi::c_void>();
        // SAFETY: `data` is a leaked Box holding a GObject reference; the
        // callback only ever runs on the main thread, where GTK objects
        // may be touched, and borrows the box without freeing it.
        unsafe { rappel_observe_accessibility(on_change, data) };
    }

    #[cfg(target_os = "macos")]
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

    #[test]
    fn defaults_output_parses_as_booleans() {
        // Arrange: what `defaults read` prints for on, off and missing.
        // Act & Assert
        assert!(macos::parse_bool(Some("1")));
        assert!(macos::parse_bool(Some("true")));
        assert!(!macos::parse_bool(Some("0")));
        assert!(!macos::parse_bool(Some("false")));
        assert!(!macos::parse_bool(None));
    }

    #[test]
    fn missing_keys_read_as_off() {
        // Arrange & Act: a key that cannot exist in the domain.
        let value = macos::universal_access("hsvNoSuchPreference");

        // Assert: missing keys (and non-macOS platforms) mean off.
        assert!(!value);
    }

    #[test]
    fn query_matches_the_os_preferences() {
        // Arrange & Act
        let prefs = query();

        // Assert: off macOS nothing is queried; on macOS the query agrees
        // with reading the same keys directly.
        let expected = Accessibility {
            reduce_motion: cfg!(target_os = "macos") && macos::universal_access("reduceMotion"),
            increase_contrast: cfg!(target_os = "macos")
                && macos::universal_access("increaseContrast"),
        };
        assert_eq!(prefs, expected);
    }

    /// Widget-level checks run on Linux CI under Xvfb; macOS worker
    /// threads and headless runners skip them (see test_util).
    mod widget_tests {
        use super::*;
        use crate::test_util::with_gtk;
        use gtk4::glib;

        /// A realised window plus its display's settings.
        struct Scene {
            window: gtk4::Window,
            settings: gtk4::Settings,
        }

        fn scene() -> Option<Scene> {
            libadwaita::init().ok()?;
            let display = gtk4::gdk::Display::default()?;
            Some(Scene {
                window: gtk4::Window::new(),
                settings: gtk4::Settings::for_display(&display),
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
                // Assert: animations off, high-contrast class added.
                assert!(!s.settings.is_gtk_enable_animations());
                assert!(s.window.has_css_class("high-contrast"));
                // Act: back to the defaults.
                apply(&s.window, Accessibility::default());
                // Assert: everything restored.
                assert!(s.settings.is_gtk_enable_animations());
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
