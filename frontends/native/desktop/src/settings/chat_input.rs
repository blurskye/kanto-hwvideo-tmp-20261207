//! Settings › Chat: composer and transcript preferences, with a preview of tool calls
//! drawn by the chat's own row code.

use super::{
    layout::{card, group, page, row, row_text, segment, segments, switch},
    prefs, Settings,
};
use crate::chat::transcript::tool_preview;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Div};
use kanto_contracts::device_preferences::{
    CodemodeCallView, SendShortcut, ThinkingView, ToolCallView,
};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};
use kanto_frontend_shared::conversations::run_projection::{ToolCall, ToolStatus};

pub(super) const PASTE_FILES: &str = "Paste files as attachments";
pub(super) const THINKING: &str = "Show thinking";

const SAVE_ERROR: &str = "Couldn't save the chat settings.";

pub fn render(theme: Theme, cx: &mut Context<Settings>) -> impl IntoElement {
    let current = prefs::current();
    let send = choices(
        "send-with",
        &[
            (SendShortcut::Enter, "Enter"),
            (SendShortcut::ControlEnter, "Ctrl+Enter"),
        ],
        current.send_shortcut,
        |prefs, value| prefs.send_shortcut = value,
        theme,
        cx,
    );
    let paste = crate::composer::clipboard_files::available();
    let composer = card(theme)
        .child(
            row(theme, !paste)
                .child(row_text("Send with", "", theme))
                .child(send),
        )
        .when(paste, |card| {
            card.child(
                row(theme, true)
                    .child(row_text(PASTE_FILES, "", theme))
                    .child(switch("paste-files", current.paste_files, theme).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.save_preference(
                                SAVE_ERROR,
                                move |prefs| prefs.paste_files = !current.paste_files,
                                cx,
                            );
                        }),
                    )),
            )
        });
    let tools = choices(
        "tool-calls",
        &[
            (ToolCallView::Compressed, "Compact"),
            (ToolCallView::Minimal, "Minimal"),
            (ToolCallView::Full, "Full"),
        ],
        current.tool_calls,
        |prefs, value| prefs.tool_calls = value,
        theme,
        cx,
    );
    let thinking = choices(
        "thinking",
        // A marker, the thought while it streams, or always shown.
        &[
            (ThinkingView::Compressed, "Compact"),
            (ThinkingView::Compact, "Minimal"),
            (ThinkingView::Full, "Full"),
        ],
        current.thinking,
        |prefs, value| prefs.thinking = value,
        theme,
        cx,
    );
    let codemode = choices(
        "codemode-calls",
        &[
            (CodemodeCallView::Script, "Script"),
            (CodemodeCallView::Tools, "Tools"),
        ],
        current.codemode_calls,
        |prefs, value| prefs.codemode_calls = value,
        theme,
        cx,
    );
    let transcript = card(theme)
        .child(
            row(theme, false)
                .child(row_text("Show tool calls", "", theme))
                .child(tools),
        )
        .child(
            row(theme, false)
                .child(row_text(THINKING, "", theme))
                .child(thinking),
        )
        .child(
            row(theme, true)
                .child(row_text("Show scripts as", "", theme))
                .child(codemode),
        )
        // Like the mock: the calls as tools, then the same work as its script, whatever is picked.
        .child(preview_box(
            tool_preview(
                theme,
                current.tool_calls,
                CodemodeCallView::Tools,
                preview_calls(),
            ),
            theme,
        ))
        .child(preview_box(
            tool_preview(
                theme,
                current.tool_calls,
                CodemodeCallView::Script,
                preview_calls(),
            ),
            theme,
        ));
    page()
        .child(group("Composer", composer))
        .child(group("Tool calls", transcript))
}

/// One preview under the rows, split from what is above by a hairline.
fn preview_box(preview: gpui::AnyElement, theme: Theme) -> Div {
    div()
        .px(px(14.))
        .pt(px(8.))
        .pb(px(12.))
        .border_t_1()
        .border_color(theme.line)
        .child(preview)
}

/// A segmented choice that saves the picked value.
fn choices<V: Copy + PartialEq + Send + 'static>(
    id: &'static str,
    options: &[(V, &'static str)],
    selected: V,
    set: fn(&mut prefs::Prefs, V),
    theme: Theme,
    cx: &mut Context<Settings>,
) -> Div {
    let mut group = segments(theme);
    for (index, (value, label)) in options.iter().copied().enumerate() {
        group = group.child(
            segment((id, index), label, value == selected, theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.save_preference(SAVE_ERROR, move |prefs| set(prefs, value), cx);
                },
            )),
        );
    }
    group
}

