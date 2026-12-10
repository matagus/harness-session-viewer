//! Detecting local file paths in prose and tool output, resolving them
//! against the session's cwd. Only paths that exist on disk are linkified;
//! `:line[:col]` suffixes are stripped before checking existence.

use std::path::{Path, PathBuf};

/// A path mention found in text: its byte span (suffix included) and the
/// existing file it resolves to, without any `:line[:col]` suffix.
#[derive(Debug, PartialEq, Eq)]
pub struct FileMention {
    pub start: usize,
    pub end: usize,
    pub resolved: PathBuf,
}

/// Scans `text` for absolute (`/…`), home-relative (`~/…`) and cwd-relative
/// (`src/foo.rs:42`) paths that exist on disk. Mentions glued to a word or
/// embedded in a URL stay plain text.
pub fn mentions(text: &str, cwd: &Path) -> Vec<FileMention> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !starts_candidate(bytes, i) {
            i += 1;
            continue;
        }
        // Skip matches glued to a word ("xhttps://", "a/src") or inside a
        // URL ("https://x.y/a"): only whitespace and opening brackets count
        // as boundaries.
        let boundary = text[..i]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '`'));
        let raw_end = token_end(text, i);
        if boundary && raw_end > i {
            let raw = &text[i..raw_end];
            if !raw.contains("://")
                && let Some((path_part, end)) = strip_suffix(raw)
                && let Some(resolved) = resolve(path_part, cwd)
                && resolved.exists()
            {
                out.push(FileMention {
                    start: i,
                    end: i + end,
                    resolved,
                });
                i += end;
                continue;
            }
        }
        i = raw_end.max(i + 1);
    }
    out
}

/// Whether a path-looking token may start at byte `i`.
fn starts_candidate(bytes: &[u8], i: usize) -> bool {
    match bytes[i] {
        b'/' => true,
        b'~' => bytes.get(i + 1) == Some(&b'/'),
        // Relative paths start with a path character and hold a slash
        // within the first component, so bare words never get resolved.
        // Relative paths need a slash within the first 32 bytes; the
        // boundary check below rejects mid-word starts like "xsrc/foo".
        c if c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-') => {
            bytes[i..(i + 32).min(bytes.len())].contains(&b'/')
        }
        _ => false,
    }
}

/// End of the token at `start`: stops at whitespace and opening brackets.
fn token_end(text: &str, start: usize) -> usize {
    let rest = &text[start..];
    rest.find(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'' | '`'))
        .map(|p| start + p)
        .unwrap_or(text.len())
}

/// Trims trailing sentence punctuation and unmatched closing brackets
/// that likely belong to the surrounding prose, not the token itself.
pub fn trim_trailing_punctuation(token: &str) -> &str {
    let mut token = token;
    while let Some(stripped) = token.strip_suffix(['.', ',', ';', ':', '!', '?']) {
        token = stripped;
    }
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        while token.ends_with(close) && token.matches(close).count() > token.matches(open).count() {
            token = &token[..token.len() - 1];
        }
    }
    token
}

/// Trims trailing prose punctuation, then strips a `:line[:col]` suffix.
/// Returns the path part and the byte length of the mention including
/// its suffix.
fn strip_suffix(raw: &str) -> Option<(&str, usize)> {
    let token = trim_trailing_punctuation(raw);
    if token.is_empty() {
        return None;
    }
    let path_part = strip_line_col(token);
    if path_part.is_empty() {
        return None;
    }
    Some((path_part, token.len()))
}

/// `src/foo.rs:42:7` → `src/foo.rs`; only all-digit suffixes are stripped.
fn strip_line_col(token: &str) -> &str {
    let mut path = token;
    for _ in 0..2 {
        match path.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
                path = head;
            }
            _ => break,
        }
    }
    path
}

/// Resolves a mention against the session cwd: absolute stays, `~/` uses
/// `$HOME`, anything else joins the cwd. `..` segments are allowed.
fn resolve(path: &str, cwd: &Path) -> Option<PathBuf> {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(rest))
    } else if path.starts_with('/') {
        Some(PathBuf::from(path))
    } else {
        Some(cwd.join(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A unique tree per call: tests run in parallel.
    fn fixture() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hsv-paths-{}-{n}", std::process::id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/foo.rs"), "fn main() {}").unwrap();
        dir
    }

    #[test]
    fn relative_paths_resolve_against_the_session_cwd() {
        let dir = fixture();
        let found = mentions("see src/foo.rs:42:7 now", &dir);
        assert_eq!(found.len(), 1);
        assert_eq!(
            &"see src/foo.rs:42:7 now"[found[0].start..found[0].end],
            "src/foo.rs:42:7"
        );
        assert_eq!(found[0].resolved, dir.join("src/foo.rs"));
        // The app cwd is irrelevant: another cwd finds nothing.
        assert!(mentions("see src/foo.rs now", Path::new("/nonexistent-hsv")).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn absolute_paths_and_missing_paths() {
        let dir = fixture();
        let abs = format!("edit {}", dir.join("src/foo.rs").display());
        let found = mentions(&abs, Path::new("/nonexistent-hsv"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].resolved, dir.join("src/foo.rs"));
        assert!(mentions("src/missing.rs and /no/such/file", &dir).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn line_and_col_suffixes_are_stripped_only_when_numeric() {
        assert_eq!(strip_line_col("src/foo.rs:42"), "src/foo.rs");
        assert_eq!(strip_line_col("src/foo.rs:42:7"), "src/foo.rs");
        assert_eq!(strip_line_col("src/foo.rs:42:x"), "src/foo.rs:42:x");
        assert_eq!(strip_line_col("src/foo.rs:"), "src/foo.rs:");
        assert_eq!(strip_line_col("src/foo.rs"), "src/foo.rs");
    }

    #[test]
    fn sentence_punctuation_is_trimmed_from_mentions() {
        let dir = fixture();
        for text in ["open src/foo.rs.", "(src/foo.rs)", "open src/foo.rs,"] {
            let found = mentions(text, &dir);
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(found[0].resolved, dir.join("src/foo.rs"));
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn urls_and_glued_words_are_not_paths() {
        let dir = fixture();
        assert!(mentions("https://x.y/src/foo.rs", &dir).is_empty());
        assert!(mentions("xsrc/foo.rs", &dir).is_empty());
        assert!(mentions("no paths here", &dir).is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn home_relative_paths_use_home() {
        let dir = fixture();
        // SAFETY: tests share the process env; scoped set/restore keeps the
        // window small and other tests use absolute or cwd-relative paths.
        let old = std::env::var_os("HOME");
        unsafe { std::env::set_var("HOME", &dir) };
        let found = mentions("config in ~/src/foo.rs now", Path::new("/nonexistent-hsv"));
        match old {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].resolved, dir.join("src/foo.rs"));
        fs::remove_dir_all(&dir).ok();
    }
}
