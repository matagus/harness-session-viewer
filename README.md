# Harness Session Viewer

A small desktop app (GTK4 + libadwaita) for browsing your Pi Coding Agent
sessions. Search across all sessions, then read a session in one of two views:

- **Answers** — just the model's replies, rendered as markdown.
- **Transcript** — the full conversation: your prompts, replies, thinking and
  tool runs. Thinking and tool output start folded; toggle them with the
  Prompts / Narration / Tools / Thinking chips, filter by tool name, or show
  only runs with errors.

Search matches both your prompts and the model's replies. Use the dropdown to
filter sessions by project. Your filter choices are remembered between runs.
Follows the system light/dark style.

## Run (macOS)

```sh
brew install gtk4 libadwaita pkgconf
cargo run --release
```

Sessions are read from `~/.pi/agent/sessions` (or `$PI_CODING_AGENT_DIR/sessions`).

## Code layout

Structure follows [morlaco](https://github.com/jeronimoalbi/morlaco):
`shell.rs` owns the single window, `window.rs` builds the sidebar and reader,
and the rest (`sessions`, `transcript`, `markdown_view`, `prefs`, `paths`)
holds the non-UI logic.