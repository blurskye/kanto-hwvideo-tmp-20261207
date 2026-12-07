//! Root view: starting the runtime, then the signed-in workspace.

use crate::theme::px;
use crate::{
    net,
    session::{self, Session},
    settings::prefs::{self, LastChats, OpenWith},
    theme::{Theme, LINE_HEIGHT, TEXT_BASE},
    workspace::Workspace,
};
use gpui::{
    div, prelude::*, AnyElement, App, Context, Entity, IntoElement, Render, Subscription, Task,
    Window,
};
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::conversations::transcript::TranscriptRequest;
use std::{future::Future, time::Duration};

const STARTUP_GRACE: Duration = Duration::from_secs(10);
const STARTUP_PROBLEM: &str = "Can't reach Kanto on this computer.";

/// Only reads are retried. A sign-in that may have taken effect is never replayed here.
async fn retry_reads<T, F: Future<Output = Result<T, ()>>>(
    mut read: impl FnMut() -> F,
    grace: Duration,
) -> Result<T, ()> {
    tokio::time::timeout(grace, async {
        let mut delay = Duration::from_millis(200);
        loop {
            if let Ok(value) = read().await {
                return value;
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(2));
        }
    })
    .await
    .map_err(|_| ())
}

enum StartupTarget {
    Selected(Session, Option<i64>),
    PinnedUnavailable(String),
}

type Startup = (Session, StartupTarget);

async fn startup(last_chats: LastChats) -> Result<Startup, ()> {
    let deadline = tokio::time::Instant::now() + STARTUP_GRACE;
    let result = match retry_reads(session::read_startup, STARTUP_GRACE).await {
        Ok(read) => tokio::time::timeout_at(deadline, session::sign_in(read))
            .await
            .map_err(|_| ())
            .and_then(|result| result),
        Err(()) => Err(()),
    };
    let local = match result {
        Ok(local) => local,
        Err(()) => {
            tokio::time::sleep_until(deadline).await;
            return Err(());
        }
    };
    let target = match crate::settings::prefs::startup_machine() {
        kanto_contracts::device_preferences::StartupMachine::Pinned(id) => {
            match tokio::time::timeout(Duration::from_secs(2), Session::paired(&id)).await {
                Ok(Ok(session)) => Some(session),
                _ => {
                    let label = kanto_client::machines_client::list_machines()
                        .ok()
                        .and_then(|machines| {
                            machines
                                .into_iter()
                                .find(|machine| machine.profile.id == id)
                        })
                        .map_or_else(
                            || "your pinned machine".to_owned(),
                            |machine| machine.profile.label,
                        );
                    return Ok((local, StartupTarget::PinnedUnavailable(label)));
                }
            }
        }
        kanto_contracts::device_preferences::StartupMachine::PlatformDefault => None,
    };
    let selected = target.unwrap_or_else(|| local.clone());
    let mut last_chat = None;
    if prefs::current().open_with == OpenWith::LastChat {
        let key = selected.last_chat_key();
        if let Some((_, chat)) = last_chats
            .into_iter()
            .find(|(machine, chat)| machine.as_deref() == Some(key.as_str()) && *chat > 0)
        {
            let request = TranscriptRequest {
                chat_id: chat,
                before: None,
                through: i64::MAX,
                limit: 1,
            };
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                selected.connection.transcript_page(request),
            )
            .await;
            if !matches!(
                result,
                Ok(Err(
                    ClientError::Rejected(404) | ClientError::Refused { status: 404, .. }
                ))
            ) {
                // A temporary connection failure is not proof the saved chat is gone.
                last_chat = Some(chat);
            }
        }
    }
    Ok((local, StartupTarget::Selected(selected, last_chat)))
}

pub struct AppView {
    phase: Phase,
    _startup: Option<Task<()>>,
    last_chats: LastChats,
    _workspace_changes: Option<Subscription>,
}

enum Phase {
    Starting,
    NeedsRetry,
    PinnedUnavailable { local: Session, label: String },
    Ready(Entity<Workspace>),
}

