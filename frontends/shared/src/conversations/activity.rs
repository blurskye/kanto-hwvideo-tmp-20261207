//! A turn's thinking and tools, independent of the transcript renderer.

use super::run_projection::ToolCall;
use crate::presentation::{tool_summary::tool_summary, tool_views};
use kanto_contracts::tools::ToolPresentationKind;
use std::{collections::HashSet, ops::Range};

#[derive(Clone, Copy)]
pub enum Row<'a> {
    User,
    Notice,
    Answer,
    Thinking {
        has_text: bool,
    },
    Tool {
        call: &'a ToolCall,
        children: &'a [ToolCall],
    },
}

impl<'a> Row<'a> {
    fn calls(self) -> &'a [ToolCall] {
        match self {
            Self::Tool { call, children: [] } => std::slice::from_ref(call),
            Self::Tool { children, .. } => children,
            _ => &[],
        }
    }

    /// Keep active work, evidence of a problem and cards with their own actions.
    pub fn pinned(self) -> bool {
        match self {
            Self::Tool { call, children } => std::iter::once(call).chain(children).any(|tool| {
                tool.status.is_running()
                    || tool_views::failed(tool.status)
                    || matches!(
                        tool.name.as_str(),
                        "subagent_start" | "ask_user" | "show" | "propose_plan"
                    )
                    || tool_views::presentation(tool)
                        .as_ref()
                        .is_some_and(crate::tool_fold::visible)
            }),
            Self::Thinking { .. } => false,
            _ => true,
        }
    }
}

pub struct Fold {
    /// Everything from the first step to the last, in order.
    pub members: Range<usize>,
    pub steps: usize,
    /// Tool calls, subagents included; thinking is not counted.
    pub tools: usize,
    pub live: bool,
    pub tool_ms: Option<u64>,
}

/// A user message or a stopped-run notice starts a new stretch of work.
pub fn activity_folds(rows: &[Row<'_>], running: bool) -> Vec<Fold> {
    let mut folds = Vec::new();
    let mut start = 0;
    for end in 0..=rows.len() {
        let next = match rows.get(end) {
            Some(Row::User | Row::Notice) => end + 1,
            Some(_) => continue,
            None => end,
        };
        let live = running && end == rows.len();
        if let Some(mut fold) = turn_fold(rows[start..end].iter().copied().map(step), live) {
            fold.members = start + fold.members.start..start + fold.members.end;
            folds.push(fold);
        }
        start = next;
    }
    folds
}

#[derive(Clone, Copy)]
pub enum Step<'a> {
    Other,
    Thinking(bool),
    Tool {
        id: &'a str,
        script: bool,
        calls: usize,
        tool_ms: Option<u64>,
    },
}

fn step(row: Row<'_>) -> Step<'_> {
    fn recorded(tool: &ToolCall) -> Option<u64> {
        tool_views::duration_ms(tool, tool_views::presentation(tool).as_ref())
    }
    match row {
        Row::Thinking { has_text } => Step::Thinking(has_text),
        Row::Tool { call, children } => Step::Tool {
            id: &call.id,
            script: children.is_empty() && tool_views::is_exec(call),
            calls: row.calls().len(),
            tool_ms: recorded(call).or_else(|| {
                children
                    .iter()
                    .filter_map(recorded)
                    .reduce(u64::saturating_add)
            }),
        },
        _ => Step::Other,
    }
}

/// Fold the activity within one turn. Surfaces supply their own turn boundaries.
pub fn turn_fold<'a>(rows: impl Iterator<Item = Step<'a>>, live: bool) -> Option<Fold> {
    let mut parents = HashSet::new();
    let mut scripts = Vec::new();
    let mut members = None::<Range<usize>>;
    let mut tools = 0;
    let mut thoughts = 0;
    let mut tool_ms = 0u64;
    let mut end = 0;
    for (index, row) in rows.enumerate() {
        end = index + 1;
        match row {
            Step::Other => continue,
            Step::Thinking(has_text) => thoughts += has_text as usize,
            Step::Tool {
                id,
                script,
                calls,
                tool_ms: recorded,
            } => {
                if let Some((parent, _)) = id.rsplit_once(":js:") {
                    parents.insert(parent);
                }
                let recorded = recorded.unwrap_or(0);
                if script {
                    scripts.push((id, calls, recorded));
                } else {
                    tools += calls;
                    tool_ms = tool_ms.saturating_add(recorded);
                }
            }
        }
        members.get_or_insert(index..end).end = end;
    }
    for (id, calls, recorded) in scripts {
        if !parents.contains(id) {
            tools += calls;
            tool_ms = tool_ms.saturating_add(recorded);
        }
    }
    (live || tools > 0).then(|| Fold {
        members: members.unwrap_or(end..end),
        steps: tools + thoughts,
        tools,
        live,
        tool_ms: (tool_ms > 0).then_some(tool_ms),
    })
}

