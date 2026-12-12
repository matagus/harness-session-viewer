# Harness Session Viewer

[![CI](https://github.com/matagus/harness-session-viewer/actions/workflows/ci.yml/badge.svg)](https://github.com/matagus/harness-session-viewer/actions/workflows/ci.yml)
[![Security audit](https://github.com/matagus/harness-session-viewer/actions/workflows/audit.yml/badge.svg)](https://github.com/matagus/harness-session-viewer/actions/workflows/audit.yml)
[![Release](https://img.shields.io/github/v/release/matagus/harness-session-viewer?sort=semver)](https://github.com/matagus/harness-session-viewer/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](Cargo.toml)
[![Rust 1.92+](https://img.shields.io/badge/rust-1.92%2B-orange.svg)](https://www.rust-lang.org)

A small desktop app ([GTK4](https://gtk.org) +
[libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/)) for browsing the sessions your coding
agent harness leaves on disk. [Pi](https://pi.dev) is supported today; more
harnesses are coming.

## Features

- **Search** across all sessions — matches both your prompts and the model's
  replies.
- **Drill-down navigation**: the sidebar lists your projects (session
  count + last activity, newest first); clicking one opens its sessions in
  the main pane, and clicking a session opens the transcript. A back button
  (or Esc) walks back out. Searching shows an **All results (N)** row that
  opens cross-project matches; the last open project is remembered between
  runs.
- **Transcript view**: the full conversation — prompts, replies, thinking
  and tool runs.
- **Session metadata**: a compact row above the transcript with models,
  duration, prompt/reply/tool counts, and token totals with cost when the
  session logged them.
- **Role filters** in the transcript: toggle Prompts / Narration / Tools /
  Thinking chips. Thinking and tool output start folded.
- **Tool filters**: narrow to a specific tool name, or show only runs with
  errors.
- **Rich rendering**: markdown with framed code blocks and tables; URLs open
  in your browser, file paths reveal the file in your file manager.
- **Delete sessions** from disk via the session menu (with confirmation).
- Follows the system light/dark style (on macOS, set Appearance to Light
  or Dark — [Auto isn't detected](https://gitlab.gnome.org/GNOME/libadwaita/-/blob/main/src/adw-settings-impl-macos.c)).
  Switching Appearance while the app is running restyles it live.
- **Accessibility**: macOS **Reduce motion** disables the transcript's
  expand/collapse animations; **Increase contrast** strengthens borders
  and dimmed text. Both are followed live (`src/appearance.rs`).
- The accent stays Adwaita blue: libadwaita's macOS backend does not read
  the system accent colour (`NSColor.controlAccentColor`), so there is
  nothing to pick up until upstream exposes it.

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
`appearance.rs` follows the OS appearance and accessibility preferences
(with a small Objective-C KVO helper, `src/macos_accessibility.m`, compiled
by `build.rs` on macOS), and the rest (`sessions`, `transcript`,
`markdown_view`, `prefs`, `paths`) holds the non-UI logic.

## Pre-commit hooks

Local gates mirror CI (fmt, clippy, MSRV 1.92 check, `cargo audit`,
`cargo deny`). On **push**, a coverage gate runs the test suite once and
fails if total line coverage drops below the floor pinned in
`scripts/coverage-gate.sh` or any function's CRAP score rises above
`.cargo-crap-baseline.json` (same regression rule as the CRAP workflow).
One-time setup:

```sh
pip install pre-commit          # or: brew install pre-commit
rustup toolchain install 1.92 --profile minimal
rustup component add llvm-tools-preview
cargo install cargo-audit cargo-llvm-cov cargo-crap --locked
pre-commit install --install-hooks --hook-type pre-push
```

Run all hooks manually with `pre-commit run --all-files` (coverage gate:
`pre-commit run coverage-gate --hook-stage pre-push --all-files`); refresh
pinned versions with `pre-commit autoupdate`. After intentionally improving
coverage, regenerate the baseline and bump the floor as described at the
top of `scripts/coverage-gate.sh`.
