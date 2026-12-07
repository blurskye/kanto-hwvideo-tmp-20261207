//! The in-chat usage limit notice and its captured continuation actions.
use super::*;
use kanto_client::providers::ProviderAccountsConnection;
use kanto_contracts::{
    providers::{accounts::ProviderAccountView, inventory::find_provider},
    runs::{ResumeTrigger, RunStop, StartedAgentRun, UsageLimitResume},
};
use kanto_frontend_shared::presentation::runtime_selection::is_ready;
use ratatui::text::Line;

const SAVE_FAILURE: &str = "Couldn't save.";
const RESUME_KEY: char = 's';
const ACCOUNT_KEY: char = 'u';
pub(super) const SHORTCUTS: [(&str, char); 2] = [
    ("Resume at reset", RESUME_KEY),
    ("Use another account", ACCOUNT_KEY),
];

fn hint((label, key): (&str, char)) -> String {
    format!("Alt+{} {label}", key.to_ascii_uppercase())
}

pub(super) struct Notice {
    run: String,
    state: UsageLimitResume,
    saving: bool,
    uncertain: bool,
    error: bool,
    check_failed_at: Option<u64>,
    missing: bool,
    continued: bool,
    action_version: u64,
    menu: Option<Menu>,
}

#[derive(Default)]
struct Menu {
    choices: Option<Vec<ProviderAccountView>>,
    selected: usize,
}

type LimitRead = Result<Option<(String, UsageLimitResume, Option<String>)>, ClientError>;

pub(super) enum Reply {
    Read(Option<(String, u64)>, LimitRead),
    Accounts(u64, Result<Vec<ProviderAccountView>, ClientError>),
    Scheduled(String, Result<UsageLimitResume, ClientError>),
    Resumed(String, Result<StartedAgentRun, ClientError>),
}

impl Notice {
    pub fn new(run: String, stop: RunStop) -> Self {
        Self {
            run,
            state: UsageLimitResume {
                stop,
                can_resume: true,
                resume_at_reset: false,
                resumed: None,
            },
            saving: false,
            uncertain: false,
            error: false,
            check_failed_at: None,
            missing: false,
            continued: false,
            action_version: 0,
            menu: None,
        }
    }

    pub(super) fn record_saved_resume(&mut self, state: &UsageLimitResume) {
        if self.state.stop == state.stop && state.resumed.is_some() {
            self.state.resumed = state.resumed.clone();
            self.menu = None;
        }
    }

    pub fn is_pending(&self) -> bool {
        self.saving || self.uncertain
    }

    fn accepts_actions(&self) -> bool {
        !self.missing && !self.continued && self.state.resumed.is_none()
    }

    #[cfg(test)]
    pub(in crate::tui) fn test_state(&self) -> (bool, bool, Option<usize>, bool) {
        (
            self.error,
            self.state.resume_at_reset,
            self.menu
                .as_ref()
                .and_then(|menu| menu.choices.as_ref().map(Vec::len)),
            self.state.resumed.is_some(),
        )
    }

    pub fn display(
        &self,
        anchor: SourceAnchor,
        no_color: bool,
        actionable: bool,
        now: i64,
    ) -> Vec<SourceLine> {
        let RunStop::UsageLimit {
            provider,
            resets_at,
            ..
        } = &self.state.stop;
        let provider = find_provider(provider).map_or(provider.as_str(), |entry| entry.label);
        let label = crate::render::display_text(provider);
        let mut rows = Vec::new();
        let mut push = |text: String, color| {
            let line = usize::MAX - 80 - rows.len();
            rows.push(SourceLine {
                anchor: SourceAnchor { line, ..anchor },
                line: Line::styled(text, theme::style(no_color, color, theme::BG)),
                layout: SourceLayout::Plain,
            });
        };
        let mut heading = format!("◷ Usage limit reached · {label}");
        if let Some(resumed) = &self.state.resumed {
            let state = match resumed.trigger {
                None => "Resumed".into(),
                Some(ResumeTrigger::AtReset) => "Resumed at reset".into(),
                Some(ResumeTrigger::OtherAccount) => format!(
                    "Resumed on {label} · {}",
                    crate::render::display_text(
                        resumed
                            .account_label
                            .as_deref()
                            .unwrap_or("another account")
                    )
                ),
            };
            heading.push_str(&format!(" · {state}"));
        } else if self.continued {
            heading.push_str(" · Resumed");
        } else if let Some(reset) = resets_at {
            let reset = kanto_frontend_shared::presentation::resets::resets_in(*reset, now);
            heading.push_str(&format!(" · {reset}"));
        }
        push(heading, theme::TEXT);
        if actionable && self.accepts_actions() {
            let check = if self.state.resume_at_reset {
                "✓ "
            } else {
                ""
            };
            let hints = if resets_at.is_some() {
                format!("{check}{} · {}", hint(SHORTCUTS[0]), hint(SHORTCUTS[1]))
            } else {
                hint(SHORTCUTS[1])
            };
            push(hints, theme::MUTED);
            if let Some(menu) = &self.menu {
                if let Some(choices) = &menu.choices {
                    if choices.is_empty() {
                        push("No other account".into(), theme::MUTED);
                    } else {
                        let first = menu.selected.saturating_sub(4);
                        for (offset, choice) in choices.iter().skip(first).take(5).enumerate() {
                            let selected = offset + first == menu.selected;
                            let mark = if selected { "▌ " } else { "  " };
                            push(
                                format!("{mark}{}", crate::render::display_text(&choice.label)),
                                if selected {
                                    theme::ACCENT
                                } else {
                                    theme::SECONDARY
                                },
                            );
                        }
                        push("↑↓ move · Enter select · Esc back".into(), theme::MUTED);
                    }
                }
            }
        }
        if actionable {
            if self.check_failed_at.is_some() && self.uncertain {
                push(
                    "Couldn't check the resume. Send again to refresh.".into(),
                    theme::RED,
                );
            } else if self.check_failed_at.is_some() && self.accepts_actions() {
                push(
                    "Couldn't check the resume. Use the shortcut to retry.".into(),
                    theme::RED,
                );
            } else if self.error && self.accepts_actions() {
                push(SAVE_FAILURE.into(), theme::RED);
            }
        }
        rows
    }
}

