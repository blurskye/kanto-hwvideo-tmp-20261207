//! A background command's output, drawn as the terminal it ran in: the command, what it printed
//! (a stop leaves its ^C in the output itself), then the prompt again once it has ended. Ctrl+C
//! stops it, as in a terminal; there is no status bar. Closing the tab never stops the command.
use crate::{
    net,
    session::Session,
    theme::{px, Theme},
};
use futures_util::{SinkExt, StreamExt};
use gpui::{
    div, list, prelude::*, Animation, AnimationExt, AnyElement, Context, FocusHandle, FontWeight,
    KeyDownEvent, ListAlignment, ListState, Render, Task, Window,
};
use kanto_client::{
    background_jobs::{BackgroundJobOutputConnection, BackgroundJobOutputEvents},
    connection::{ClientError, RuntimeConnection},
};
use kanto_contracts::tools::project::{BackgroundJob, JobOutput, JobOutputRequest};
use std::{collections::VecDeque, time::Duration};

/// The output a tab keeps: the newest part of a long log.
const KEPT_OUTPUT: usize = 512 * 1024;
const FONT_SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = 18.85;
pub(super) const MISSING: &str = "The output of this command is no longer available.";
pub(super) const STOP_FAILED: &str = "Couldn't stop the command.";

/// What the tab has read so far.
#[derive(Debug, PartialEq)]
struct Shown {
    /// Whole lines, then the line still being written (empty after a newline).
    lines: VecDeque<String>,
    bytes: usize,
    offset: Option<i64>,
    /// Empty until the first frame; "running" until a frame says otherwise.
    status: String,
    missing: bool,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            lines: VecDeque::from([String::new()]),
            bytes: 0,
            offset: None,
            status: String::new(),
            missing: false,
        }
    }
}

impl Shown {
    fn running(&self) -> bool {
        !self.missing && (self.status.is_empty() || self.status == "running")
    }

    /// Adds output and drops the oldest lines past the kept size. Returns whether lines were
    /// dropped from the front.
    fn append(&mut self, output: &str) -> bool {
        self.bytes += output.len();
        let mut parts = output.split('\n');
        if let (Some(first), Some(last)) = (parts.next(), self.lines.back_mut()) {
            last.push_str(first);
        }
        self.lines.extend(parts.map(str::to_owned));
        let mut trimmed = false;
        while self.bytes > KEPT_OUTPUT && self.lines.len() > 1 {
            let line = self.lines.pop_front().unwrap_or_default();
            self.bytes -= line.len() + 1;
            trimmed = true;
        }
        if self.bytes > KEPT_OUTPUT {
            // One line longer than the kept size keeps its end, cut on a character boundary.
            let line = &mut self.lines[0];
            let mut cut = self.bytes - KEPT_OUTPUT;
            while !line.is_char_boundary(cut) {
                cut += 1;
            }
            line.drain(..cut);
            self.bytes -= cut;
            trimmed = true;
        }
        trimmed
    }

    fn apply(&mut self, frame: JobOutput) -> bool {
        let trimmed = self.append(&frame.output);
        self.offset = Some(frame.next_offset);
        self.status = frame.status;
        trimmed
    }

    /// The rows drawn: the command, each whole line, then the line being written with the
    /// cursor, or the prompt again once the command has ended.
    fn rows(&self) -> usize {
        let ended_after_text =
            !self.running() && self.lines.back().is_some_and(|line| !line.is_empty());
        self.lines.len() + 1 + usize::from(ended_after_text)
    }
}

enum Read {
    Frame(JobOutput),
    Missing,
}

/// How a line of output reads: a failure, a pass, or a stop's ^C.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Plain,
    Bad,
    Good,
    Dim,
}

fn has_word(line: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    line.match_indices(word).any(|(at, _)| {
        !part(line[..at].chars().next_back()) && !part(line[at + word.len()..].chars().next())
    })
}

fn tone(line: &str) -> Tone {
    if line.starts_with("FAILED") || has_word(line, "failed") || line.contains("Error") {
        Tone::Bad
    } else if has_word(line, "passed") {
        Tone::Good
    } else if line == "^C" {
        Tone::Dim
    } else {
        Tone::Plain
    }
}

/// A name as a login shell shows it: lower case, with anything else as "-".
fn slug(value: &str, fallback: &str) -> String {
    let mut slug = String::new();
    for c in value.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        fallback.to_owned()
    } else {
        slug.to_owned()
    }
}

