//! Scanning, parsing and searching the Pi Coding Agent session store.
//!
//! Sessions are JSONL files under `~/.pi/agent/sessions/<encoded-cwd>/`. Each
//! line is an entry; the ones that matter here are `message` entries whose
//! inner role is `user` or `assistant`. Everything else (tool calls, tool
//! results, thinking blocks) is skipped. Within a turn (the stretch between
//! two user prompts) only the last assistant text is kept: the progress
//! narration between tool calls is dropped, the final answer is shown.
//! Search still covers both sides of the conversation.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// One session on disk, with just enough text to list and search it.
#[derive(Debug, Clone)]
pub struct Session {
    pub path: PathBuf,
    /// Working directory the session ran in.
    pub cwd: String,
    /// ISO timestamp from the session header (sorts chronologically).
    pub timestamp: String,
    /// First user message, trimmed to one line, for the sidebar.
    pub title: String,
    /// Lowercased user + assistant text, for substring search.
    haystack: String,
    /// The parsed conversation, kept so switching views or filters never
    /// re-reads the file.
    events: Vec<Event>,
}

impl Session {
    /// Whether every whitespace-separated needle occurs in the conversation.
    pub fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        q.split_whitespace()
            .all(|word| self.haystack.contains(word))
    }
}

/// One entry of the full conversation, in file order. This is the raw
/// material for the transcript view; grouping into turns happens later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A user prompt: text plus how many images were attached.
    Prompt { text: String, images: usize },
    /// Assistant reasoning ("thinking" block).
    Thinking { text: String },
    /// Assistant prose. `final_answer` marks the last text before the next
    /// prompt; it always shows regardless of the Narration filter.
    Text { text: String, final_answer: bool },
    /// A tool invocation; its result arrives as a later `ToolResult`.
    Call(ToolCall),
    /// The outcome of an earlier call, matched by id when possible.
    ToolResult {
        call_id: String,
        output: String,
        is_error: bool,
        timestamp: i64,
    },
}
/// A tool invocation with the bits worth a one-line preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// First meaningful argument (command, path, pattern…), squeezed.
    pub key_arg: String,
    /// All arguments, pretty-printed, for the expanded view.
    pub args_json: String,
    pub timestamp: i64,
}
impl Session {
    /// Every conversation event in order, with results paired to calls and
    /// each turn's final answer marked. Parsed once at load.
    pub fn events(&self) -> &[Event] {
        &self.events
    }
}
/// Appends the events one message contributes, if any.
fn push_message_events(events: &mut Vec<Event>, message: &Message) {
    match message.role.as_str() {
        "user" => {
            let images = message
                .blocks()
                .iter()
                .filter(|b| matches!(b, Block::Image))
                .count();
            events.push(Event::Prompt {
                text: message.text(),
                images,
            });
        }
        "assistant" => {
            for block in message.blocks() {
                match block {
                    Block::Text { text } if !text.trim().is_empty() => {
                        events.push(Event::Text {
                            text: text.clone(),
                            final_answer: false,
                        });
                    }
                    Block::Thinking { thinking } => events.push(Event::Thinking {
                        text: thinking.clone(),
                    }),
                    Block::ToolCall {
                        id,
                        name,
                        arguments,
                    } => events.push(Event::Call(ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                        key_arg: key_argument(arguments),
                        args_json: serde_json::to_string_pretty(arguments).unwrap_or_default(),
                        timestamp: message.timestamp,
                    })),
                    _ => {}
                }
            }
        }
        "toolResult" => events.push(Event::ToolResult {
            call_id: message.tool_call_id.clone(),
            output: message.text(),
            is_error: message.is_error,
            timestamp: message.timestamp,
        }),
        _ => {}
    }
}
/// Flags the last non-empty assistant text before each prompt (and before
/// the end of the session) as that turn's final answer.
fn mark_final_answers(events: &mut [Event]) {
    let mut pending: Option<&mut bool> = None;
    for event in events {
        match event {
            Event::Text { final_answer, .. } => pending = Some(final_answer),
            Event::Prompt { .. } => {
                if let Some(flag) = pending.take() {
                    *flag = true;
                }
            }
            _ => {}
        }
    }
    if let Some(flag) = pending {
        *flag = true;
    }
}
/// The argument most worth showing next to a tool name, squeezed to one
/// short line. Falls back to the first string value in the object.
fn key_argument(arguments: &serde_json::Value) -> String {
    const PREFERRED: [&str; 6] = ["command", "path", "file_path", "pattern", "query", "code"];
    let Some(map) = arguments.as_object() else {
        return String::new();
    };
    // The fallback walks map.values() in key order: serde_json's default
    // (preserve_order off) is a BTreeMap, so "first string" is deterministic.
    let value = PREFERRED
        .iter()
        .filter_map(|key| map.get(*key))
        .chain(map.values())
        .find_map(|v| v.as_str())
        .unwrap_or("");
    first_line(value)
}
/// The entries we care about; anything else deserializes to `Other`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Entry {
    #[serde(rename = "session")]
    Header {
        #[serde(default)]
        cwd: String,
        #[serde(default)]
        timestamp: String,
    },
    #[serde(rename = "message")]
    Message { message: Message },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct Message {
    role: String,
    #[serde(default)]
    content: Content,
    #[serde(default)]
    timestamp: i64,
    #[serde(default, rename = "toolCallId")]
    tool_call_id: String,
    #[serde(default, rename = "isError")]
    is_error: bool,
}