impl TuiApp {
    pub(super) fn usage_limit_has_focus(&self) -> bool {
        let view = &self.selected().transcript;
        matches!(view.focus, FocusTarget::Composer | FocusTarget::Transcript)
            && !(self.sidebar.visible && self.sidebar.focused)
            && self.close_confirmation.is_none()
            && self.copy_menu.is_none()
            && !self.machine_switch_pending
            && !view.settings.visible()
            && !view.palette.is_open()
            && view.folder.is_none()
            && view.inspector.is_none()
            && view.read_surface.is_none()
            && view.history_visible
    }

    pub(super) fn release_usage_limit_menu(&mut self, previous: TabId) {
        if previous != self.selected_id() || !self.usage_limit_has_focus() {
            if let Some(chat) = self.sessions.get_mut(previous) {
                for notice in chat.transcript.transcript.usage_limits.values_mut() {
                    notice.menu = None;
                }
            }
        }
    }

    pub(super) fn retry_usage_limit(&mut self, tab: TabId) -> anyhow::Result<()> {
        let needs_snapshot = self.sessions.get(tab).is_some_and(|chat| {
            let transcript = &chat.transcript.transcript;
            transcript
                .current_limit_block()
                .and_then(|block| transcript.usage_limits.get(&block))
                .is_some_and(|notice| notice.uncertain && notice.check_failed_at.is_some())
        });
        if needs_snapshot {
            self.load_initial_history(tab)
        } else {
            self.read_usage_limit(tab, true)
        }
    }

    pub(super) fn usage_limit_snapshot(
        transcript: &mut Transcript,
        request_generation: u64,
    ) -> bool {
        let Some(notice) = transcript
            .current_limit_block()
            .and_then(|block| transcript.usage_limits.get_mut(&block))
        else {
            return false;
        };
        if notice.uncertain
            && notice
                .check_failed_at
                .is_some_and(|failed| failed < request_generation)
        {
            notice.uncertain = false;
            true
        } else {
            false
        }
    }

    pub(super) fn read_usage_limit(&mut self, tab: TabId, follow: bool) -> anyhow::Result<()> {
        if let Some(block) = self
            .sessions
            .get(tab)
            .and_then(|chat| chat.transcript.transcript.current_limit_block())
        {
            self.read_usage_limit_block(tab, block, follow)?;
        }
        Ok(())
    }

