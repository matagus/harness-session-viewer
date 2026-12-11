//! Turning a session's events into display items: turns headed by the user
//! prompt, runs of tool calls folded into one summary line, thinking kept
//! aside. The window renders these; the grouping rules live here.
use harness_session_viewer::sessions::{Event, ToolCall};

/// One tool call paired with its result (when the result exists).
#[derive(Debug, Clone)]
pub struct Call {
    pub call: ToolCall,
    pub output: String,
    pub is_error: bool,
    /// Whether a result has arrived (even an empty one).
    pub answered: bool,
    /// Wall time between call and result, when both carry timestamps.
    pub duration_ms: Option<i64>,
}

/// A stretch of consecutive tool activity between prose.
#[derive(Debug, Clone)]
pub struct Run {
    pub calls: Vec<Call>,
}

impl Run {
    /// How many calls ended in an error.
    pub fn failures(&self) -> usize {
        self.calls.iter().filter(|c| c.is_error).count()
    }

    /// Total measured wall time, if any call had a measurable duration.
    pub fn duration_ms(&self) -> Option<i64> {
        let mut total = 0i64;
        let mut any = false;
        for call in &self.calls {
            if let Some(ms) = call.duration_ms {
                total += ms;
                any = true;
            }
        }
        any.then_some(total)
    }

    /// The one-line fold label: "Ran 5 tools · 2 failed · 40s".
    pub fn summary(&self) -> String {
        let n = self.calls.len();
        let mut label = format!("Ran {n} tool{}", if n == 1 { "" } else { "s" });
        let failures = self.failures();
        if failures > 0 {
            label.push_str(&format!(" · {failures} failed"));
        }
        if let Some(ms) = self.duration_ms() {
            label.push_str(&format!(" · {}", human_ms(ms)));
        }
        label
    }
}

/// One renderable piece of the transcript, in order.
#[derive(Debug, Clone)]
pub enum Item {
    Prompt {
        text: String,
        images: usize,
    },
    Thinking {
        text: String,
    },
    /// Assistant prose; `final_answer` texts always show, narration is filterable.
    Text {
        text: String,
        final_answer: bool,
    },
    Run(Run),
}

/// Groups events into display items. Calls collect into a run until prose,
/// thinking or the next prompt breaks the streak; results attach to their
/// call by id, falling back to the oldest unanswered call.
pub fn items(events: &[Event]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for event in events {
        match event {
            Event::Prompt { text, images } => items.push(Item::Prompt {
                text: text.clone(),
                images: *images,
            }),
            Event::Thinking { text } => items.push(Item::Thinking { text: text.clone() }),
            Event::Text { text, final_answer } => items.push(Item::Text {
                text: text.clone(),
                final_answer: *final_answer,
            }),
            Event::Call(call) => {
                let new_call = Call {
                    call: call.clone(),
                    output: String::new(),
                    is_error: false,
                    answered: false,
                    duration_ms: None,
                };
                if let Some(Item::Run(run)) = items.last_mut() {
                    run.calls.push(new_call);
                } else {
                    items.push(Item::Run(Run {
                        calls: vec![new_call],
                    }));
                }
            }
            Event::ToolResult {
                call_id,
                output,
                is_error,
                timestamp,
            } => attach_result(&mut items, call_id, output, *is_error, *timestamp),
        }
    }
    items
}

/// Finds the call this result belongs to and fills in its outcome.
fn attach_result(items: &mut [Item], call_id: &str, output: &str, is_error: bool, timestamp: i64) {
    let mut fallback: Option<&mut Call> = None;
    let mut found: Option<&mut Call> = None;
    for item in items.iter_mut().rev() {
        let Item::Run(run) = item else { continue };
        for call in run.calls.iter_mut().rev() {
            if call.answered {
                continue;
            }
            if call.call.id == call_id && !call_id.is_empty() {
                found = Some(call);
                break;
            }
            // Keep overwriting: the last one seen is the oldest unanswered.
            fallback = Some(call);
        }
        if found.is_some() {
            break;
        }
    }
    if let Some(call) = found.or(fallback) {
        call.output = output.to_string();
        call.is_error = is_error;
        call.answered = true;
        if timestamp > 0 && call.call.timestamp > 0 && timestamp >= call.call.timestamp {
            call.duration_ms = Some(timestamp - call.call.timestamp);
        }
    }
}

