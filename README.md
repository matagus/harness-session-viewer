# Harness Session Viewer

A small desktop app ([GTK4](https://gtk.org) +
[libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/)) for browsing the sessions your coding
agent harness leaves on disk. [Pi](https://pi.dev) is supported today; more
harnesses are coming.

## Features

- **Search** across all sessions — matches both your prompts and the model's
  replies.
- **Filter by project** with a dropdown; filter choices are remembered between
  runs.
- **Two reading views**: *Answers* shows just the model's replies; *Transcript*
  shows the full conversation — prompts, replies, thinking and tool runs.
- **Role filters** in the transcript: toggle Prompts / Narration / Tools /
  Thinking chips. Thinking and tool output start folded.
- **Tool filters**: narrow to a specific tool name, or show only runs with
  errors.
- **Rich rendering**: markdown with framed code blocks and tables; URLs open
  in your browser, file paths reveal the file in your file manager.
- **Delete sessions** from disk via the session menu (with confirmation).
- Follows the system light/dark style (on macOS, set Appearance to Light
  or Dark — [Auto isn't detected](https://gitlab.gnome.org/GNOME/libadwaita/-/blob/main/src/adw-settings-impl-macos.c)).

## Run (macOS)

```sh
brew install gtk4 libadwaita pkgconf
cargo run --release
```

Dependencies: [Homebrew](https://brew.sh), [Rust](https://rustup.rs), and
[pkgconf](https://github.com/pkgconf/pkgconf).

Pi sessions are read from `~/.pi/agent/sessions` (or
`$PI_CODING_AGENT_DIR/sessions`).

## Code layout

Structure follows [morlaco](https://github.com/jeronimoalbi/morlaco):
`shell.rs` owns the single window, `window.rs` builds the sidebar and reader,
and the rest (`sessions`, `transcript`, `markdown_view`, `prefs`, `paths`)
holds the non-UI logic.