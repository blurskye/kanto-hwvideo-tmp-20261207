//! Folding a run of tool calls into one summary line, for both clients.
//!
//! The backend's presentation decides everything here: its kind chooses the verb and
//! the count, its question, piece, todo list and document body keep a call on screen,
//! and its title names any call the summary has no verb for. No tool name is read.
//!
//! A run is two or more folding calls in a row. Anything that is not a tool call, and
//! any call that must stay on screen, breaks a run.

use crate::conversations::run_projection::{ToolCall, ToolStatus};
use kanto_contracts::tools::{
    project::ProjectToolDetails, ToolPresentation, ToolPresentationKind as Kind,
};

/// Two or more consecutive tool calls, `start..end` in the sequence given to [`runs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub summary: String,
    pub failed: usize,
}

/// What folding needs to know about one tool call.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    /// The presentation kind: the verb and the count in the summary.
    pub kind: Kind,
    /// The presentation title, used for calls the summary has no verb for.
    pub title: &'a str,
    /// The file or command the call acted on, so repeated reads and edits of one
    /// file count once.
    pub target: Option<&'a str>,
    /// Known edit count when there is no single path to deduplicate.
    pub file_count: Option<usize>,
    pub failed: bool,
    /// Stays on screen instead of folding.
    pub visible: bool,
}

/// Whether a call stays on screen: a question, a UI piece, a todo list or a document
/// body. Each is marked by the backend's presentation.
pub fn visible(presentation: &ToolPresentation) -> bool {
    !presentation.bot_asks.is_empty()
        || presentation.question.is_some()
        || presentation.piece.is_some()
        || presentation.kind == Kind::Todo
        || (presentation.kind == Kind::Other && presentation.after.is_some())
}

pub fn file_count(presentation: &ToolPresentation) -> Option<usize> {
    match &presentation.project_details {
        Some(ProjectToolDetails::FileEdits {
            files,
            omitted_files,
        }) => {
            let count = files.len().saturating_add(*omitted_files);
            (count != 1).then_some(count)
        }
        _ => None,
    }
}

/// The call as the graphical client stores it. A call whose presentation is absent or
/// deferred is unknown: it stays on screen rather than folding into a summary.
pub fn call(tool: &ToolCall) -> Option<Call<'_>> {
    let presentation: Option<ToolPresentation> = tool
        .presentation_json
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok());
    Some(Call {
        kind: presentation.as_ref().map_or(Kind::Other, |p| p.kind),
        title: &tool.title,
        target: tool.target.as_deref(),
        file_count: presentation.as_ref().and_then(file_count),
        failed: matches!(
            tool.status,
            ToolStatus::Failed
                | ToolStatus::Interrupted
                | ToolStatus::Cancelled
                | ToolStatus::Unknown
        ),
        visible: presentation.as_ref().map_or(true, visible),
    })
}

/// Find the runs in a sequence where `None` marks anything that is not a tool call.
pub fn runs<'a>(items: impl IntoIterator<Item = Option<Call<'a>>>) -> Vec<Run> {
    let mut found = Vec::new();
    let mut open: Vec<Call<'a>> = Vec::new();
    let mut start = 0;
    let mut close = |open: &mut Vec<Call<'a>>, start: usize| {
        if open.len() >= 2 {
            found.push(Run {
                start,
                end: start + open.len(),
                summary: summary(open),
                failed: open.iter().filter(|call| call.failed).count(),
            });
        }
        open.clear();
    };
    for (position, item) in items.into_iter().enumerate() {
        match item.filter(|call| !call.visible) {
            Some(entry) => {
                if open.is_empty() {
                    start = position;
                }
                open.push(entry);
            }
            None => close(&mut open, start),
        }
    }
    close(&mut open, start);
    found
}

