# Harness Session Viewer

A minimal GTK4/libadwaita desktop app to search your Pi Coding Agent sessions
and read only what the model answered. Replies from one session are shown
stacked, in order, rendered as native GTK markdown (headings, code blocks,
lists, tables, links). Follows the system light/dark style.

Structure and conventions follow [morlaco](https://github.com/jeronimoalbi/morlaco):
`shell.rs` owns the single window, `window.rs` builds the sidebar + reader,
the library crate holds the non-UI logic.

## Run (macOS)

```sh
brew install gtk4 libadwaita pkgconf
cargo run --release
```

Sessions are read from `~/.pi/agent/sessions` (or `$PI_CODING_AGENT_DIR/sessions`).
Search matches your prompts and the model's replies; thinking, tool calls and
tool results are never shown. Use the dropdown to filter by project.