/// Message content: a list of typed blocks. A plain string (older or
/// system messages) deserializes into a single text block, so downstream
/// code only ever sees blocks.
#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum Content {
    Blocks(Vec<Block>),
    Text(#[serde(deserialize_with = "text_block")] Vec<Block>),
    #[default]
    None,
}

/// Wraps a plain-string content payload into one text block.
fn text_block<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Block>, D::Error> {
    String::deserialize(d).map(|text| vec![Block::Text { text }])
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Block {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "thinking")]
    Thinking { thinking: String },
    #[serde(rename = "toolCall")]
    ToolCall {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        arguments: serde_json::Value,
    },
    #[serde(rename = "image")]
    Image,
    #[serde(other)]
    Other,
}

impl Message {
    /// The content blocks; absent content behaves like an empty list.
    fn blocks(&self) -> &[Block] {
        match &self.content {
            Content::Blocks(blocks) | Content::Text(blocks) => blocks,
            Content::None => &[],
        }
    }

    /// All text blocks joined; thinking and tool calls stay out.
    fn text(&self) -> String {
        self.blocks()
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

fn parse_line(line: &str) -> Option<Entry> {
    serde_json::from_str(line).ok()
}

/// Reads one session file. Returns `None` if it has no header or no user
/// message at all (nothing to show or search).
pub fn load(path: &Path) -> Option<Session> {
    let file = fs::File::open(path).ok()?;
    let mut cwd = String::new();
    let mut timestamp = String::new();
    let mut title = String::new();
    let mut haystack = String::new();
    let mut events = Vec::new();
    for line in std::io::BufRead::lines(std::io::BufReader::new(file)) {
        let Ok(line) = line else { break };
        match parse_line(&line)? {
            Entry::Header {
                cwd: c,
                timestamp: t,
            } => {
                cwd = c;
                timestamp = t;
            }
            Entry::Message { message } => {
                push_message_events(&mut events, &message);
                if message.role != "user" && message.role != "assistant" {
                    continue;
                }
                let text = message.text();
                if message.role == "user" && title.is_empty() {
                    title = first_line(&text);
                }
                haystack.push_str(&text.to_lowercase());
                haystack.push('\n');
            }
            Entry::Other => {}
        }
    }
    mark_final_answers(&mut events);
    if timestamp.is_empty() || title.is_empty() {
        return None;
    }
    Some(Session {
        path: path.to_path_buf(),
        cwd,
        timestamp,
        title,
        haystack,
        events,
    })
}

/// Scans every project folder under `root`, newest sessions first.
pub fn scan(root: &Path) -> Vec<Session> {
    let mut sessions = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return sessions;
    };
    for project in projects.flatten() {
        let Ok(files) = fs::read_dir(project.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "jsonl")
                && let Some(session) = load(&path)
            {
                sessions.push(session);
            }
        }
    }
    sessions.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    sessions
}

/// Deletes a session's file from disk. The in-memory list is the caller's
/// problem; this only touches the store.
pub fn delete(session: &Session) -> std::io::Result<()> {
    fs::remove_file(&session.path)
}

/// Distinct project directories, sorted, for the filter dropdown.
pub fn projects(sessions: &[Session]) -> Vec<String> {
    crate::distinct_sorted(sessions.iter().map(|s| s.cwd.clone()))
}