fn count_files(calls: &[Call], kinds: &[Kind]) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut unnamed = 0usize;
    for call in calls.iter().filter(|call| kinds.contains(&call.kind)) {
        match (call.file_count, call.target) {
            (Some(count), _) => unnamed = unnamed.saturating_add(count),
            (None, Some(path)) => {
                seen.insert(path);
            }
            (None, None) => unnamed = unnamed.saturating_add(1),
        }
    }
    seen.len().saturating_add(unnamed)
}

/// "Read 3 files · edited 2 files · ran 1 command", with "1 failed" last when something failed.
fn summary(calls: &[Call]) -> String {
    let count = |wanted: Kind| calls.iter().filter(|c| c.kind == wanted).count();
    let files = |wanted: &[Kind]| count_files(calls, wanted);
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    let mut add = |n: usize, verb: &str, noun: String| {
        if n > 0 {
            parts.push(format!("{verb} {noun}"));
        }
    };
    let n = files(&[Kind::Read]);
    add(n, "read", plural(n, "file", "files"));
    let n = count(Kind::List);
    add(n, "listed", plural(n, "folder", "folders"));
    let n = count(Kind::Search);
    add(n, "ran", plural(n, "search", "searches"));
    let n = count(Kind::Fetch);
    add(n, "fetched", plural(n, "page", "pages"));
    let n = files(&[Kind::Edit, Kind::Write]);
    add(n, "edited", plural(n, "file", "files"));
    let n = count(Kind::Command);
    add(n, "ran", plural(n, "command", "commands"));
    let n = count(Kind::Delegate);
    add(n, "delegated", plural(n, "task", "tasks"));
    let n = count(Kind::Memory);
    add(n, "used", format!("memory {}", plural(n, "time", "times")));
    // Calls with no verb of their own are named by their title, once per distinct title.
    let mut titles: Vec<(&str, usize)> = Vec::new();
    for call in calls.iter().filter(|c| c.kind == Kind::Other) {
        let title = call.title.trim();
        let title = if title.is_empty() {
            "other tool"
        } else {
            title
        };
        match titles.iter_mut().find(|(known, _)| *known == title) {
            Some((_, n)) => *n += 1,
            None => titles.push((title, 1)),
        }
    }
    if !titles.is_empty() {
        let names: Vec<String> = titles
            .iter()
            .map(|(title, n)| {
                if *n == 1 {
                    (*title).to_owned()
                } else {
                    format!("{title} ×{n}")
                }
            })
            .collect();
        parts.push(format!("used {}", names.join(", ")));
    }
    let mut text = parts.join(" · ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let bad = calls.iter().filter(|call| call.failed).count();
    if bad > 0 {
        text.push_str(&format!(" · {bad} failed"));
    }
    text
}

/// "Read 2 files, edited 1 file, ran 1 shell command" for the wide layout's compressed
/// run. Failures are shown apart from it. Files count once however often they were used.
pub fn listing(calls: &[Call]) -> String {
    let count = |wanted: &[Kind]| calls.iter().filter(|c| wanted.contains(&c.kind)).count();
    let files = |wanted: &[Kind]| count_files(calls, wanted);
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let other = calls.len()
        - count(&[
            Kind::Read,
            Kind::Edit,
            Kind::Write,
            Kind::Command,
            Kind::Search,
            Kind::Delegate,
        ]);
    let parts = [
        ("read", files(&[Kind::Read]), "file"),
        ("edited", files(&[Kind::Edit, Kind::Write]), "file"),
        ("ran", count(&[Kind::Command]), "shell command"),
        ("searched", count(&[Kind::Search]), "time"),
        ("spawned", count(&[Kind::Delegate]), "agent"),
        ("used", other, "tool"),
    ];
    let mut text = parts
        .iter()
        .filter(|(_, n, _)| *n > 0)
        .map(|(verb, n, noun)| format!("{verb} {}", plural(*n, noun)))
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::questions::{
        PendingQuestion, Question, QuestionKind, QuestionStatus,
    };

    /// A call whose presentation is `presentation`, with the given outcome.
    fn presented(presentation: ToolPresentation, status: ToolStatus) -> ToolCall {
        ToolCall {
            id: "call".into(),
            name: "fixture".into(),
            title: presentation.title.clone(),
            target: presentation.target.clone(),
            presentation_json: Some(serde_json::to_string(&presentation).unwrap()),
            arguments_json: "{}".into(),
            details: String::new(),
            status,
            duration_ms: None,
        }
    }

    fn tool(kind: Kind, status: ToolStatus) -> ToolCall {
        presented(
            ToolPresentation {
                kind,
                ..Default::default()
            },
            status,
        )
    }

    fn at(kind: Kind, target: &str) -> Option<ToolCall> {
        let mut call = presented(
            ToolPresentation {
                kind,
                target: Some(target.into()),
                ..Default::default()
            },
            ToolStatus::Succeeded,
        );
        call.target = Some(target.into());
        Some(call)
    }

    fn question() -> PendingQuestion {
        PendingQuestion {
            id: "question".into(),
            chat_id: 7,
            run_id: "run".into(),
            tool_call_id: "ask".into(),
            handoff: None,
            questions: vec![Question {
                question: "What should I use?".into(),
                header: None,
                options: Vec::new(),
                multi_select: false,
                kind: QuestionKind::Text,
                allow_other: false,
            }],
            created_at: 1,
            answers: None,
            answered_at: None,
            status: QuestionStatus::Pending,
        }
    }

    fn fold(calls: &[Option<ToolCall>]) -> Vec<Run> {
        runs(calls.iter().map(|c| c.as_ref().and_then(call)))
    }

    #[test]
    fn a_run_becomes_one_line_with_counts() {
        let found = fold(&[
            at(Kind::Read, "a.rs"),
            at(Kind::Read, &format!("{} files", usize::MAX)),
            at(Kind::Read, "c.rs"),
            at(Kind::Edit, "x.rs"),
            at(Kind::Write, "y.rs"),
            at(Kind::Command, "ls"),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start, found[0].end), (0, 6));
        assert_eq!(
            found[0].summary,
            "Read 3 files · edited 2 files · ran 1 command"
        );
        assert_eq!(found[0].failed, 0);
    }

    #[test]
    fn a_file_read_and_edited_twice_counts_once() {
        let found = fold(&[
            at(Kind::Write, "a.txt"),
            at(Kind::Read, "a.txt"),
            at(Kind::Edit, "a.txt"),
            Some(presented(
                ToolPresentation {
                    kind: Kind::Edit,
                    target: Some("3 files".into()),
                    project_details: Some(ProjectToolDetails::FileEdits {
                        files: Vec::new(),
                        omitted_files: 3,
                    }),
                    ..Default::default()
                },
                ToolStatus::Succeeded,
            )),
            Some(presented(
                ToolPresentation {
                    kind: Kind::Edit,
                    target: Some("0 files".into()),
                    project_details: Some(ProjectToolDetails::FileEdits {
                        files: Vec::new(),
                        omitted_files: 0,
                    }),
                    ..Default::default()
                },
                ToolStatus::Succeeded,
            )),
        ]);
        assert_eq!(found[0].summary, "Read 1 file · edited 4 files");
    }

    #[test]
    fn listings_and_searches_count_by_their_kind() {
        let found = fold(&[
            Some(tool(Kind::List, ToolStatus::Succeeded)),
            Some(tool(Kind::Search, ToolStatus::Succeeded)),
        ]);
        assert_eq!(found[0].summary, "Listed 1 folder · ran 1 search");
    }

    #[test]
    fn failures_are_counted_in_the_line() {
        let found = fold(&[
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            Some(tool(Kind::Command, ToolStatus::Failed)),
            Some(tool(Kind::Command, ToolStatus::Cancelled)),
        ]);
        assert_eq!(found[0].summary, "Read 1 file · ran 2 commands · 2 failed");
        assert_eq!(found[0].failed, 2);
    }

    #[test]
    fn single_calls_and_other_messages_break_runs() {
        let found = fold(&[
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            None,
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            Some(tool(Kind::Search, ToolStatus::Succeeded)),
            None,
            Some(tool(Kind::Search, ToolStatus::Succeeded)),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].start, found[0].end), (2, 4));
        assert_eq!(found[0].summary, "Read 1 file · ran 1 search");
    }

    #[test]
    fn questions_todos_and_documents_stay_visible() {
        let asking = presented(
            ToolPresentation {
                kind: Kind::Other,
                question: Some(question()),
                ..Default::default()
            },
            ToolStatus::Succeeded,
        );
        let plan = presented(
            ToolPresentation {
                kind: Kind::Other,
                title: "Plan".into(),
                after: Some("## Objective".into()),
                ..Default::default()
            },
            ToolStatus::Succeeded,
        );
        let found = fold(&[
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            Some(asking),
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
            Some(tool(Kind::Todo, ToolStatus::Succeeded)),
            Some(tool(Kind::Search, ToolStatus::Succeeded)),
            Some(tool(Kind::Search, ToolStatus::Succeeded)),
            Some(plan),
        ]);
        assert_eq!(
            found.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(),
            [(0, 2), (5, 7)]
        );
    }

    #[test]
    fn other_calls_are_named_by_their_titles() {
        let titled = |title: &str| {
            let mut call = presented(
                ToolPresentation {
                    kind: Kind::Other,
                    title: title.into(),
                    ..Default::default()
                },
                ToolStatus::Succeeded,
            );
            call.title = title.into();
            Some(call)
        };
        let found = fold(&[
            titled("Browser"),
            titled("Language server"),
            titled("Browser"),
        ]);
        assert_eq!(found[0].summary, "Used Browser ×2, Language server");
    }

    #[test]
    fn a_name_never_changes_the_kind_the_presentation_gives() {
        let mut legacy = tool(Kind::Read, ToolStatus::Succeeded);
        legacy.name = "write_file".into();
        let found = fold(&[Some(legacy.clone()), Some(legacy)]);
        assert_eq!(found[0].summary, "Read 2 files");
    }

    #[test]
    fn a_call_whose_presentation_is_not_held_stays_on_screen() {
        let mut deferred = tool(Kind::Other, ToolStatus::Succeeded);
        deferred.presentation_json = None;
        let found = fold(&[
            Some(deferred),
            Some(tool(Kind::Read, ToolStatus::Succeeded)),
        ]);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn visibility_comes_from_the_presentation_alone() {
        assert!(visible(&ToolPresentation {
            question: Some(question()),
            ..Default::default()
        }));
        assert!(visible(&ToolPresentation {
            kind: Kind::Todo,
            ..Default::default()
        }));
        assert!(visible(&ToolPresentation {
            kind: Kind::Other,
            after: Some("plan".into()),
            ..Default::default()
        }));
        assert!(!visible(&ToolPresentation {
            kind: Kind::Command,
            title: "Run code".into(),
            ..Default::default()
        }));
    }

    #[test]
    fn a_listing_names_each_kind_once_in_reading_order() {
        let calls = [
            at(Kind::Read, "a.rs"),
            at(Kind::Read, "a.rs"),
            at(Kind::Edit, "a.rs"),
            at(Kind::Write, "b.rs"),
            at(Kind::Command, "ls"),
            at(Kind::Search, "query"),
            at(Kind::Delegate, "agent"),
            at(Kind::Fetch, "https://example.com"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let found = calls.iter().filter_map(call).collect::<Vec<_>>();
        assert_eq!(
            listing(&found),
            "Read 1 file, edited 2 files, ran 1 shell command, searched 1 time, spawned 1 agent, used 1 tool"
        );
        assert_eq!(listing(&found[4..5]), "Ran 1 shell command");
        assert_eq!(listing(&[]), "");
    }
}