/// The prompt the command ran at: user@host and ~/project.
fn prompt(machine: Option<&str>, cwd: &str) -> (String, String) {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let host = machine.map_or_else(|| "local".to_owned(), |machine| slug(machine, "host"));
    let project = cwd
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    (
        format!("{}@{host}", slug(&user, "user")),
        format!("~/{}", slug(project, "project")),
    )
}

pub struct CommandOutput {
    session: Session,
    pub(super) job: BackgroundJob,
    shown: Shown,
    rows: ListState,
    who: (String, String),
    read: Option<Task<()>>,
    focus: FocusHandle,
    stopping: bool,
}

impl CommandOutput {
    pub(super) fn new(session: Session, job: BackgroundJob, cx: &mut Context<Self>) -> Self {
        let who = prompt(session.machine.as_deref(), &job.cwd);
        let shown = Shown::default();
        let rows = ListState::new(shown.rows(), ListAlignment::Bottom, px(400.));
        let mut view = Self {
            session,
            job,
            shown,
            rows,
            who,
            read: None,
            focus: cx.focus_handle(),
            stopping: false,
        };
        view.read(cx);
        view
    }

    pub(super) fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Streams the output from the last offset read. A stream that ends while the command runs
    /// is read again from there; a frame that is not "running" is the last one.
    fn read(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let chat_id = self.job.chat_id;
        let job_id = self.job.id.clone();
        let mut after = self.shown.offset;
        let (mut send, mut frames) = futures_channel::mpsc::channel(16);
        let stream = net::spawn(cx, async move {
            let mut delay = Duration::from_millis(500);
            loop {
                let request = JobOutputRequest {
                    chat_id,
                    job_id: job_id.clone(),
                    after_offset: after,
                };
                match connection.stream_background_job_output(request).await {
                    Ok(mut events) => {
                        while let Ok(Some(frame)) = events.next().await {
                            delay = Duration::from_millis(500);
                            after = Some(frame.next_offset);
                            let last = frame.status != "running";
                            if send.send(Read::Frame(frame)).await.is_err() || last {
                                return;
                            }
                        }
                    }
                    Err(
                        ClientError::Unauthorized
                        | ClientError::Forbidden
                        | ClientError::InvalidRequest
                        | ClientError::Incompatible
                        | ClientError::Rejected(404),
                    ) => {
                        let _ = send.send(Read::Missing).await;
                        return;
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(8));
            }
        });
        self.read = Some(cx.spawn(async move |this, cx| {
            let _stream = stream;
            while let Some(read) = frames.next().await {
                if this.update(cx, |view, cx| view.apply(read, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn apply(&mut self, read: Read, cx: &mut Context<Self>) {
        let before = self.shown.rows();
        // The last line drawn may grow, so it and the rows after it are measured again.
        let from = self.shown.lines.len();
        let trimmed = match read {
            Read::Frame(frame) => self.shown.apply(frame),
            Read::Missing => {
                self.shown.missing = true;
                false
            }
        };
        let after = self.shown.rows();
        if trimmed {
            self.rows.reset(after);
        } else {
            self.rows.splice(from..before, after - from);
        }
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.stopping || !self.shown.running() {
            return;
        }
        self.stopping = true;
        let connection = self.session.connection.clone();
        let (chat, id) = (self.job.chat_id, self.job.id.clone());
        net::run(
            cx,
            async move {
                connection
                    .stop_background_job(chat, &id)
                    .await
                    .map_err(|error| error.details())
            },
            |view, result, cx| {
                view.stopping = false;
                if result.is_err() {
                    crate::toast::show(STOP_FAILED, cx);
                }
                cx.notify();
            },
        );
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if key.key == "c" && mods.control && !mods.shift && !mods.alt && !mods.platform {
            cx.stop_propagation();
            if !event.is_held {
                self.stop(cx);
            }
        }
    }

    fn prompt_row(&self, theme: Theme) -> gpui::Div {
        div()
            .flex_none()
            .child(
                div()
                    .text_color(theme.success)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.who.0.clone()),
            )
            .child(":")
            .child(
                div()
                    .text_color(theme.accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.who.1.clone()),
            )
            .child("$ ")
    }

    fn row(&self, index: usize, theme: Theme) -> AnyElement {
        let line = |text: &str| {
            let color = match tone(text) {
                Tone::Plain => theme.text,
                Tone::Bad => theme.danger,
                Tone::Good => theme.success,
                Tone::Dim => theme.muted,
            };
            div().min_w_0().text_color(color).child(text.to_owned())
        };
        let lines = &self.shown.lines;
        let last = lines.len();
        // An empty line keeps its height.
        let row = div().w_full().min_h(px(LINE_HEIGHT)).flex().flex_wrap();
        if index == 0 {
            return row
                .child(self.prompt_row(theme))
                .child(div().min_w_0().child(self.job.command.clone()))
                .into_any_element();
        }
        if index < last {
            return div()
                .w_full()
                .min_h(px(LINE_HEIGHT))
                .child(line(&lines[index - 1]))
                .into_any_element();
        }
        let tail = lines.back().map_or("", String::as_str);
        if self.shown.running() {
            return row
                .child(line(tail))
                .child(cursor(theme, false))
                .into_any_element();
        }
        if index == last && !tail.is_empty() {
            return row.child(line(tail)).into_any_element();
        }
        row.child(self.prompt_row(theme))
            .child(cursor(theme, true))
            .into_any_element()
    }
}

/// The block cursor: blinking while the command runs, an outline once the prompt is back.
fn cursor(theme: Theme, idle: bool) -> AnyElement {
    let block = div()
        .flex_none()
        .w(px(FONT_SIZE * 0.6))
        .h(px(FONT_SIZE * 1.1))
        .mt(px((LINE_HEIGHT - FONT_SIZE * 1.1) / 2.));
    if idle {
        return block
            .border_1()
            .border_color(theme.muted)
            .into_any_element();
    }
    let block = block.bg(theme.text);
    if !theme.motion {
        return block.into_any_element();
    }
    block
        .with_animation(
            "command-cursor",
            Animation::new(Duration::from_secs(1)).repeat(),
            |block, turn| block.opacity(if turn < 0.5 { 1. } else { 0. }),
        )
        .into_any_element()
}

impl Render for CommandOutput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.shown.missing && self.shown.bytes == 0 {
            return div()
                .p(px(16.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(MISSING)
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let rows = list(self.rows.clone(), move |index, window, cx| {
            let theme = Theme::for_appearance(window.appearance());
            view.update(cx, |view, _| view.row(index, theme))
                .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full();
        div()
            .id("command-output")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(16.))
                    .py(px(12.))
                    .font_family(theme.mono)
                    .text_size(px(FONT_SIZE))
                    .line_height(px(LINE_HEIGHT))
                    .child(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(output: &str, status: &str, next_offset: i64) -> JobOutput {
        JobOutput {
            next_offset,
            job_id: "job-1".into(),
            status: status.into(),
            exit_code: None,
            output: output.into(),
        }
    }

    #[test]
    fn output_reads_as_lines_then_the_prompt_comes_back() {
        let mut shown = Shown::default();
        assert!(shown.running(), "nothing read yet");
        assert_eq!(shown.rows(), 2, "the command, then the cursor");
        shown.apply(frame("collected 3 items\npart", "running", 22));
        assert_eq!(shown.lines, ["collected 3 items", "part"]);
        shown.apply(frame("ial\n", "running", 26));
        assert_eq!(shown.lines, ["collected 3 items", "partial", ""]);
        assert_eq!(shown.rows(), 4);
        shown.apply(frame("^C", "cancelled", 28));
        assert!(!shown.running());
        assert_eq!(shown.offset, Some(28));
        assert_eq!(
            shown.rows(),
            5,
            "the ^C line, then the prompt on its own row"
        );
    }

    #[test]
    fn a_long_log_keeps_its_newest_part_on_a_character_boundary() {
        let mut shown = Shown::default();
        assert!(!shown.append(&"a".repeat(KEPT_OUTPUT - 1)));
        assert!(shown.append("é and more"));
        assert!(shown.bytes <= KEPT_OUTPUT);
        assert!(shown.lines[0].ends_with("é and more"));
        assert!(shown.append("\nnext line\n"));
        assert_eq!(shown.lines, ["next line", ""]);
    }

    #[test]
    fn lines_take_the_mock_tones() {
        assert_eq!(tone("FAILED tests/test_io.py"), Tone::Bad);
        assert_eq!(tone("1 failed, 2 passed"), Tone::Bad);
        assert_eq!(tone("TypeError: x"), Tone::Bad);
        assert_eq!(tone("3 passed in 0.4s"), Tone::Good);
        assert_eq!(tone("unfailedness passedly"), Tone::Plain);
        assert_eq!(tone("^C"), Tone::Dim);
    }

    #[test]
    fn the_prompt_names_the_machine_and_project_like_a_login_shell() {
        let (_, place) = prompt(None, "/home/me/Research Lab/");
        assert_eq!(place, "~/research-lab");
        let (who, _) = prompt(Some("Build Box"), r"C:\work\kanto");
        assert!(who.ends_with("@build-box"));
        assert_eq!(prompt(None, "").1, "~/project");
    }
}