// Preview samples for Settings only: a read, a patch and a test run, and the script that
// made them. They are the only sample rows in the app.
const PREVIEW_PATH: &str = "research/pipeline.py";
const PREVIEW_BEFORE: &str = "def window(rows):\n    return rows[-7:]\n";
const PREVIEW_AFTER: &str = "def window(rows):\n    if len(rows) < 7:\n        raise ValueError(\"incomplete window\")\n    return rows[-7:]\n";
const PREVIEW_TEST: &str = "bun test v1.3.4\n\ntests/pipeline.test.ts:\n✓ keeps the last seven rows\n✓ rejects an incomplete window\n✓ keeps citations with each claim\n✓ lists both sources when they disagree\n\n 4 pass\n 0 fail\nRan 4 tests across 1 file. [182ms]";
const PREVIEW_SCRIPT: &str = "const source = await file.read(\"research/pipeline.py\");\nawait file.patch(\"research/pipeline.py\", { find: \"return rows[-7:]\", replace: guard });\nconst run = await shell.execute(\"bun test\");\nreturn { passed: run.exit === 0 };\n";
const PREVIEW_RESULT: &str = "{ passed: true }";
const PREVIEW_EXEC: &str = "preview";

fn preview_call(
    id: &str,
    name: &str,
    presentation: ToolPresentation,
    details: String,
    duration_ms: u64,
) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        title: presentation.title.clone(),
        target: presentation.target.clone(),
        presentation_json: serde_json::to_string(&ToolPresentation {
            duration_ms: Some(duration_ms),
            ..presentation
        })
        .ok(),
        arguments_json: "{}".into(),
        details,
        status: ToolStatus::Succeeded,
        duration_ms: Some(duration_ms),
    }
}

/// The script, then the three calls it made. The codemode view shows one or the other.
pub(super) fn preview_calls() -> Vec<ToolCall> {
    let made = |kind, title: &str, target: &str, method: &str| ToolPresentation {
        kind,
        title: title.into(),
        target: Some(target.into()),
        parent_call_id: Some(PREVIEW_EXEC.into()),
        script_method: Some(method.into()),
        ..Default::default()
    };
    // The read is recorded as file_read records it, so Full shows the file panel.
    let read = format!(
        "Read file, lines 1-{}. EOF.\n{}",
        PREVIEW_BEFORE.lines().count(),
        PREVIEW_BEFORE
            .lines()
            .enumerate()
            .map(|(index, line)| format!("{}: {line}\n", index + 1))
            .collect::<String>()
    );
    let audit = serde_json::json!({
        "version": 1,
        "code": PREVIEW_SCRIPT,
        "model": { "text": PREVIEW_RESULT },
        "calls": [],
    });
    vec![
        preview_call(
            PREVIEW_EXEC,
            "exec",
            ToolPresentation {
                kind: ToolPresentationKind::Command,
                title: "Run code".into(),
                target: PREVIEW_SCRIPT.lines().next().map(str::to_owned),
                ..Default::default()
            },
            audit.to_string(),
            1800,
        ),
        preview_call(
            "preview:js:1",
            "file_read",
            ToolPresentation {
                script_result: Some("2 lines".into()),
                ..made(
                    ToolPresentationKind::Read,
                    "Read",
                    PREVIEW_PATH,
                    "file.read",
                )
            },
            read,
            100,
        ),
        preview_call(
            "preview:js:2",
            "file_patch",
            ToolPresentation {
                before: Some(PREVIEW_BEFORE.into()),
                after: Some(PREVIEW_AFTER.into()),
                ..made(
                    ToolPresentationKind::Edit,
                    "Edit",
                    PREVIEW_PATH,
                    "file.patch",
                )
            },
            String::new(),
            200,
        ),
        preview_call(
            "preview:js:3",
            "command_run",
            ToolPresentation {
                script_result: Some("4 passed".into()),
                ..made(
                    ToolPresentationKind::Command,
                    "Run",
                    "bun test",
                    "shell.execute",
                )
            },
            PREVIEW_TEST.into(),
            1400,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_frontend_shared::presentation::{tool_output, tool_views};

    #[test]
    fn the_preview_read_is_recorded_as_a_real_read_page() {
        let calls = preview_calls();
        let page = tool_output::read_page(&calls[1].details).expect("a file_read page");
        assert_eq!(page.first_line, 1);
        assert_eq!(page.source, PREVIEW_BEFORE);
        assert!(!page.more);
    }

    #[test]
    fn the_preview_script_lists_the_methods_its_calls_used() {
        let calls = preview_calls();
        let script = tool_views::script(&calls[0], &calls[1..]);
        assert_eq!(script.code.as_deref(), Some(PREVIEW_SCRIPT));
        assert_eq!(script.output, PREVIEW_RESULT);
        let names: Vec<_> = script.calls.iter().map(|call| call.name.as_str()).collect();
        assert_eq!(names, ["file.read", "file.patch", "shell.execute"]);
        let results: Vec<_> = script
            .calls
            .iter()
            .map(|call| call.result.as_deref())
            .collect();
        assert_eq!(results, [Some("2 lines"), None, Some("4 passed")]);
        assert!(calls[1..]
            .iter()
            .all(|call| tool_views::parent_call_id(call).as_deref() == Some(PREVIEW_EXEC)));
    }
}
