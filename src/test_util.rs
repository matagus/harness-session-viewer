//! Shared helpers for unit tests: self-cleaning temp dirs, scoped env-var
//! overrides and JSONL session fixtures. Compiled only under `cfg(test)`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// Serialises tests that mutate the process environment (HOME, XDG_*).
/// Other tests never read those vars concurrently with a holder.
pub static ENV_LOCK: Mutex<()> = Mutex::new(());

/// A unique temporary directory, removed when dropped — even if the test
/// panics mid-assertion. Tests run in parallel, so every dir is distinct.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hsv-tests-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `contents` to `name` under this dir, creating parents.
    pub fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Default for TempDir {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Sets an env var for the guard's lifetime, restoring the old value on
/// drop. Hold [`ENV_LOCK`] for the whole scope so parallel tests can't see
/// each other's overrides.
pub struct EnvVar {
    key: &'static str,
    old: Option<std::ffi::OsString>,
}

impl EnvVar {
    pub fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let old = std::env::var_os(key);
        // SAFETY: callers hold ENV_LOCK; no other test reads env meanwhile.
        unsafe { std::env::set_var(key, value) };
        Self { key, old }
    }

    pub fn unset(key: &'static str) -> Self {
        let old = std::env::var_os(key);
        // SAFETY: callers hold ENV_LOCK; no other test reads env meanwhile.
        unsafe { std::env::remove_var(key) };
        Self { key, old }
    }
}

impl Drop for EnvVar {
    fn drop(&mut self) {
        // SAFETY: callers hold ENV_LOCK; no other test reads env meanwhile.
        match &self.old {
            Some(v) => unsafe { std::env::set_var(self.key, v) },
            None => unsafe { std::env::remove_var(self.key) },
        }
    }
}

/// Locks the env for a test scope; pair with [`EnvVar`].
pub fn env_guard() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when this thread may initialise GTK: anywhere but macOS, which
/// only allows it on the process main thread — and `cargo test` runs
/// every test on a spawned thread. Linux CI exercises these paths under
/// Xvfb; locally on macOS they skip.
pub fn gtk_init_allowed_here() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "System")]
        unsafe extern "C" {
            fn pthread_main_np() -> std::ffi::c_int;
        }
        unsafe { pthread_main_np() == 1 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Initialises GTK for widget tests, or returns false (with a note) when
/// this thread or environment cannot: macOS worker threads, headless
/// runners without a display.
pub fn gtk_ready() -> bool {
    if !gtk_init_allowed_here() {
        eprintln!("skipped: GTK init needs the main thread on macOS");
        return false;
    }
    if gtk4::init().is_err() {
        eprintln!("skipped: no display available (headless runner)");
        return false;
    }
    true
}

/// A minimal valid session header line, with the given timestamp and cwd.
#[allow(dead_code)] // used by the lib tests; the bin shares this module
pub fn header(timestamp: &str, cwd: &str) -> String {
    format!("{{\"type\":\"session\",\"timestamp\":\"{timestamp}\",\"cwd\":\"{cwd}\"}}\n")
}

/// A message entry line whose content is a plain string.
#[allow(dead_code)] // used by the lib tests; the bin shares this module
pub fn msg(role: &str, text: &str) -> String {
    let content = serde_json::to_string(text).unwrap();
    format!("{{\"type\":\"message\",\"message\":{{\"role\":\"{role}\",\"content\":{content}}}}}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_temp_dir_is_created_and_removed_on_drop() {
        // Arrange & Act
        let path = {
            let dir = TempDir::default();
            let path = dir.path().to_path_buf();
            assert!(path.is_dir());
            path
        };

        // Assert: dropping the guard cleaned the directory up.
        assert!(!path.exists());
    }
}