/// Distinct tool names used in a session, sorted, for the filter popover.
pub fn tool_names(items: &[Item]) -> Vec<String> {
    let mut names: Vec<String> = items
        .iter()
        .filter_map(|i| match i {
            Item::Run(run) => Some(run),
            _ => None,
        })
        .flat_map(|run| run.calls.iter().map(|c| c.call.name.clone()))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Long tool output shown inline before the reader asks for the rest.
pub const OUTPUT_PREVIEW_LINES: usize = 12;

/// The first lines of a tool's output and how many were held back.
pub fn output_preview(output: &str) -> (String, usize) {
    let lines: Vec<&str> = output.lines().collect();
    if lines.len() <= OUTPUT_PREVIEW_LINES {
        return (output.to_string(), 0);
    }
    let hidden = lines.len() - OUTPUT_PREVIEW_LINES;
    (lines[..OUTPUT_PREVIEW_LINES].join("\n"), hidden)
}

/// Milliseconds as a short human duration: "800ms", "12s", "2m 05s".
pub fn human_ms(ms: i64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let secs = ms / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, name: &str, ts: i64) -> Event {
        Event::Call(ToolCall {
            id: id.into(),
            name: name.into(),
            key_arg: String::new(),
            args_json: String::new(),
            timestamp: ts,
        })
    }

    fn result(id: &str, output: &str, is_error: bool, ts: i64) -> Event {
        Event::ToolResult {
            call_id: id.into(),
            output: output.into(),
            is_error,
            timestamp: ts,
        }
    }

    /// Groups events that form a single run and returns it.
    fn one_run(events: &[Event]) -> Run {
        let grouped = items(events);
        let [Item::Run(run)] = grouped.as_slice() else {
            panic!("expected exactly one run, got {grouped:?}")
        };
        run.clone()
    }

    #[test]
    fn consecutive_calls_fold_into_one_run_until_prose_breaks_it() {
        // Arrange
        let events = [
            call("a", "read", 0),
            result("a", "file", false, 0),
            call("b", "bash", 0),
            result("b", "ok", false, 0),
            Event::Text {
                text: "done".into(),
                final_answer: true,
            },
            call("c", "edit", 0),
        ];

        // Act
        let items = items(&events);

        // Assert
        assert!(matches!(&items[0], Item::Run(r) if r.calls.len() == 2));
        assert!(matches!(&items[1], Item::Text { .. }));
        assert!(matches!(&items[2], Item::Run(r) if r.calls.len() == 1));
    }

    #[test]
    fn results_pair_by_id_and_measure_duration() {
        // Arrange
        let events = [
            call("a", "bash", 100),
            call("b", "read", 200),
            result("b", "text", false, 900),
            result("a", "boom", true, 500),
        ];

        // Act
        let run = one_run(&events);

        // Assert
        assert_eq!(run.calls[0].output, "boom");
        assert!(run.calls[0].is_error);
        assert_eq!(run.calls[0].duration_ms, Some(400));
        assert_eq!(run.calls[1].duration_ms, Some(700));
        assert_eq!(run.summary(), "Ran 2 tools · 1 failed · 1s");
    }

    #[test]
    fn missing_ids_fall_back_to_the_oldest_unanswered_call() {
        // Arrange
        let events = [
            call("", "bash", 0),
            call("", "read", 0),
            result("", "first", false, 0),
        ];

        // Act
        let run = one_run(&events);

        // Assert
        assert_eq!(run.calls[0].output, "first");
        assert!(run.calls[1].output.is_empty());
    }

    #[test]
    fn summaries_count_failures_and_skip_unknown_durations() {
        // Arrange
        let events = [call("a", "bash", 0), result("a", "x", true, 0)];

        // Act
        let summary = one_run(&events).summary();

        // Assert
        assert_eq!(summary, "Ran 1 tool · 1 failed");
    }

    #[test]
    fn tool_names_are_distinct_and_sorted() {
        // Arrange
        let events = [
            call("a", "read", 0),
            call("b", "bash", 0),
            call("c", "read", 0),
            Event::Text {
                text: "prose between runs".into(),
                final_answer: false,
            },
            call("d", "edit", 0),
        ];

        // Act
        let names = tool_names(&items(&events));

        // Assert
        assert_eq!(names, ["bash", "edit", "read"]);
    }

    #[test]
    fn long_output_is_previewed_with_a_hidden_line_count() {
        // Arrange
        let long = (1..=30)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        // Act
        let (preview, hidden) = output_preview(&long);
        let (whole, whole_hidden) = output_preview("short");

        // Assert
        assert_eq!(hidden, 30 - OUTPUT_PREVIEW_LINES);
        assert!(preview.starts_with("line 1\n"));
        assert!(preview.ends_with("line 12"));
        assert_eq!((whole.as_str(), whole_hidden), ("short", 0));
    }

    #[test]
    fn durations_read_like_a_stopwatch() {
        // Arrange: (milliseconds, expected label) pairs.
        let cases = [
            (0, "0ms"),
            (800, "800ms"),
            (999, "999ms"),
            (1_000, "1s"),
            (12_000, "12s"),
            (59_999, "59s"),
            (60_000, "1m 00s"),
            (125_000, "2m 05s"),
            (3_600_000, "60m 00s"),
        ];

        for (ms, expected) in cases {
            // Act
            let label = human_ms(ms);

            // Assert
            assert_eq!(label, expected, "{ms}");
        }
    }

    #[test]
    fn empty_events_and_orphan_results_produce_nothing() {
        // Arrange: a result with no call anywhere is silently dropped.
        let orphan = [result("ghost", "out", false, 5)];

        // Act
        let empty = items(&[]);
        let orphans = items(&orphan);
        let names = tool_names(&[]);

        // Assert
        assert!(empty.is_empty());
        assert!(orphans.is_empty());
        assert!(names.is_empty());
    }

    #[test]
    fn prompts_thinking_and_text_pass_through_unchanged() {
        // Arrange
        let events = [
            Event::Prompt {
                text: "hi".into(),
                images: 2,
            },
            Event::Thinking { text: "hmm".into() },
            Event::Text {
                text: "answer".into(),
                final_answer: true,
            },
        ];

        // Act
        let grouped = items(&events);
        // Thinking breaks a run just like prose does.
        let split = items(&[
            call("a", "bash", 0),
            events[1].clone(),
            call("b", "read", 0),
        ]);

        // Assert
        assert!(matches!(&grouped[0], Item::Prompt { text, images: 2 } if text == "hi"));
        assert!(matches!(&grouped[1], Item::Thinking { text } if text == "hmm"));
        assert!(matches!(
            &grouped[2],
            Item::Text {
                final_answer: true,
                ..
            }
        ));
        assert_eq!(split.len(), 3);
    }

    #[test]
    fn results_attach_across_runs_and_never_reattach() {
        // Arrange
        let events = [
            call("a", "bash", 0),
            Event::Text {
                text: "pause".into(),
                final_answer: false,
            },
            call("b", "read", 0),
            result("a", "late", false, 0), // matches into the earlier run
            result("a", "dup", true, 0),   // already answered: falls to b
        ];

        // Act
        let items = items(&events);

        // Assert
        let Item::Run(first) = &items[0] else {
            panic!()
        };
        let Item::Run(second) = &items[2] else {
            panic!()
        };
        assert_eq!(first.calls[0].output, "late");
        assert!(!first.calls[0].is_error);
        assert_eq!(second.calls[0].output, "dup");
        assert!(second.calls[0].is_error);
    }

    #[test]
    fn durations_need_positive_ordered_timestamps() {
        // Arrange: (call ts, result ts, expected duration) triples.
        let cases = [
            (100, 500, Some(400)),
            (100, 100, Some(0)), // same instant is measurable
            (0, 500, None),      // call has no timestamp
            (100, 0, None),      // result has no timestamp
            (500, 100, None),    // clock went backwards
        ];

        for (call_ts, result_ts, expected) in cases {
            // Act
            let run = one_run(&[
                call("a", "bash", call_ts),
                result("a", "x", false, result_ts),
            ]);

            // Assert
            assert_eq!(run.calls[0].duration_ms, expected, "{call_ts}→{result_ts}");
        }
    }

    #[test]
    fn run_duration_sums_only_measured_calls() {
        // Arrange & Act: one measured, one unmeasured call; the total
        // counts just the measured one.
        let run = one_run(&[
            call("a", "bash", 10),
            call("b", "read", 0),
            result("a", "x", false, 40),
            result("b", "y", false, 90),
        ]);
        // No measurements at all: no duration in the summary.
        let unmeasured = one_run(&[call("c", "bash", 0)]);

        // Assert
        assert_eq!(run.duration_ms(), Some(30));
        assert_eq!(unmeasured.duration_ms(), None);
        assert_eq!(unmeasured.summary(), "Ran 1 tool");
        assert_eq!(unmeasured.failures(), 0);
    }

    #[test]
    fn preview_boundary_is_exactly_the_preview_length() {
        // Arrange
        let exact = (1..=OUTPUT_PREVIEW_LINES)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let over = format!("{exact}\none more");

        // Act
        let at_limit = output_preview(&exact);
        let past_limit = output_preview(&over);
        let empty = output_preview("");

        // Assert
        assert_eq!(at_limit, (exact.clone(), 0));
        assert_eq!(past_limit, (exact, 1));
        assert_eq!(empty, (String::new(), 0));
    }
}