    fn read_usage_limit_block(
        &mut self,
        tab: TabId,
        block: BlockId,
        follow: bool,
    ) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let Some(chat) = self.sessions.get(tab).filter(|chat| !chat.is_closed()) else {
            return Ok(());
        };
        let notice = chat.transcript.transcript.usage_limits.get(&block);
        if notice.is_some_and(|notice| notice.saving || (follow && notice.state.resumed.is_some()))
        {
            return Ok(());
        }
        let capture = notice.map(|notice| (notice.run.clone(), notice.action_version));
        let owner = self.sessions.capture_request(tab, RequestKind::View)?;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let connection = owner.session.connection();
            let result = async {
                let run = match &capture {
                    Some((run, _)) => run.clone(),
                    None => {
                        let tree = connection.workers(owner.source_chat).await?;
                        let Some(root) = tree.root_run_id else {
                            return Ok(None);
                        };
                        let Some(info) = connection.inspect_run(&root).await? else {
                            return Ok(None);
                        };
                        if info.chat_id != owner.source_chat {
                            return Err(ClientError::InvalidResponse);
                        }
                        info.latest_continuation_run_id.unwrap_or(root)
                    }
                };
                let Some(snapshot) = connection.inspect_run(&run).await? else {
                    return Ok(None);
                };
                if snapshot.chat_id != owner.source_chat {
                    return Err(ClientError::InvalidResponse);
                }
                let successor = snapshot
                    .latest_continuation_run_id
                    .filter(|id| follow && !id.is_empty() && id != &run);
                Ok(snapshot.usage_limit.map(|state| (run, state, successor)))
            }
            .await;
            let _ = sender.send(Completion::UsageLimit(
                owner,
                block,
                Reply::Read(capture, result),
            ));
        });
        Ok(())
    }

    pub(super) fn usage_limit_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        let Event::Key(key) = event else {
            return Ok(false);
        };
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(false);
        };
        if key.kind != crossterm::event::KeyEventKind::Press {
            return Ok(false);
        }
        if !self.usage_limit_has_focus() {
            return Ok(false);
        }
        let tab = self.selected_id();
        let chat = self.selected_mut();
        let allowed = !chat.transcript.history_pending
            && !chat.transcript.running
            && chat.pending().is_none();
        let transcript = &mut chat.transcript.transcript;
        let Some(block) = transcript.current_limit_block().filter(|_| allowed) else {
            return Ok(false);
        };
        let Some(notice) = transcript
            .usage_limits
            .get_mut(&block)
            .filter(|notice| notice.accepts_actions())
        else {
            return Ok(false);
        };
        let account = if let Some(menu) = &mut notice.menu {
            if key.modifiers.is_empty() {
                let length = menu.choices.as_ref().map_or(0, Vec::len);
                match key.code {
                    KeyCode::Esc => {
                        notice.menu = None;
                        return Ok(true);
                    }
                    KeyCode::Up => menu.selected = menu.selected.saturating_sub(1),
                    KeyCode::Down => {
                        menu.selected = (menu.selected + 1).min(length.saturating_sub(1))
                    }
                    KeyCode::Enter if length > 0 => {}
                    KeyCode::Enter => return Ok(true),
                    _ => {
                        notice.menu = None;
                        return Ok(false);
                    }
                }
                if key.code != KeyCode::Enter {
                    return Ok(true);
                }
                Some(menu.choices.as_ref().unwrap()[menu.selected].id.clone())
            } else {
                None
            }
        } else {
            None
        };
        let alt = key.modifiers == KeyModifiers::ALT;
        let RunStop::UsageLimit {
            provider,
            account_id,
            resets_at,
            ..
        } = &notice.state.stop;
        let choose = alt && key.code == KeyCode::Char(ACCOUNT_KEY);
        let toggle = alt && key.code == KeyCode::Char(RESUME_KEY) && resets_at.is_some();
        if !choose && !toggle && account.is_none() {
            return Ok(false);
        }
        if notice.uncertain || notice.check_failed_at.is_some() {
            self.read_usage_limit(tab, true)?;
            return Ok(true);
        }
        if notice.saving {
            return Ok(true);
        }

        let run = notice.run.clone();
        let on = !notice.state.resume_at_reset;
        let provider = provider.clone();
        let account_id = account_id.clone();
        notice.error = false;
        if choose {
            if notice.menu.take().is_some() {
                return Ok(true);
            }
            notice.menu = Some(Menu::default());
        } else {
            notice.menu = None;
            notice.saving = true;
        }

        notice.action_version = notice.action_version.saturating_add(1);
        let version = notice.action_version;
        let kind = if choose {
            RequestKind::View
        } else {
            RequestKind::Mutation
        };
        if choose {
            chat.reading = ReadingPosition::FollowLatest;
            chat.transcript.scroll_rows = 0;
        }
        let owner = self.sessions.capture_request(tab, kind)?;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let connection = owner.session.connection();
            let reply = if choose {
                Reply::Accounts(
                    version,
                    connection
                        .list_provider_accounts(provider.clone())
                        .await
                        .map(|mut accounts| {
                            accounts.retain(|item| {
                                item.id != account_id
                                    && item.provider_id == provider
                                    && is_ready(item)
                            });
                            accounts.sort_by(|left, right| left.label.cmp(&right.label));
                            accounts
                        }),
                )
            } else if let Some(account) = account {
                let result = connection
                    .resume_run(&run, &account)
                    .await
                    .and_then(|started| {
                        if started.chat_id == owner.source_chat
                            && !started.run_id.is_empty()
                            && started.run_id != run
                        {
                            Ok(started)
                        } else {
                            Err(ClientError::InvalidResponse)
                        }
                    });
                Reply::Resumed(run, result)
            } else {
                let result = connection.set_resume_at_reset(&run, on).await;
                Reply::Scheduled(run, result)
            };
            let _ = sender.send(Completion::UsageLimit(owner, block, reply));
        });
        Ok(true)
    }

    pub(super) fn usage_limit_reply(
        &mut self,
        owner: RequestOwner,
        block: BlockId,
        reply: Reply,
    ) -> anyhow::Result<()> {
        let mut reread = None;
        let mut refresh = false;
        let followed = self
            .sessions
            .with_request(&owner, |chat| {
                if chat.chat_id() != owner.source_chat {
                    return false;
                }
                let transcript = &mut chat.transcript.transcript;
                // History can move the notice from a live block to a saved one.
                let stop_block = |run: &str| {
                    transcript
                        .usage_limits
                        .iter()
                        .find_map(|(id, notice)| (notice.run == run).then_some(*id))
                };
                let block = match &reply {
                    Reply::Scheduled(run, _) | Reply::Resumed(run, _) => stop_block(run),
                    Reply::Read(Some((run, _)), _) => stop_block(run),
                    _ => Some(block),
                };
                let current = block.is_some() && transcript.current_limit_block() == block;
                let notice = block.and_then(|id| transcript.usage_limits.get_mut(&id));
                let successor = match reply {
                    Reply::Read(capture, result) => {
                        if notice.as_ref().map(|notice| notice.action_version)
                            != capture.as_ref().map(|(_, version)| *version)
                            || notice.as_ref().is_some_and(|notice| notice.saving)
                        {
                            return false;
                        }
                        match (notice, result) {
                            (Some(notice), Ok(Some((_, state, successor))))
                                if notice.state.stop == state.stop =>
                            {
                                let follow = current
                                    && !notice.continued
                                    && notice.state.resumed.is_none()
                                    && state.resumed.is_some();
                                notice.state = state;
                                notice.uncertain = false;
                                notice.check_failed_at = None;
                                notice.missing = false;
                                if notice.state.resumed.is_some() {
                                    notice.menu = None;
                                }
                                successor.filter(|_| follow)
                            }
                            (None, Ok(Some((run, state, successor)))) if current => {
                                let mut notice = Notice::new(run, state.stop.clone());
                                let follow = state.resumed.is_some();
                                notice.state = state;
                                transcript.usage_limits.insert(block.unwrap(), notice);
                                successor.filter(|_| follow)
                            }
                            (Some(notice), result)
                                if current
                                    && (notice.uncertain || notice.check_failed_at.is_some()) =>
                            {
                                notice.check_failed_at = Some(owner.request_generation);
                                notice.missing = matches!(result, Ok(None));
                                notice.menu = None;
                                refresh = notice.uncertain;
                                None
                            }
                            _ => None,
                        }
                    }
                    Reply::Accounts(version, result) => {
                        if let Some(notice) =
                            notice.filter(|notice| notice.action_version == version)
                        {
                            if let Some(menu) = &mut notice.menu {
                                match result {
                                    Ok(choices) => menu.choices = Some(choices),
                                    Err(_) => {
                                        notice.menu = None;
                                        notice.error = true;
                                    }
                                }
                            }
                        }
                        None
                    }
                    Reply::Resumed(_, Ok(started)) => {
                        if let Some(notice) = notice {
                            notice.saving = false;
                            notice.uncertain = false;
                            notice.continued = true;
                            reread = block.map(|block| (block, false));
                        }
                        Some(started.run_id)
                    }
                    Reply::Scheduled(_, Ok(state)) => {
                        if let Some(notice) = notice {
                            notice.saving = false;
                            notice.uncertain = state.stop != notice.state.stop;
                            if notice.uncertain {
                                reread = block.map(|block| (block, true));
                            } else {
                                notice.state = state;
                            }
                        }
                        None
                    }
                    Reply::Scheduled(_, Err(error)) | Reply::Resumed(_, Err(error)) => {
                        if let Some(notice) = notice {
                            notice.saving = false;
                            notice.uncertain = !error.definitely_rejected();
                            notice.error = true;
                            reread = block.map(|block| (block, true));
                        }
                        None
                    }
                };
                if successor.is_some_and(|run| chat.follow_continuation(run)) {
                    chat.transcript.running = true;
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        let _ = self.sessions.finish_request(&owner);
        if followed {
            self.subscribe(owner.tab)?;
        }
        if let Some((block, follow)) = reread {
            self.read_usage_limit_block(owner.tab, block, follow)?;
        }
        if refresh {
            let snapshot = self
                .sessions
                .capture_request(owner.tab, RequestKind::View)?;
            if !self.read_chat_snapshot(snapshot.clone(), 0) {
                let _ = self.sessions.finish_request(&snapshot);
            }
        }
        Ok(())
    }
}
