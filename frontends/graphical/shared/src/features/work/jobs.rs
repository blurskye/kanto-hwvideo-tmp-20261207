//! Background commands an agent started in a chat. Their rows sit in the
//! composer's agent bar; a row opens the command's output as a panel tab.
//! Closing a tab or dropping its stream never stops the command.
use crate::models::AppState;
use dioxus::prelude::*;
use kanto_client::background_jobs::{BackgroundJobOutputConnection, BackgroundJobOutputEvents};
use kanto_client::connection::{ClientError, RuntimeConnection};
use kanto_contracts::tools::project::{BackgroundJob, JobOutputRequest};

pub(crate) const STYLE: &str = include_str!("jobs.css");
/// The output a tab keeps: the newest part of a long log.
const KEPT_OUTPUT: usize = 512 * 1024;

/// The commands of the chat the agent bar follows, read every two seconds.
#[derive(Clone, Copy)]
struct Commands(Signal<Option<(i64, Vec<BackgroundJob>)>>);

/// Reads the chat's commands while it is open. Provided once, beside the agent bar.
pub(crate) fn provide(app: Signal<AppState>) {
    let mut list = use_signal(|| None);
    use_context_provider(|| Commands(list));
    let chat = use_memo(move || {
        let state = app.read();
        (
            crate::features::conversations::subagent_bar::owner_chat(&state) as i64,
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.auth.binding.clone(),
        )
    });
    use_future(move || async move {
        loop {
            let (owner, ..) = chat.peek().clone();
            if owner > 0 {
                let source = crate::features::run_view::capture(app);
                let result = match source.owner_endpoint() {
                    Ok(endpoint) => endpoint.background_jobs(owner, None).await,
                    Err(error) => Err(error),
                };
                if source.root_current() && source.authority_current() && chat.peek().0 == owner {
                    match result {
                        Ok(jobs) => list.set(Some((owner, jobs))),
                        Err(ClientError::Unauthorized | ClientError::Forbidden) => list.set(None),
                        // A dropped read keeps the last list; the next read replaces it.
                        Err(_) => {}
                    }
                }
            } else if list.peek().is_some() {
                list.set(None);
            }
            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
        }
    });
}