impl AppView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            phase: Phase::Starting,
            _startup: None,
            last_chats: prefs::last_chats(),
            _workspace_changes: None,
        };
        view.start(cx);
        view
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Starting;
        let pending = net::spawn(cx, startup(self.last_chats.clone()));
        self._startup = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |view, cx| view.on_startup(result, cx)).ok();
        }));
        cx.notify();
    }

    fn on_startup(&mut self, result: Result<Startup, ()>, cx: &mut Context<Self>) {
        self.phase = match result {
            Ok((local, StartupTarget::Selected(session, last_chat))) => {
                Phase::Ready(self.create_workspace(local, session, last_chat, cx))
            }
            Ok((local, StartupTarget::PinnedUnavailable(label))) => {
                Phase::PinnedUnavailable { local, label }
            }
            Err(()) => Phase::NeedsRetry,
        };
        cx.notify();
    }

    pub(crate) fn can_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match &self.phase {
            Phase::Ready(workspace) => {
                workspace.update(cx, |workspace, cx| workspace.can_close_window(window, cx))
            }
            _ => true,
        }
    }

    fn create_workspace(
        &mut self,
        local: Session,
        session: Session,
        last_chat: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Entity<Workspace> {
        let workspace =
            cx.new(|cx| Workspace::new(local, session, crate::live::saved_machines, last_chat, cx));
        workspace.update(cx, |workspace, cx| workspace.open_setup_if_needed(cx));
        self._workspace_changes = Some(cx.observe(&workspace, |this, workspace, cx| {
            let Some((machine, chat)) = workspace.read(cx).current_saved_chat() else {
                return;
            };
            if let Some((_, last)) = this
                .last_chats
                .iter_mut()
                .find(|(key, _)| key.as_deref() == Some(machine.as_str()))
            {
                if *last == chat {
                    return;
                }
                *last = chat;
            } else {
                this.last_chats.push((Some(machine), chat));
            }
            let _ = prefs::save_last_chats(&this.last_chats);
        }));
        workspace
    }

    fn open_local(&mut self, cx: &mut Context<Self>) {
        if let Phase::PinnedUnavailable { local, .. } = &self.phase {
            let local = local.clone();
            self.phase = Phase::Ready(self.create_workspace(local.clone(), local, None, cx));
            cx.notify();
        }
    }
}

fn message(theme: Theme, text: &str) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(theme.muted)
        .child(text.to_owned())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn startup_recovers_from_one_quiet_read_failure() {
        let mut attempts = 0;
        let result = retry_reads(
            || {
                attempts += 1;
                std::future::ready(if attempts == 1 { Err(()) } else { Ok("ready") })
            },
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(result, Ok("ready"));
        assert_eq!(attempts, 2);
    }

    #[tokio::test]
    async fn stalled_startup_ends_without_an_error_label() {
        let result = retry_reads(
            std::future::pending::<Result<(), ()>>,
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(result, Err(()));
    }
}

fn startup_button(
    id: &'static str,
    label: &'static str,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    crate::motion::feedback(
        div()
            .id(id)
            .h(px(28.))
            .px(px(10.))
            .border_1()
            .border_color(theme.line_strong)
            .rounded(px(6.))
            .text_size(px(12.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(on_click),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .focus_outline(theme.secondary)
    .child(label)
    .into_any_element()
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let body = match &self.phase {
            Phase::Starting => message(theme, "Starting Kanto…"),
            Phase::NeedsRetry | Phase::PinnedUnavailable { .. } => {
                let problem = match &self.phase {
                    Phase::PinnedUnavailable { label, .. } => format!("Can't reach {label}."),
                    _ => STARTUP_PROBLEM.to_owned(),
                };
                div()
                    .size_full()
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(div().mb(px(16.)).child(problem))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(startup_button(
                                        "startup-retry",
                                        "Try again",
                                        theme,
                                        cx.listener(|view, _, _, cx| {
                                            if matches!(
                                                view.phase,
                                                Phase::NeedsRetry | Phase::PinnedUnavailable { .. }
                                            ) {
                                                view.start(cx);
                                            }
                                        }),
                                    ))
                                    .when(
                                        matches!(self.phase, Phase::PinnedUnavailable { .. }),
                                        |buttons| {
                                            buttons.child(startup_button(
                                                "startup-local",
                                                "This computer",
                                                theme,
                                                cx.listener(|view, _, _, cx| view.open_local(cx)),
                                            ))
                                        },
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            Phase::Ready(workspace) => workspace.clone().into_any_element(),
        };
        // The body's font: Inter with the web's character variants, 13px at a 1.5 line height.
        // Every element under it inherits the family and the features.
        div()
            .size_full()
            .bg(theme.chrome)
            .text_color(theme.text)
            .font(gpui::Font {
                family: theme.sans.into(),
                features: crate::theme::font_features(),
                fallbacks: None,
                weight: gpui::FontWeight::NORMAL,
                style: gpui::FontStyle::Normal,
            })
            .text_size(px(TEXT_BASE))
            .line_height(gpui::relative(LINE_HEIGHT))
            .child(body)
    }
}
