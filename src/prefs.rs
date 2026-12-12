//! Reader preferences that survive restarts: which parts of the transcript
//! are shown. Stored as JSON next to the app's other config, honouring
//! XDG_CONFIG_HOME the way GTK apps do.
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the transcript shows. Tools and thinking start folded away; prompts
/// and narration are the conversation, so they start visible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub prompts: bool,
    pub narration: bool,
    pub tools: bool,
    pub thinking: bool,
    /// Only show runs that contain a failed call.
    pub errors_only: bool,
    /// Tool names to hide entirely (empty = show every tool).
    pub hidden_tools: Vec<String>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            prompts: true,
            narration: true,
            tools: false,
            thinking: false,
            errors_only: false,
            hidden_tools: Vec::new(),
        }
    }
}

/// Where the preferences live: `$XDG_CONFIG_HOME/harness-session-viewer`,
/// falling back to `~/.config/harness-session-viewer`.
fn dir() -> Option<PathBuf> {
    if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(base).join("harness-session-viewer"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/harness-session-viewer"))
}

/// Reads the saved filters, or the defaults when nothing is saved yet.
pub fn load() -> Filters {
    let Some(path) = dir().map(|d| d.join("prefs.json")) else {
        return Filters::default();
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Saves the filters; failures are silent — preferences are best-effort.
pub fn save(filters: &Filters) {
    let Some(dir) = dir() else { return };
    // Serialising plain data cannot fail; the write below is best-effort.
    let json = serde_json::to_string_pretty(filters).expect("filters serialise");
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("prefs.json"), json);
}

/// Where the drill-down navigation left off: the project whose sessions
/// were open last. Kept apart from `Filters` so reader prefs and nav
/// context roundtrip independently.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nav {
    pub last_project: Option<String>,
}

impl Nav {
    /// The project to reopen at startup: the remembered one only when
    /// it still exists among the store's session cwds. `None` means
    /// "fall back to the Projects view". Pure so the decision is
    /// unit-testable without GTK.
    pub fn restore_target(&self, known_cwds: &[String]) -> Option<String> {
        self.last_project
            .clone()
            .filter(|p| known_cwds.iter().any(|cwd| cwd == p))
    }
}

/// Reads the saved navigation context, or the default when nothing is
/// saved yet.
pub fn load_nav() -> Nav {
    let Some(path) = dir().map(|d| d.join("nav.json")) else {
        return Nav::default();
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Saves the navigation context; failures are silent, like `save`.
pub fn save_nav(nav: &Nav) {
    let Some(dir) = dir() else { return };
    let json = serde_json::to_string_pretty(nav).expect("nav serialises");
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("nav.json"), json);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{EnvVar, TempDir, env_guard};

    #[test]
    fn defaults_hide_the_noisy_parts() {
        // Arrange & Act
        let f = Filters::default();

        // Assert
        assert!(f.prompts && f.narration);
        assert!(!f.tools && !f.thinking);
    }

    #[test]
    fn partial_files_fill_in_the_defaults() {
        // Arrange
        let json = "{\"tools\":true}";

        // Act
        let f: Filters = serde_json::from_str(json).unwrap();

        // Assert
        assert!(f.tools);
        assert!(f.prompts); // untouched keys keep their defaults
        assert!(!f.thinking);
    }

    #[test]
    fn save_then_load_roundtrips_every_field() {
        // Arrange
        let dir = TempDir::new();
        let _lock = env_guard();
        let _xdg = EnvVar::set("XDG_CONFIG_HOME", dir.path());
        let f = Filters {
            prompts: false,
            narration: false,
            tools: true,
            thinking: true,
            errors_only: true,
            hidden_tools: vec!["bash".into(), "read".into()],
        };

        // Act
        save(&f);
        let back = load();

        // Assert
        assert!(
            dir.path()
                .join("harness-session-viewer/prefs.json")
                .exists()
        );
        assert_eq!(back, f);
    }

    #[test]
    fn missing_or_corrupt_files_fall_back_to_defaults() {
        // Arrange: nothing saved yet.
        let dir = TempDir::new();
        let _lock = env_guard();
        let _xdg = EnvVar::set("XDG_CONFIG_HOME", dir.path());

        // Act
        let fresh = load();

        // Assert
        assert!(!fresh.tools);

        // Arrange: corrupt JSON on disk.
        dir.write("harness-session-viewer/prefs.json", "{not json");

        // Act
        let corrupt = load();

        // Assert: defaults, not a panic.
        assert!(corrupt.prompts && !corrupt.tools);
    }

    #[test]
    fn restore_target_opens_the_remembered_project_when_it_still_exists() {
        let nav = Nav {
            last_project: Some("/work/api".into()),
        };
        let known = vec!["/work".to_string(), "/work/api".to_string()];
        assert_eq!(nav.restore_target(&known), Some("/work/api".into()));
    }

    #[test]
    fn restore_target_falls_back_when_the_project_is_gone() {
        let nav = Nav {
            last_project: Some("/gone".into()),
        };
        let known = vec!["/work".to_string()];
        assert_eq!(nav.restore_target(&known), None);
    }

    #[test]
    fn restore_target_falls_back_without_a_memory_or_store() {
        assert_eq!(Nav::default().restore_target(&["/work".into()]), None);
        let nav = Nav {
            last_project: Some("/work".into()),
        };
        assert_eq!(nav.restore_target(&[]), None);
    }

    #[test]
    fn restore_target_requires_an_exact_cwd_match() {
        let nav = Nav {
            last_project: Some("/work/api".into()),
        };
        // Prefixes and parents are not the same project.
        let known = vec!["/work".to_string(), "/work/api-v2".to_string()];
        assert_eq!(nav.restore_target(&known), None);
    }

    #[test]
    fn nav_roundtrips_and_defaults_when_missing_or_corrupt() {
        // Arrange: an isolated config dir, nothing saved yet.
        let dir = TempDir::new();
        let _lock = env_guard();
        let _xdg = EnvVar::set("XDG_CONFIG_HOME", dir.path());

        // Act & Assert: missing file means no remembered project.
        assert_eq!(load_nav(), Nav::default());
        assert_eq!(load_nav().last_project, None);

        // Act: save then load roundtrips the project.
        let nav = Nav {
            last_project: Some("/Users/me/code/app".into()),
        };
        save_nav(&nav);

        // Assert
        assert!(dir.path().join("harness-session-viewer/nav.json").exists());
        assert_eq!(load_nav(), nav);

        // Arrange: corrupt JSON on disk.
        dir.write("harness-session-viewer/nav.json", "{not json");

        // Act & Assert: defaults, not a panic.
        assert_eq!(load_nav(), Nav::default());

        // Act & Assert: clearing the project roundtrips too.
        save_nav(&Nav::default());
        assert_eq!(load_nav().last_project, None);
    }

    #[test]
    fn config_dir_honours_xdg_then_home_then_nothing() {
        // Arrange: XDG set wins.
        let _lock = env_guard();
        let _xdg = EnvVar::set("XDG_CONFIG_HOME", "/xdg-base");

        // Act
        let xdg_dir = dir();

        // Assert
        assert_eq!(
            xdg_dir,
            Some(PathBuf::from("/xdg-base/harness-session-viewer"))
        );

        // Arrange: no XDG, HOME fallback.
        let _xdg = EnvVar::unset("XDG_CONFIG_HOME");
        let _home = EnvVar::set("HOME", "/home/me");

        // Act
        let home_dir = dir();

        // Assert
        assert_eq!(
            home_dir,
            Some(PathBuf::from("/home/me/.config/harness-session-viewer"))
        );

        // Arrange: neither variable set.
        let _home = EnvVar::unset("HOME");

        // Act: without a config dir, load defaults and save is a silent no-op.
        let no_dir = dir();
        let defaults = load();
        save(&Filters::default());
        let nav_defaults = load_nav();
        save_nav(&Nav::default());

        // Assert
        assert_eq!(no_dir, None);
        assert!(!defaults.tools);
        assert_eq!(nav_defaults, Nav::default());
    }
}
