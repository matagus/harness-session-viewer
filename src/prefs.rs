//! Reader preferences that survive restarts: which parts of the transcript
//! are shown. Stored as JSON next to the app's other config, honouring
//! XDG_CONFIG_HOME the way GTK apps do.
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What the transcript shows. Tools and thinking start folded away; prompts
/// and narration are the conversation, so they start visible.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    let Ok(json) = serde_json::to_string_pretty(filters) else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("prefs.json"), json);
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
        assert_eq!(
            (
                back.prompts,
                back.narration,
                back.tools,
                back.thinking,
                back.errors_only,
                back.hidden_tools.clone(),
            ),
            (false, false, true, true, true, f.hidden_tools)
        );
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

        // Assert
        assert_eq!(no_dir, None);
        assert!(!defaults.tools);
    }
}