/// The chat's commands that are still running, newest first.
pub(crate) fn running(owner: i64) -> Vec<BackgroundJob> {
    let Some(Commands(list)) = try_consume_context::<Commands>() else {
        return Vec::new();
    };
    let list = list.read();
    let mut jobs: Vec<_> = list
        .as_ref()
        .filter(|(chat, _)| *chat == owner)
        .map(|(_, jobs)| {
            jobs.iter()
                .filter(|job| job.status == "running")
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    jobs.sort_by_key(|job| std::cmp::Reverse(job.started_at));
    jobs
}

/// Stops commands one after another; `stopping` names the one command, or is
/// empty while several stop. A failure is one quiet line through `failed`.
pub(crate) fn stop(
    app: Signal<AppState>,
    jobs: Vec<BackgroundJob>,
    mut stopping: Signal<Option<String>>,
) {
    if jobs.is_empty() || stopping.peek().is_some() {
        return;
    }
    let source = crate::features::run_view::capture(app);
    let target = match jobs.as_slice() {
        [job] => job.id.clone(),
        _ => String::new(),
    };
    stopping.set(Some(target));
    spawn(async move {
        let mut broke = false;
        for job in jobs {
            let result = match source.owner_endpoint() {
                Ok(endpoint) => endpoint.stop_background_job(job.chat_id, &job.id).await,
                Err(error) => Err(error),
            };
            broke |= result.is_err();
        }
        if source.root_current() && source.authority_current() {
            stopping.set(None);
            if broke {
                crate::features::notice::show(app, "Couldn't stop the command.");
            }
        }
    });
}

/// One output frame's state, kept while the tab is mounted.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    text: String,
    offset: Option<i64>,
    status: String,
    failed: bool,
}

impl Shown {
    fn append(&mut self, output: &str) {
        self.text.push_str(output);
        if self.text.len() > KEPT_OUTPUT {
            let mut cut = self.text.len() - KEPT_OUTPUT;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
        }
    }
    fn running(&self) -> bool {
        self.status.is_empty() || self.status == "running"
    }
}

/// Ctrl+C copies while text is selected, as in a terminal.
#[cfg(target_arch = "wasm32")]
fn text_selected() -> bool {
    web_sys::window()
        .and_then(|window| window.get_selection().ok().flatten())
        .is_some_and(|selection| !selection.is_collapsed())
}
#[cfg(not(target_arch = "wasm32"))]
fn text_selected() -> bool {
    false
}

/// A background command's output as the terminal it ran in: the command, what it
/// printed, then the prompt again once it has ended. Ctrl+C stops it while it runs.
#[component]
pub(crate) fn CommandOutput(app: Signal<AppState>, job: BackgroundJob, active: bool) -> Element {
    let mut shown = use_signal(Shown::default);
    let stopping = use_signal(|| None::<String>);
    let mut follow = use_signal(|| true);
    let mut port = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let request_job = job.clone();
    use_future(move || {
        let job = request_job.clone();
        async move {
            let mut delay = 500;
            loop {
                let source = crate::features::run_view::capture(app);
                let after_offset = shown.peek().offset;
                let stream = match source.owner_endpoint() {
                    Ok(endpoint) => {
                        endpoint
                            .stream_background_job_output(JobOutputRequest {
                                chat_id: job.chat_id,
                                job_id: job.id.clone(),
                                after_offset,
                            })
                            .await
                    }
                    Err(error) => Err(error),
                };
                match stream {
                    Ok(mut frames) => loop {
                        let frame = frames.next().await;
                        if !source.root_current() || !source.authority_current() {
                            return;
                        }
                        match frame {
                            Ok(Some(frame)) => {
                                delay = 500;
                                let mut next = shown.write();
                                next.append(&frame.output);
                                next.offset = Some(frame.next_offset);
                                next.status = frame.status;
                                next.failed = false;
                                if !next.running() {
                                    return;
                                }
                            }
                            // A stream that ends while the command runs is read again from the last offset.
                            Ok(None) | Err(_) => break,
                        }
                    },
                    Err(
                        ClientError::Unauthorized
                        | ClientError::Forbidden
                        | ClientError::InvalidRequest,
                    ) => {
                        shown.write().failed = true;
                        return;
                    }
                    Err(_) => shown.write().failed = true,
                }
                if !shown.peek().running() {
                    return;
                }
                futures_timer::Delay::new(std::time::Duration::from_millis(delay)).await;
                delay = (delay * 2).min(8_000);
            }
        }
    });
    // New output scrolls into view while you are at the end.
    let length = shown.read().text.len();
    use_effect(use_reactive!(|length, active| {
        let _ = length;
        if !active || !*follow.peek() {
            return;
        }
        if let Some(port) = port.peek().clone() {
            spawn(async move {
                if let Ok(size) = port.get_scroll_size().await {
                    let _ = port
                        .scroll(
                            dioxus::html::geometry::PixelsVector2D::new(0.0, size.height),
                            ScrollBehavior::Instant,
                        )
                        .await;
                }
            });
        }
    }));
    let state = shown.read();
    let live = state.running();
    let text = state.text.clone();
    let failed = state.failed && state.text.is_empty();
    drop(state);
    let key_job = job.clone();
    rsx! {
        style { dangerous_inner_html: STYLE }
        section { class: "shell-output", aria_label: "Output of {job.command}",
            div { class: "shell-output-port", role: "log", aria_label: "Command output", tabindex: "0",
                onmounted: move |event| port.set(Some(event.data())),
                onscroll: move |_| {
                    if let Some(port) = port.peek().clone() {
                        spawn(async move {
                            let (Ok(offset), Ok(size), Ok(rect)) = (port.get_scroll_offset().await, port.get_scroll_size().await, port.get_client_rect().await) else { return; };
                            let at_end = size.height - offset.y - rect.size.height < 24.0;
                            if *follow.peek() != at_end { follow.set(at_end); }
                        });
                    }
                },
                onkeydown: move |event: KeyboardEvent| {
                    let modifiers = event.modifiers();
                    if live && modifiers.ctrl() && !modifiers.shift() && !modifiers.alt()
                        && event.key().to_string().eq_ignore_ascii_case("c")
                        && !text_selected()
                    {
                        event.prevent_default();
                        stop(app, vec![key_job.clone()], stopping);
                    }
                },
                pre { class: "shell-output-text",
                    span { class: "shell-where", "{job.cwd}" }
                    "$ {job.command}\n"
                    "{text}"
                    if live { span { class: "shell-cursor", aria_hidden: "true" } }
                    else {
                        if !text.is_empty() && !text.ends_with('\n') { "\n" }
                        span { class: "shell-where", "{job.cwd}" }
                        "$ "
                        span { class: "shell-cursor idle", aria_hidden: "true" }
                    }
                }
            }
            if failed { p { class: "shell-output-note", role: "status", "Couldn’t read this command’s output." } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_keeps_its_newest_part_on_a_character_boundary() {
        let mut shown = Shown::default();
        shown.append(&"a".repeat(KEPT_OUTPUT - 1));
        shown.append("é and more");
        assert!(shown.text.len() <= KEPT_OUTPUT);
        assert!(shown.text.ends_with("é and more"));
    }

    #[test]
    fn only_a_running_or_unread_command_is_live() {
        let mut shown = Shown::default();
        assert!(shown.running(), "nothing read yet");
        shown.status = "running".into();
        assert!(shown.running());
        shown.status = "exited".into();
        assert!(!shown.running());
    }
}