/// Shortens a project path for display: the home directory becomes `~`,
/// so `/Users/me/code/app` reads as `~/code/app`. Only a whole leading
/// path component counts — `/Users/melody` is not inside `/Users/me`.
pub fn tilde_path(path: &str) -> String {
    let Some(home) = std::env::var_os("HOME") else {
        return path.to_string();
    };
    let home = home.to_string_lossy();
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return path.to_string();
    }
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(home).filter(|rest| rest.starts_with('/')) {
        Some(rest) => format!("~{rest}"),
        None => path.to_string(),
    }
}

/// True if a whitespace-delimited token looks like a pasted file path
/// (`/abs/path`, `~/rel`, `./rel`, `../rel`), possibly shell-escaped.
fn is_path_token(token: &str) -> bool {
    token.starts_with('/')
        || token.starts_with("~/")
        || token.starts_with("./")
        || token.starts_with("../")
}

/// Byte length of the shell-escaped path at the start of `s`, including
/// any closing quote. Handles `\ `-escaped spaces and quoted paths, whose
/// spaces would otherwise split into bogus tokens.
fn escaped_path_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let quote = match bytes.first() {
        Some(b'\'' | b'"') => Some(bytes[0]),
        _ => None,
    };
    let mut i = usize::from(quote.is_some());
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() => i += 2, // escaped char (e.g. `\ `)
            b if Some(b) == quote => return i + 1,
            b' ' | b'\t' | b'\n' | b'\r' if quote.is_none() => return i,
            _ => i += 1,
        }
    }
    i
}

/// Drops leading file-path tokens (a dragged-in screenshot, say) so the
/// title starts at the actual prompt. If nothing but paths remain, the
/// original text is kept — a bare path is still better than "(empty)".
fn strip_leading_paths(text: &str) -> &str {
    let trimmed = text.trim_start();
    let mut rest = trimmed;
    loop {
        let candidate = rest.trim_start_matches(['\'', '"']);
        if !is_path_token(candidate) {
            break;
        }
        let len = escaped_path_len(rest);
        rest = rest[len..].trim_start();
    }
    if rest.is_empty() { trimmed } else { rest }
}

/// First non-empty line, squeezed to at most 90 characters. Leading
/// file-path tokens are dropped so pasted screenshots don't become titles.
pub fn first_line(text: &str) -> String {
    squeeze_line(strip_leading_paths(text))
}

