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

/// Initialises GTK for widget tests, or returns false (with a note) when
/// this thread or environment cannot. GTK must be initialised from one
/// thread per process — and `cargo test` runs every test on its own
/// spawned thread — so the first caller spawns a dedicated GTK thread
/// that lives for the rest of the process, and every widget test runs
/// its body there. macOS additionally requires the process main thread,
/// which `cargo test` never provides; those runs skip.
pub fn gtk_ready() -> bool {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "System")]
        unsafe extern "C" {
            fn pthread_main_np() -> std::ffi::c_int;
        }
        if unsafe { pthread_main_np() } != 1 {
            eprintln!("skipped: GTK init needs the main thread on macOS");
            return false;
        }
    }
    true
}

/// Runs `f` on the process-wide GTK thread, blocking until it finishes.
/// Returns false (after a note) when GTK cannot start: macOS worker
/// threads, headless runners without a display. Panics from `f`
/// propagate to the calling test thread.
pub fn with_gtk(f: impl FnOnce() + Send + 'static) -> bool {
    use std::sync::mpsc::{Sender, channel};
    static GTK_TX: std::sync::OnceLock<Sender<Box<dyn FnOnce() + Send>>> =
        std::sync::OnceLock::new();
    if !gtk_ready() {
        return false;
    }
    let tx = GTK_TX.get_or_init(|| {
        let (tx, rx) = channel::<Box<dyn FnOnce() + Send>>();
        let (init_tx, init_rx) = channel();
        std::thread::Builder::new()
            .name("gtk-tests".into())
            .spawn(move || {
                let ok = gtk4::init().is_ok();
                init_tx.send(ok).unwrap();
                if !ok {
                    return;
                }
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .expect("spawn the GTK thread");
        if !init_rx.recv().unwrap() {
            eprintln!("skipped: no display available (headless runner)");
        }
        tx
    });
    let (done_tx, done_rx) = channel();
    let job = Box::new(move || {
        // Keep panic output on stderr even though the payload is re-thrown
        // on the test thread: CI logs then show which assertion failed.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            eprintln!("GTK test panic: {info}");
            default_hook(info);
        }));
        // Force line-buffered stdout so panic sections interleaved with
        // test progress survive piped CI logs.
        unsafe extern "C" {
            fn setvbuf(
                stream: *mut std::ffi::c_void,
                buf: *mut std::ffi::c_char,
                mode: std::ffi::c_int,
                size: usize,
            ) -> std::ffi::c_int;
        }
        #[cfg(target_os = "macos")]
        unsafe extern "C" {
            fn __stdoutp() -> *mut std::ffi::c_void;
        }
        #[cfg(not(target_os = "macos"))]
        unsafe extern "C" {
            static mut stdout: *mut std::ffi::c_void;
        }
        unsafe {
            #[cfg(target_os = "macos")]
            let out = __stdoutp();
            #[cfg(not(target_os = "macos"))]
            let out = stdout;
            let _ = setvbuf(out, std::ptr::null_mut(), 1, 0);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let _ = std::panic::take_hook();
        // libtest discards the captured output of passing tests and the
        // re-thrown payload's section can go missing; print failures here.
        if let Err(payload) = &result {
            let msg = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("(non-string panic payload)");
            eprintln!("GTK job failed: {msg}");
        }
        let _ = done_tx.send(result);
    });
    if tx.send(job).is_err() {
        eprintln!("skipped: the GTK thread is gone (no display?)");
        return false;
    }
    match done_rx.recv().expect("the GTK job reports back") {
        Ok(()) => true,
        Err(payload) => std::panic::resume_unwind(payload),
    }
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