pub fn duration(milliseconds: u64) -> String {
    let whole = (milliseconds.saturating_add(500) / 1000).max(1);
    let (minutes, seconds) = (whole / 60, whole % 60);
    match (minutes, seconds) {
        (0, _) => format!("{seconds}s"),
        (1..=59, 0) => format!("{minutes}m"),
        (1..=59, _) => format!("{minutes}m {seconds}s"),
        _ => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

pub fn fold_summary(fold: &Fold) -> String {
    let word = if fold.steps == 1 { "step" } else { "steps" };
    match fold.tool_ms {
        Some(ms) => format!("Worked for {} · {} {word}", duration(ms), fold.steps),
        None => format!("Worked · {} {word}", fold.steps),
    }
}

/// Work this quick (one tool or less, no subagent, under ten seconds) folds
/// away once the reply lands.
const QUICK_MS: u64 = 10_000;

/// A bot chat's one quiet line for what it did on the way to its reply.
#[derive(Debug, PartialEq, Eq)]
pub struct WorkSummary {
    /// "Used 3 tools", "Ran 1 subagent and 2 tools", "Ran 2 subagents".
    pub label: String,
    /// "24s"; only past ten seconds.
    pub time: Option<String>,
    /// Says nothing worth a line once done.
    pub quick: bool,
}

pub fn work_summary(rows: &[Row<'_>], fold: &Fold) -> WorkSummary {
    fn plural(count: usize, word: &str) -> String {
        format!("{count} {word}{}", if count == 1 { "" } else { "s" })
    }
    let agents = rows
        .get(fold.members.clone())
        .unwrap_or_default()
        .iter()
        .flat_map(|row| row.calls())
        .filter(|tool| tool.name == "subagent_start")
        .count();
    let calls = fold.tools.saturating_sub(agents);
    let label = match (agents, calls) {
        (0, 0) => "Thought it over".to_owned(),
        (0, calls) => format!("Used {}", plural(calls, "tool")),
        (agents, 0) => format!("Ran {}", plural(agents, "subagent")),
        (agents, calls) => format!(
            "Ran {} and {}",
            plural(agents, "subagent"),
            plural(calls, "tool")
        ),
    };
    let ms = fold.tool_ms.unwrap_or(0);
    WorkSummary {
        label,
        time: (ms >= QUICK_MS).then(|| duration(ms)),
        quick: agents == 0 && calls <= 1 && ms < QUICK_MS,
    }
}

pub fn current_step(rows: &[Row<'_>], thinking: bool) -> String {
    if thinking {
        return "Thinking".into();
    }
    let Some(tool) = rows
        .iter()
        .rev()
        .flat_map(|row| row.calls().iter().rev())
        .find(|tool| tool.status.is_running())
    else {
        return "Working".into();
    };
    let shown = tool_views::presentation(tool);
    let target = shown
        .as_ref()
        .and_then(|p| p.target.as_deref())
        .or(tool.target.as_deref())
        .filter(|target| !target.trim().is_empty());
    if tool.name == "subagent_start" {
        let agent = tool_views::spawned_agent(tool).agent;
        let name = agent
            .split(" — ")
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or("agent");
        return format!("Waiting for {name}");
    }
    let kind = shown
        .as_ref()
        .map_or(ToolPresentationKind::Other, |p| p.kind);
    if kind == ToolPresentationKind::Search && target.is_none() {
        return "Search".into();
    }
    let heading = tool_summary(tool, shown.as_ref(), kind);
    if kind == ToolPresentationKind::Other {
        if let Some(target) = target.filter(|target| !heading.ends_with(target)) {
            return format!("{heading} {target}");
        }
    }
    heading
}

#[cfg(test)]
mod tests {
    use super::super::run_projection::ToolStatus;
    use super::*;

    #[test]
    fn completed_turns_count_steps_and_use_recorded_time() {
        assert_eq!(
            [42_000, 120_000, 130_000, 3_900_000].map(duration),
            ["42s", "2m", "2m 10s", "1h 5m"]
        );
        let read = tool("file_read", ToolStatus::Succeeded, Some(130_000));
        let rows = [
            Row::User,
            Row::Thinking { has_text: true },
            Row::Answer,
            Row::Tool {
                call: &read,
                children: &[],
            },
            Row::Notice,
            Row::User,
        ];
        let folds = activity_folds(&rows, true);
        assert_eq!(folds[0].members, 1..4);
        assert_eq!(fold_summary(&folds[0]), "Worked for 2m 10s · 2 steps");
        assert_eq!(
            fold_summary(&Fold {
                steps: 1,
                tools: 1,
                tool_ms: None,
                members: 0..1,
                live: false
            }),
            "Worked · 1 step"
        );
        assert!(folds[1].live && folds[1].members.is_empty());
    }

    #[test]
    fn a_bot_work_line_counts_tools_and_subagents_and_folds_quick_work() {
        let read = tool("file_read", ToolStatus::Succeeded, Some(2_000));
        let write = tool("file_write", ToolStatus::Succeeded, Some(12_000));
        let spawn = tool("subagent_start", ToolStatus::Succeeded, None);
        let row = |call| Row::Tool {
            call,
            children: &[],
        };
        let quick = [Row::User, row(&read), Row::Answer];
        let summary = work_summary(&quick, &activity_folds(&quick, false)[0]);
        assert_eq!(
            summary,
            WorkSummary {
                label: "Used 1 tool".into(),
                time: None,
                quick: true
            }
        );
        let long = [Row::User, row(&read), row(&write), Row::Answer];
        let summary = work_summary(&long, &activity_folds(&long, false)[0]);
        assert_eq!(summary.label, "Used 2 tools");
        assert_eq!(summary.time.as_deref(), Some("14s"));
        assert!(!summary.quick);
        let agents = [Row::User, row(&spawn), row(&read), Row::Answer];
        let summary = work_summary(&agents, &activity_folds(&agents, false)[0]);
        assert_eq!(summary.label, "Ran 1 subagent and 1 tool");
        assert!(!summary.quick);
        let only = [Row::User, row(&spawn), row(&spawn), Row::Answer];
        assert_eq!(
            work_summary(&only, &activity_folds(&only, false)[0]).label,
            "Ran 2 subagents"
        );
    }

    #[test]
    fn current_step_and_pins_follow_the_calls() {
        let spawn = tool("subagent_start", ToolStatus::Running, None);
        let writing = ToolCall {
            target: Some("notes.txt".into()),
            presentation_json: Some(
                serde_json::to_string(&kanto_contracts::tools::ToolPresentation {
                    kind: ToolPresentationKind::Write,
                    ..Default::default()
                })
                .unwrap(),
            ),
            ..tool("file_write", ToolStatus::Running, None)
        };
        let writing_row = Row::Tool {
            call: &writing,
            children: &[],
        };
        let read = tool("file_read", ToolStatus::Succeeded, None);
        let failed = tool("file_read", ToolStatus::Failed, None);
        let spawn_row = Row::Tool {
            call: &spawn,
            children: &[],
        };
        let read_row = Row::Tool {
            call: &read,
            children: &[],
        };
        let failed_row = Row::Tool {
            call: &failed,
            children: &[],
        };
        assert_eq!(
            current_step(&[spawn_row, read_row], false),
            "Waiting for Reviewer"
        );
        assert_eq!(current_step(&[read_row], false), "Working");
        assert_eq!(current_step(&[], true), "Thinking");
        assert_eq!(
            current_step(&[spawn_row, writing_row], false),
            "Writing notes.txt"
        );
        assert!(
            spawn_row.pinned() && writing_row.pinned() && failed_row.pinned() && !read_row.pinned()
        );
    }

    fn tool(name: &str, status: ToolStatus, duration_ms: Option<u64>) -> ToolCall {
        ToolCall {
            name: name.into(),
            status,
            duration_ms,
            target: Some("Reviewer — Read the notes".into()),
            id: String::new(),
            title: name.into(),
            presentation_json: None,
            arguments_json: String::new(),
            details: String::new(),
        }
    }
}