/// First non-empty line, squeezed to at most 90 characters, text as-is.
pub fn squeeze_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(empty)");
    let mut out: String = line.chars().take(90).collect();
    if line.chars().count() > 90 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{EnvVar, TempDir, env_guard, header, msg};

    const SAMPLE: &str = concat!(
        "{\"type\":\"session\",\"version\":3,\"id\":\"x\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\"/tmp/proj\"}\n",
        "{\"type\":\"model_change\",\"modelId\":\"m\"}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Fix the bug\\nplease\"}]}}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"thinking\",\"thinking\":\"hmm\"},{\"type\":\"text\",\"text\":\"Let me look at the bug.\"},{\"type\":\"toolCall\",\"name\":\"bash\"}]}}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"toolResult\",\"content\":[{\"type\":\"text\",\"text\":\"output\"}]}}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Done **fixing**.\"}]}}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"Now add a test\"}]}}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Second reply.\"}]}}\n",
    );

    /// The sample session, loaded from a self-cleaning temp file.
    fn sample() -> Session {
        let dir = TempDir::new();
        load_lines(&dir, "sample.jsonl", SAMPLE)
    }

    /// Writes a session file made of `lines` and loads it. The temp dir
    /// only needs to live until `load` has read the file.
    fn load_lines(dir: &TempDir, name: &str, lines: &str) -> Session {
        let path = dir.write(name, lines);
        load(&path).unwrap()
    }

    /// A one-prompt session body: header plus a "hi" user message.
    fn session(ts: &str, cwd: &str) -> String {
        format!("{}{}", header(ts, cwd), msg("user", "hi"))
    }

    /// Short label per event kind, for order assertions.
    fn kinds(s: &Session) -> Vec<&'static str> {
        s.events()
            .iter()
            .map(|e| match e {
                Event::Prompt { .. } => "prompt",
                Event::Thinking { .. } => "thinking",
                Event::Text { .. } => "text",
                Event::Call(_) => "call",
                Event::ToolResult { .. } => "result",
            })
            .collect()
    }

    /// The texts flagged as final answers, in order.
    fn finals(s: &Session) -> Vec<&str> {
        s.events()
            .iter()
            .filter_map(|e| match e {
                Event::Text {
                    text,
                    final_answer: true,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn loads_title_cwd_and_timestamp() {
        // Arrange & Act
        let s = sample();

        // Assert
        assert_eq!(s.title, "Fix the bug");
        assert_eq!(s.cwd, "/tmp/proj");
        assert_eq!(s.timestamp, "2026-01-01T00:00:00.000Z");
    }

    #[test]
    fn trailing_turn_without_a_new_prompt_is_kept() {
        // Arrange
        let dir = TempDir::new();
        let path = dir.write(
            "trailing.jsonl",
            concat!(
                "{\"type\":\"session\",\"timestamp\":\"t\",\"cwd\":\"/tmp\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"working\"}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"final\"}]}}\n",
            ),
        );

        // Act
        let s = load(&path).unwrap();

        // Assert
        assert_eq!(finals(&s), ["final"]);
    }

    #[test]
    fn search_covers_both_sides_case_insensitively() {
        // Arrange & Act
        let s = sample();

        // Assert
        assert!(s.matches("fix BUG"));
        assert!(s.matches("second"));
        assert!(!s.matches("output")); // tool results are not conversation
        assert!(!s.matches("hmm")); // thinking is not shown or searched
        assert!(s.matches(""));
    }

    #[test]
    fn events_cover_prompts_thinking_calls_results_and_texts() {
        // Arrange & Act
        let s = sample();

        // Assert
        assert_eq!(
            kinds(&s),
            [
                "prompt", "thinking", "text", "call", "result", "text", "prompt", "text"
            ]
        );
    }
    #[test]
    fn events_mark_only_the_last_text_of_each_turn_as_final() {
        // Arrange & Act
        let s = sample();

        // Assert
        assert_eq!(finals(&s), ["Done **fixing**.", "Second reply."]);
    }
    #[test]
    fn tool_calls_carry_a_key_argument_and_results_carry_errors() {
        // Arrange
        let dir = TempDir::new();
        let path = dir.write(
            "tools.jsonl",
            concat!(
                "{\"type\":\"session\",\"timestamp\":\"t\",\"cwd\":\"/tmp\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"timestamp\":100,\"content\":[{\"type\":\"toolCall\",\"id\":\"c1\",\"name\":\"bash\",\"arguments\":{\"command\":\"cargo test\"}}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"c1\",\"isError\":true,\"timestamp\":900,\"content\":[{\"type\":\"text\",\"text\":\"boom\"}]}}\n",
            ),
        );

        // Act
        let s = load(&path).unwrap();
        let events = s.events();

        // Assert
        let Some(Event::Call(call)) = events.get(1) else {
            panic!("expected a call, got {:?}", events.get(1));
        };
        assert_eq!(
            *call,
            ToolCall {
                id: "c1".into(),
                name: "bash".into(),
                key_arg: "cargo test".into(),
                args_json: "{\n  \"command\": \"cargo test\"\n}".into(),
                timestamp: 100,
            }
        );
        assert_eq!(
            events.get(2),
            Some(&Event::ToolResult {
                call_id: "c1".into(),
                output: "boom".into(),
                is_error: true,
                timestamp: 900,
            })
        );
    }
    #[test]
    fn title_skips_leading_file_paths() {
        // Arrange: (input, expected title) pairs.
        let cases = [
            // Unescaped path with spaces: only the leading `/…` token is dropped.
            (
                "/Users/me/Desktop/Screenshot 2026-12-10 at 8.40.29 AM.png take a look at this",
                "2026-12-10 at 8.40.29 AM.png take a look at this",
            ),
            // Shell-escaped path with spaces, then the real prompt.
            (
                r"/Users/me/Desktop/Screenshot\ 2026-12-10\ at\ 8.40.29\ AM.png why is this broken?",
                "why is this broken?",
            ),
            // Quoted path with spaces.
            (
                "\"/Users/me/Desktop/Screenshot 2026.png\" why is this broken?",
                "why is this broken?",
            ),
            ("~/notes.md ./a.rs summarize these", "summarize these"),
            // Path on its own line: fall through to the next line.
            (
                "/tmp/data.csv\nwhat does this contain?",
                "what does this contain?",
            ),
            // Nothing but a path: keep it rather than showing "(empty)".
            ("/tmp/data.csv", "/tmp/data.csv"),
            // Ordinary prompts are untouched, even ones mentioning paths later.
            ("Fix the bug in /tmp/x.rs", "Fix the bug in /tmp/x.rs"),
            ("Fix the bug", "Fix the bug"),
        ];

        for (text, expected) in cases {
            // Act
            let title = first_line(text);

            // Assert
            assert_eq!(title, expected, "{text}");
        }
    }

    #[test]
    fn string_content_and_unknown_entries_are_tolerated() {
        // Arrange
        let system_line =
            "{\"type\":\"message\",\"message\":{\"role\":\"system\",\"content\":\"plain\"}}";

        // Act
        let message = parse_line(system_line).unwrap();
        let custom = parse_line("{\"type\":\"custom\"}").unwrap();
        let garbage = parse_line("not json");

        // Assert
        assert!(matches!(message, Entry::Message { .. }));
        assert!(matches!(custom, Entry::Other));
        assert!(garbage.is_none());
    }

    #[test]
    fn load_rejects_files_without_header_prompt_or_existence() {
        // Arrange
        let dir = TempDir::new();
        // No header (timestamp stays empty).
        let no_header = dir.write("a.jsonl", &msg("user", "hi"));
        // Header but no user message (title stays empty).
        let no_user = dir.write(
            "b.jsonl",
            &format!("{}{}", header("t", "/tmp"), msg("assistant", "hello")),
        );
        // A bad line aborts the whole file.
        let bad_line = dir.write(
            "c.jsonl",
            &format!("{}not json\n{}", header("t", "/tmp"), msg("user", "hi")),
        );
        let paths = [
            no_header,
            no_user,
            bad_line,
            dir.path().join("missing.jsonl"),
        ];

        for path in paths {
            // Act
            let loaded = load(&path);

            // Assert
            assert!(loaded.is_none(), "{}", path.display());
        }
    }

    #[test]
    fn unknown_roles_blocks_and_missing_content_are_skipped() {
        // Arrange
        let dir = TempDir::new();
        let s = load_lines(
            &dir,
            "odd.jsonl",
            &format!(
                "{}{}{}{}",
                session("t", "/tmp"),
                // Unknown block kind inside an assistant message.
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"mystery\"},{\"type\":\"text\",\"text\":\"ok\"}]}}\n",
                // Unknown role contributes nothing.
                msg("system", "ignored"),
                // No content field at all: empty text, no events.
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\"}}\n",
            ),
        );

        // Assert
        assert_eq!(kinds(&s), ["prompt", "text"]);
        assert!(!s.matches("ignored"));
    }

    #[test]
    fn prompts_count_images_and_assistant_string_content_becomes_text() {
        // Arrange
        let dir = TempDir::new();
        let s = load_lines(
            &dir,
            "img.jsonl",
            &format!(
                "{}{}{}{}",
                header("t", "/tmp"),
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"image\"},{\"type\":\"text\",\"text\":\"look\"},{\"type\":\"image\"}]}}\n",
                msg("assistant", "plain reply"),
                msg("assistant", "   "), // whitespace-only text is dropped
            ),
        );

        // Act
        let events = s.events();

        // Assert
        assert!(matches!(&events[0], Event::Prompt { text, images: 2 } if text == "look"));
        assert!(
            matches!(&events[1], Event::Text { text, final_answer: true } if text == "plain reply")
        );
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn key_argument_prefers_known_keys_then_any_string() {
        use serde_json::json;

        // Arrange: (arguments, expected key arg) pairs.
        let cases = [
            (json!({"command": "ls", "path": "p"}), "ls"),
            (json!({"path": "p", "query": "q"}), "p"),
            (json!({"file_path": "f"}), "f"),
            (json!({"pattern": "rx"}), "rx"),
            (json!({"query": "q"}), "q"),
            (json!({"code": "x=1"}), "x=1"),
            (json!({"zebra": "fallback"}), "fallback"),
            (json!({"n": 1, "flag": true}), "(empty)"), // no strings: first_line fallback
            (json!("not an object"), ""),
            (json!({"command": "first\nsecond"}), "first"),
        ];

        for (args, expected) in cases {
            // Act
            let key_arg = key_argument(&args);

            // Assert
            assert_eq!(key_arg, expected, "{args}");
        }
    }

    #[test]
    fn squeeze_line_takes_first_non_empty_line_and_caps_at_90_chars() {
        // Arrange: (input, expected line) pairs.
        let cases = [
            ("", "(empty)"),
            ("\n \n\t\n", "(empty)"),
            ("\n  first real line  \nsecond", "first real line"),
            ("x\ny", "x"),
        ];

        for (text, expected) in cases {
            // Act
            let line = squeeze_line(text);

            // Assert
            assert_eq!(line, expected, "{text:?}");
        }

        // Arrange: multi-byte chars count as chars, not bytes.
        let long = "é".repeat(120);
        let exact = "a".repeat(90);

        // Act
        let squeezed = squeeze_line(&long);
        let untouched = squeeze_line(&exact);

        // Assert
        assert_eq!(squeezed, format!("{}…", "é".repeat(90)));
        assert_eq!(untouched, exact); // no ellipsis at exactly 90
    }

    #[test]
    fn scan_sorts_newest_first_and_skips_junk() {
        // Arrange
        let dir = TempDir::new();
        dir.write("proj-a/old.jsonl", &session("2026-01-01", "/tmp/proj"));
        dir.write("proj-b/new.jsonl", &session("2026-02-01", "/tmp/proj"));
        dir.write("proj-b/notes.txt", &session("2026-03-01", "/tmp/proj")); // wrong extension
        dir.write("proj-b/broken.jsonl", "not json\n");
        dir.write("loose-file", "ignored"); // not a directory

        // Act
        let found = scan(dir.path());
        let missing_root = scan(Path::new("/nonexistent-hsv-root"));

        // Assert
        let stamps: Vec<&str> = found.iter().map(|s| s.timestamp.as_str()).collect();
        assert_eq!(stamps, ["2026-02-01", "2026-01-01"]);
        assert!(missing_root.is_empty());
    }

    #[test]
    fn projects_are_distinct_and_sorted() {
        // Arrange
        let dir = TempDir::new();
        let mut sessions = Vec::new();
        for (i, cwd) in ["/z", "/a", "/z", "/m"].iter().enumerate() {
            sessions.push(load_lines(&dir, &format!("s{i}.jsonl"), &session("t", cwd)));
        }

        // Act
        let listed = projects(&sessions);
        let none = projects(&[]);

        // Assert
        assert_eq!(listed, ["/a", "/m", "/z"]);
        assert!(none.is_empty());
    }

    #[test]
    fn tilde_path_replaces_the_home_prefix() {
        // Arrange
        let _guard = env_guard();
        let _home = EnvVar::set("HOME", "/Users/me");

        // Act & Assert
        assert_eq!(
            tilde_path("/Users/me/Projects/repos/rust/app"),
            "~/Projects/repos/rust/app"
        );
        assert_eq!(tilde_path("/Users/me"), "~");
        assert_eq!(tilde_path("/tmp/elsewhere"), "/tmp/elsewhere");
    }

    #[test]
    fn tilde_path_only_matches_whole_components() {
        // Arrange
        let _guard = env_guard();
        let _home = EnvVar::set("HOME", "/Users/me/"); // trailing slash tolerated

        // Act & Assert: a sibling user is not inside home.
        assert_eq!(tilde_path("/Users/melody/app"), "/Users/melody/app");
        assert_eq!(tilde_path("/Users/me/app"), "~/app");
    }

    #[test]
    fn tilde_path_without_home_is_a_noop() {
        // Arrange
        let _guard = env_guard();
        let _home = EnvVar::unset("HOME");

        // Act & Assert
        assert_eq!(tilde_path("/Users/me/app"), "/Users/me/app");
    }

    #[test]
    fn tilde_path_with_an_empty_home_is_a_noop() {
        // Arrange: HOME set but empty (or just slashes) is no home at all.
        let _guard = env_guard();
        let _home = EnvVar::set("HOME", "");

        // Act & Assert
        assert_eq!(tilde_path("/Users/me/app"), "/Users/me/app");
    }

    #[test]
    fn delete_removes_the_file_and_reports_missing_ones() {
        // Arrange
        let dir = TempDir::new();
        let s = load_lines(&dir, "s.jsonl", &session("t", "/tmp"));

        // Act
        let first = delete(&s);
        let second = delete(&s); // already gone

        // Assert
        first.unwrap();
        assert!(!s.path.exists());
        assert!(second.is_err());
    }
}
