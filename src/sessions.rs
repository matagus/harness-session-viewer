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
        q.split_whitespace().all(|word| self.haystack.contains(word))
    }

    /// The model's final answers, one per turn, in order, as raw markdown.
    /// Assistant texts that precede further work in the same turn (progress
    /// narration between tool calls) are superseded by the turn's last text.
    pub fn replies(&self) -> Vec<String> {
        let Ok(file) = fs::File::open(&self.path) else {
            return Vec::new();
        };
        let mut replies = Vec::new();
        let mut pending: Option<String> = None;
        for line in std::io::BufRead::lines(std::io::BufReader::new(file)) {
            let Ok(line) = line else { break };
            let Some(Entry::Message { message }) = parse_line(&line) else {
                continue;
            };
            match message.role.as_str() {
                "assistant" => {
                    let text = message.text();
                    if !text.trim().is_empty() {
                        pending = Some(text);
                    }
                }
                "user" => {
                    if let Some(reply) = pending.take() {
                        replies.push(reply);
                    }
                }
                _ => {}
            }
        }
        if let Some(reply) = pending {
            replies.push(reply);
        }
        replies
    }
}

/// One entry of the full conversation, in file order. This is the raw
/// material for the transcript view; grouping into turns happens later.
#[derive(Debug, Clone)]
pub enum Event {
    /// A user prompt: text plus how many images were attached.
    Prompt { text: String, images: usize },
    /// Assistant reasoning ("thinking" block).
    Thinking { text: String },
    /// Assistant prose. `final_answer` marks the last text before the next
    /// prompt — the same text the Answers view shows.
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
#[derive(Debug, Clone)]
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
            let images = match &message.content {
                Content::Blocks(blocks) => blocks
                    .iter()
                    .filter(|b| matches!(b, Block::Image))
                    .count(),
                _ => 0,
            };
            events.push(Event::Prompt {
                text: message.text(),
                images,
            });
        }
        "assistant" => {
            let Content::Blocks(blocks) = &message.content else {
                let text = message.text();
                if !text.trim().is_empty() {
                    events.push(Event::Text {
                        text,
                        final_answer: false,
                    });
                }
                return;
            };
            for block in blocks {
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
                        args_json: serde_json::to_string_pretty(arguments)
                            .unwrap_or_default(),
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
    let mut pending: Option<usize> = None;
    for i in 0..events.len() {
        match &events[i] {
            Event::Text { .. } => pending = Some(i),
            Event::Prompt { .. } => {
                if let Some(p) = pending.take()
                    && let Event::Text { final_answer, .. } = &mut events[p]
                {
                    *final_answer = true;
                }
            }
            _ => {}
        }
    }
    if let Some(p) = pending
        && let Event::Text { final_answer, .. } = &mut events[p]
    {
        *final_answer = true;
    }
}
/// The argument most worth showing next to a tool name, squeezed to one
/// short line. Falls back to the first string value in the object.
fn key_argument(arguments: &serde_json::Value) -> String {
    const PREFERRED: [&str; 6] = ["command", "path", "file_path", "pattern", "query", "code"];
    let Some(map) = arguments.as_object() else {
        return String::new();
    };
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

/// Message content: a plain string (system) or a list of typed blocks.
#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Blocks(Vec<Block>),
    #[default]
    None,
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
    /// All text blocks joined; thinking and tool calls stay out.
    fn text(&self) -> String {
        match &self.content {
            Content::Text(s) => s.clone(),
            Content::Blocks(blocks) => blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
            Content::None => String::new(),
        }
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
    let mut cwds: Vec<String> = sessions.iter().map(|s| s.cwd.clone()).collect();
    cwds.sort();
    cwds.dedup();
    cwds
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

/// First non-empty line, squeezed to at most 90 characters.
fn first_line(text: &str) -> String {
    let text = strip_leading_paths(text);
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

    fn sample_file() -> PathBuf {
        // A unique file per call: tests run in parallel and must not see
        // each other's half-written samples.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hsv-tests-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.jsonl");
        fs::write(&path, SAMPLE).unwrap();
        path
    }

    #[test]
    fn loads_title_cwd_and_timestamp() {
        let s = load(&sample_file()).unwrap();
        assert_eq!(s.title, "Fix the bug");
        assert_eq!(s.cwd, "/tmp/proj");
        assert_eq!(s.timestamp, "2026-01-01T00:00:00.000Z");
    }

    #[test]
    fn replies_keep_only_the_final_answer_of_each_turn() {
        let s = load(&sample_file()).unwrap();
        // "Let me look at the bug." is narration before a tool call in the
        // first turn; only "Done **fixing**." survives from that turn.
        assert_eq!(s.replies(), ["Done **fixing**.", "Second reply."]);
    }

    #[test]
    fn trailing_turn_without_a_new_prompt_is_kept() {
        let dir = sample_file().parent().unwrap().to_path_buf();
        let path = dir.join("trailing.jsonl");
        fs::write(
            &path,
            concat!(
                "{\"type\":\"session\",\"timestamp\":\"t\",\"cwd\":\"/tmp\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"working\"}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"final\"}]}}\n",
            ),
        )
        .unwrap();
        let s = load(&path).unwrap();
        assert_eq!(s.replies(), ["final"]);
    }

    #[test]
    fn search_covers_both_sides_case_insensitively() {
        let s = load(&sample_file()).unwrap();
        assert!(s.matches("fix BUG"));
        assert!(s.matches("second"));
        assert!(!s.matches("output")); // tool results are not conversation
        assert!(!s.matches("hmm")); // thinking is not shown or searched
        assert!(s.matches(""));
    }

    #[test]
    fn events_cover_prompts_thinking_calls_results_and_texts() {
        let s = load(&sample_file()).unwrap();
        let events = s.events();
        let kinds: Vec<&str> = events
            .iter()
            .map(|e| match e {
                Event::Prompt { .. } => "prompt",
                Event::Thinking { .. } => "thinking",
                Event::Text { .. } => "text",
                Event::Call(_) => "call",
                Event::ToolResult { .. } => "result",
            })
            .collect();
        assert_eq!(
            kinds,
            ["prompt", "thinking", "text", "call", "result", "text", "prompt", "text"]
        );
    }
    #[test]
    fn events_mark_only_the_last_text_of_each_turn_as_final() {
        let s = load(&sample_file()).unwrap();
        let events = s.events();
        let finals: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Text { text, final_answer: true } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(finals, ["Done **fixing**.", "Second reply."]);
    }
    #[test]
    fn tool_calls_carry_a_key_argument_and_results_carry_errors() {
        let dir = sample_file().parent().unwrap().to_path_buf();
        let path = dir.join("tools.jsonl");
        fs::write(
            &path,
            concat!(
                "{\"type\":\"session\",\"timestamp\":\"t\",\"cwd\":\"/tmp\"}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"timestamp\":100,\"content\":[{\"type\":\"toolCall\",\"id\":\"c1\",\"name\":\"bash\",\"arguments\":{\"command\":\"cargo test\"}}]}}\n",
                "{\"type\":\"message\",\"message\":{\"role\":\"toolResult\",\"toolCallId\":\"c1\",\"isError\":true,\"timestamp\":900,\"content\":[{\"type\":\"text\",\"text\":\"boom\"}]}}\n",
            ),
        )
        .unwrap();
        let s = load(&path).unwrap();
        let events = s.events();
        let Some(Event::Call(call)) = events.get(1) else {
            panic!("expected a call, got {:?}", events.get(1));
        };
        assert_eq!((call.id.as_str(), call.name.as_str(), call.key_arg.as_str()), ("c1", "bash", "cargo test"));
        assert_eq!(call.timestamp, 100);
        let Some(Event::ToolResult { call_id, output, is_error, timestamp }) = events.get(2) else {
            panic!("expected a result");
        };
        assert_eq!((call_id.as_str(), output.as_str(), *is_error, *timestamp), ("c1", "boom", true, 900));
    }
    #[test]
    fn title_skips_leading_file_paths() {
        // Unescaped path with spaces: only the leading `/…` token is dropped.
        assert_eq!(
            first_line("/Users/me/Desktop/Screenshot 2026-12-10 at 8.40.29 AM.png take a look at this"),
            "2026-12-10 at 8.40.29 AM.png take a look at this"
        );
        // Shell-escaped path with spaces, then the real prompt.
        assert_eq!(
            first_line(r"/Users/me/Desktop/Screenshot\ 2026-12-10\ at\ 8.40.29\ AM.png why is this broken?"),
            "why is this broken?"
        );
        // Quoted path with spaces.
        assert_eq!(
            first_line("\"/Users/me/Desktop/Screenshot 2026.png\" why is this broken?"),
            "why is this broken?"
        );
        assert_eq!(first_line("~/notes.md ./a.rs summarize these"), "summarize these");
        // Path on its own line: fall through to the next line.
        assert_eq!(first_line("/tmp/data.csv\nwhat does this contain?"), "what does this contain?");
        // Nothing but a path: keep it rather than showing "(empty)".
        assert_eq!(first_line("/tmp/data.csv"), "/tmp/data.csv");
        // Ordinary prompts are untouched, including ones mentioning paths later.
        assert_eq!(first_line("Fix the bug in /tmp/x.rs"), "Fix the bug in /tmp/x.rs");
        assert_eq!(first_line("Fix the bug"), "Fix the bug");
    }

    #[test]
    fn string_content_and_unknown_entries_are_tolerated() {
        let entry = parse_line(
            "{\"type\":\"message\",\"message\":{\"role\":\"system\",\"content\":\"plain\"}}",
        )
        .unwrap();
        assert!(matches!(entry, Entry::Message { .. }));
        assert!(matches!(parse_line("{\"type\":\"custom\"}").unwrap(), Entry::Other));
        assert!(parse_line("not json").is_none());
    }
}