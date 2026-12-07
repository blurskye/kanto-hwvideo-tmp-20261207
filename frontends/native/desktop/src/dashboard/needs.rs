//! Needs you and Upkeep: what waits on you, answered in place, as the mock's NeedsRow.
use super::{data::LOCAL, inline_answer, timeline, Answer, Dashboard, DashboardEvent};
use crate::{
    avatar,
    composer::input::{InputEvent, TextInput},
    icons,
    live::MachineKey,
    motion, net,
    session::Session,
    settings::{catalog::Page, layout},
    theme::{px, Theme, MONO},
};
use chrono::{Local, TimeZone};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Focusable, FontWeight, KeyDownEvent,
    SharedString, Window,
};
use kanto_client::{
    attention::AttentionConnection, bots::BotConnection, schedules::SchedulesConnection,
};
use kanto_contracts::{
    attention::{AttentionKind, AttentionRow},
    bots::BotScope,
    runs::submissions::RetryOutcome,
    schedules::{DecideScheduleOccurrence, ScheduleDecision, ScheduleMutation},
    secrets::SecretState,
};
use kanto_frontend_shared::presentation::relative_time::relative_time;
use std::{collections::HashMap, time::Duration};

/// The first rows of Needs you; the rest fold under "Show all N".
pub(super) const SHOWN: usize = 3;

/// One feed row and the machine it came from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Need {
    pub key: MachineKey,
    pub machine: String,
    pub row: AttentionRow,
}

/// Needs you's Sign in (mock): it asks, then signs the account in again in the browser and
/// waits there until the sign-in finishes, when the row says Signed in.
pub(super) struct NeedSignIn {
    id: (String, String),
    machine: MachineKey,
    service: String,
    account_id: String,
    starting: bool,
    /// The sign-in, once Continue in browser is pressed: the link, the code or the pasted
    /// address show under the words.
    page: Option<gpui::Entity<crate::settings::ProvidersPage>>,
    _watch: Option<gpui::Subscription>,
}

/// A button on a row. Its word takes the buttons' place until the row leaves the feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Allow,
    Deny,
    Run,
    Skip,
    Discard,
    Retry,
    Dismiss,
}

impl Act {
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Allow => "Allowed",
            Self::Deny => "Denied",
            Self::Run => "Started",
            Self::Skip => "Skipped",
            Self::Discard => "Discarded",
            Self::Retry => "Retrying",
            Self::Dismiss => "Dismissed",
        }
    }

    pub(super) fn error(self) -> &'static str {
        match self {
            Self::Allow | Self::Deny => "Couldn't answer the request.",
            Self::Run => "Couldn't start the schedule.",
            Self::Skip => "Couldn't skip the run.",
            Self::Discard => "Couldn't discard the changes.",
            Self::Retry => "Couldn't retry the run.",
            Self::Dismiss => "Couldn't dismiss the notice.",
        }
    }
}

/// The rows that wait on you, newest first. Upkeep and quota facts stay out.
pub(super) fn waiting(mut needs: Vec<Need>) -> Vec<Need> {
    needs.retain(|need| need.row.kind.needs_you());
    needs.sort_by_key(|need| std::cmp::Reverse(need.row.since));
    needs
}

/// How long ago: now, 4m, 2h, 3d, Nov 21.
pub(super) fn ago(at: i64, now: i64) -> String {
    if at <= 0 {
        String::new()
    } else if now - at < 60 {
        "now".into()
    } else {
        relative_time(Some(at), now)
    }
}

/// How long until: in 4m, in 2h, in 3d, then the date.
pub(super) fn ahead(at: i64, now: i64) -> String {
    let gap = at - now;
    if gap < 60 {
        "now".into()
    } else if gap < 3600 {
        format!("in {}m", gap / 60)
    } else if gap < 86_400 {
        format!("in {}h", gap / 3600)
    } else if gap < 7 * 86_400 {
        format!("in {}d", gap / 86_400)
    } else {
        Local
            .timestamp_opt(at, 0)
            .single()
            .map(|at| at.format("%b %-d").to_string())
            .unwrap_or_default()
    }
}

/// An Upkeep row: what it is, what is off, and the one place that fixes it.
#[derive(Debug, PartialEq)]
pub(super) struct Upkeep {
    pub id: String,
    pub key: MachineKey,
    pub icon: &'static str,
    pub name: String,
    pub text: String,
    pub action: &'static str,
    pub page: Page,
}

/// Secrets that expire and saved resets about to lapse, one row per account's resets.
/// `account` names a reset's provider and account.
pub(super) fn upkeep(
    rows: &[(MachineKey, &AttentionRow)],
    account: impl Fn(&MachineKey, &str) -> Option<(String, String)>,
    now: i64,
) -> Vec<Upkeep> {
    let mut items: Vec<Upkeep> = Vec::new();
    let mut resets: Vec<(MachineKey, String, usize, i64)> = Vec::new();
    for (key, row) in rows {
        match &row.kind {
            AttentionKind::SecretExpiring {
                name,
                expires_at,
                state,
            } => {
                let expired =
                    *state == SecretState::Expired || expires_at.is_some_and(|at| at <= now);
                items.push(Upkeep {
                    id: row.event_id.clone(),
                    key: key.clone(),
                    icon: icons::KIT_KEY,
                    name: name.clone(),
                    text: match expires_at {
                        _ if expired => "Expired".into(),
                        Some(at) => format!("Expires {}", ahead(*at, now)),
                        None => String::new(),
                    },
                    action: "Renew",
                    page: Page::Secrets,
                });
            }
            AttentionKind::ResetExpiring {
                account_id,
                expires_at,
                ..
            } => match resets
                .iter_mut()
                .find(|(source, id, ..)| source == key && id == account_id)
            {
                Some((_, _, count, soonest)) => {
                    *count += 1;
                    *soonest = (*soonest).min(*expires_at);
                }
                None => resets.push((key.clone(), account_id.clone(), 1, *expires_at)),
            },
            _ => {}
        }
    }
    for (key, account_id, count, soonest) in resets {
        let (provider, label) = account(&key, &account_id).unwrap_or((String::new(), account_id));
        let plural = if count == 1 { "" } else { "s" };
        items.push(Upkeep {
            id: format!("resets:{}:{label}", key.as_deref().unwrap_or(LOCAL)),
            key,
            icon: icons::KIT_REFRESH,
            name: format!("{count} saved reset{plural}"),
            text: [provider, label, format!("gone {}", ahead(soonest, now))]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            action: "Usage",
            page: Page::Usage,
        });
    }
    items
}

/// The words of a row: who asks, where, and what it wants.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Said {
    pub who: String,
    pub place: String,
    pub what: String,
    pub code: Option<String>,
    pub meanwhile: bool,
}

/// What a feed row says. `names` finds a bot's or run's name and a chat's title.
pub(super) fn said(row: &AttentionRow, names: &Names, now_clock: impl Fn(i64) -> String) -> Said {
    let bot = row
        .bot_id
        .as_deref()
        .and_then(|id| names.bots.get(id).cloned());
    let chat = row.chat_id.and_then(|id| names.chats.get(&id).cloned());
    // A project a bot asks for: the run waits on it, and the row names that project, not the
    // one the run works in (grants/sentence.ts).
    let asked = match &row.kind {
        AttentionKind::BotAsk {
            command: None,
            scope: BotScope::Project(id),
            ..
        } => Some(
            names
                .projects
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.clone()),
        ),
        _ => None,
    };
    let mut said = match &row.kind {
        AttentionKind::BotAsk {
            bot_name,
            action,
            command,
            scope,
            ..
        } => Said {
            who: bot_name.clone(),
            what: match command {
                Some(_) => "Wants to run".into(),
                None if asked.is_some() => "Wants to use this project".into(),
                None => action.clone(),
            },
            code: command.clone(),
            meanwhile: row.bot_id.is_some()
                && !matches!(scope, BotScope::Project(_) | BotScope::AllProjects),
            ..Said::default()
        },
        AttentionKind::Question { question } => Said {
            who: names
                .runs
                .get(&question.run_id)
                .cloned()
                .or(bot.clone())
                .unwrap_or_else(|| "Agent".into()),
            what: question
                .questions
                .iter()
                .map(|question| question.question.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            ..Said::default()
        },
        AttentionKind::FailedRun { title, message, .. } => Said {
            who: title.clone(),
            what: message.clone(),
            ..Said::default()
        },
        AttentionKind::Changes {
            scan_fault, files, ..
        } => Said {
            who: bot.clone().unwrap_or_else(|| "Bot".into()),
            what: scan_fault.clone().unwrap_or_else(|| {
                let plural = if *files == 1 { "file" } else { "files" };
                format!("Changed {files} {plural} in its copy")
            }),
            ..Said::default()
        },
        AttentionKind::ConnectorDown { explanation, .. } => Said {
            who: bot.clone().unwrap_or_else(|| "Connector".into()),
            what: explanation.clone(),
            ..Said::default()
        },
        AttentionKind::ScheduleConfirm { title, .. } => Said {
            who: title.clone(),
            what: match row.since {
                0 => "Run it now?".into(),
                due => format!("Was due at {}. Run it now?", now_clock(due)),
            },
            ..Said::default()
        },
        AttentionKind::ScheduleBlocked { title, reason, .. } => Said {
            who: title.clone(),
            what: reason.clone(),
            ..Said::default()
        },
        AttentionKind::BrowserTakeover { reason, .. } => Said {
            who: bot
                .clone()
                .or_else(|| chat.as_ref().map(|(name, _)| name.clone()))
                .unwrap_or_else(|| "Browser".into()),
            what: reason.clone(),
            ..Said::default()
        },
        AttentionKind::AccountSignIn {
            provider_id, label, ..
        } => Said {
            who: format!("{} · {label}", super::usage::provider_label(provider_id)),
            what: "Signed out. Runs on it fail until you sign in.".into(),
            ..Said::default()
        },
        AttentionKind::SecretExpiring { name, .. } => Said {
            who: name.clone(),
            ..Said::default()
        },
        AttentionKind::QuotaLow { window, .. } => Said {
            who: window.clone(),
            ..Said::default()
        },
        AttentionKind::ResetExpiring { .. } => Said::default(),
    };
    said.place = asked
        .or_else(|| chat.map(|(_, title)| title))
        .or_else(|| {
            let directory = row.project_id.as_deref()?;
            names.projects.get(directory).cloned()
        })
        .or_else(|| names.machine.clone())
        .unwrap_or_default();
    // A failed chat is named by its title: don't say it twice.
    if said.place == said.who {
        said.place.clear();
    }
    said
}

/// The names one machine's rows are told with.
#[derive(Default)]
pub(super) struct Names {
    /// Bot id to name.
    pub bots: HashMap<String, String>,
    /// Run id to the agent's or bot's name.
    pub runs: HashMap<String, String>,
    /// Chat id to (who works in it, its title).
    pub chats: HashMap<i64, (String, String)>,
    /// Project directory id to the project's name.
    pub projects: HashMap<String, String>,
    /// The machine's name when it is not this computer.
    pub machine: Option<String>,
}

/// The icon in a row's lead slot when no bot face or provider logo stands there.
fn kind_icon(kind: &AttentionKind) -> &'static str {
    match kind {
        AttentionKind::Question { .. } => icons::KIT_CHAT,
        AttentionKind::BotAsk { .. } => icons::SHIELD,
        AttentionKind::Changes { .. } => icons::BRANCH,
        AttentionKind::AccountSignIn { .. } | AttentionKind::SecretExpiring { .. } => {
            icons::KIT_KEY
        }
        AttentionKind::BrowserTakeover { .. } => icons::KIT_WINDOW,
        AttentionKind::FailedRun { .. } => icons::LU_ALERT,
        AttentionKind::ConnectorDown { .. } => icons::KIT_PLUG,
        AttentionKind::ScheduleConfirm { .. } | AttentionKind::ScheduleBlocked { .. } => {
            icons::SB_CALENDAR
        }
        AttentionKind::QuotaLow { .. } | AttentionKind::ResetExpiring { .. } => icons::KIT_REFRESH,
    }
}

/// A row button: the kit button at the rows' 26px height. The desktop kit draws a row's primary
/// action as an outline too; only a dialog's footer fills it.
fn need_button(id: SharedString, label: &str, _primary: bool, theme: Theme) -> motion::Feedback {
    layout::outline_button(id, label, theme)
        .h(px(26.))
        .min_w(px(0.))
        .px(px(10.))
        .text_size(px(12.5))
}

impl Dashboard {
    /// Everything waiting on you across the shown machines, newest first.
    pub(super) fn needs(&self, cx: &Context<Self>) -> Vec<Need> {
        let live = self.live.read(cx);
        let duplicate = self.listing.as_ref().and_then(|l| l.loopback.as_deref());
        let rows = live
            .machines()
            .iter()
            .filter(|machine| duplicate != Some(machine.key.as_deref().unwrap_or(LOCAL)))
            .flat_map(|machine| {
                let runtime = machine.key.as_deref().unwrap_or(LOCAL);
                live.feed(&machine.key)
                    .into_iter()
                    .flat_map(|feed| &feed.rows)
                    .filter(|row| match &row.kind {
                        AttentionKind::Question { question } => !self
                            .answered
                            .contains(&(runtime.to_owned(), question.id.clone())),
                        _ => true,
                    })
                    .map(|row| Need {
                        key: machine.key.clone(),
                        machine: runtime.to_owned(),
                        row: row.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        waiting(rows)
    }

    /// The Upkeep rows across the shown machines.
    pub(super) fn upkeep(&self, cx: &Context<Self>) -> Vec<Upkeep> {
        let live = self.live.read(cx);
        let duplicate = self.listing.as_ref().and_then(|l| l.loopback.as_deref());
        let rows: Vec<_> = live
            .machines()
            .iter()
            .filter(|machine| duplicate != Some(machine.key.as_deref().unwrap_or(LOCAL)))
            .flat_map(|machine| {
                live.feed(&machine.key)
                    .into_iter()
                    .flat_map(|feed| &feed.rows)
                    .map(|row| (machine.key.clone(), row))
            })
            .collect();
        let listing = self.listing.as_ref();
        upkeep(
            &rows,
            |key, account_id| {
                let usage = listing?.usage.get(key.as_deref().unwrap_or(LOCAL))?;
                let account = usage
                    .accounts
                    .iter()
                    .find(|account| account.account_id == account_id)?;
                let provider = super::usage::provider_label(&account.provider_id);
                Some((provider.to_owned(), account.label.clone()))
            },
            self.time.now,
        )
    }

    /// The names a machine's rows are told with, from what the dashboard has read.
    fn names(&self, machine: &str, cx: &Context<Self>) -> Names {
        let mut names = Names::default();
        let bots = self
            .listing
            .as_ref()
            .and_then(|listing| listing.bots.get(machine).map(Vec::as_slice))
            .or_else(|| {
                self.sidebar
                    .read(cx)
                    .bots_on((machine != LOCAL).then_some(machine))
            })
            .unwrap_or_default();
        names.bots = bots
            .iter()
            .map(|bot| (bot.id.clone(), bot.name.clone()))
            .collect();
        if let Some(listing) = &self.listing {
            for run in listing.runs.iter().chain(&listing.finished) {
                if run.machine == machine {
                    names
                        .runs
                        .insert(run.record.run_id.clone(), run.name.clone());
                    let chat = (run.name.clone(), run.record.title.clone());
                    names.chats.entry(run.record.chat_id).or_insert(chat);
                }
            }
            for (directory, project) in listing.directory_projects(machine) {
                if let Some(title) = listing.project_title(machine, project) {
                    names
                        .projects
                        .insert(directory.to_owned(), title.to_owned());
                }
            }
            if machine != LOCAL {
                names.machine = listing
                    .machines
                    .iter()
                    .find(|known| known.id == machine)
                    .map(|known| known.name.clone());
            }
        }
        names
    }

    /// Act on a row in place: the chosen word shows at once and goes back to the buttons if
    /// the machine refuses.
    pub(super) fn act(&mut self, need: &Need, act: Act, cx: &mut Context<Self>) {
        let id = (need.machine.clone(), need.row.event_id.clone());
        if self.settled.contains_key(&id) {
            return;
        }
        self.settled.insert(id.clone(), act.word());
        let local = self.session.clone();
        let source = need.key.clone();
        let row = need.row.clone();
        net::run_owned(
            cx,
            async move {
                let session = match source.as_deref() {
                    Some(id) => Session::paired(id).await?,
                    None => local,
                };
                let connection = &session.connection;
                let fail = |error: kanto_client::connection::ClientError| error.to_string();
                match (&row.kind, act) {
                    (AttentionKind::BotAsk { ask_id, .. }, Act::Allow | Act::Deny) => connection
                        .answer_bot_ask(ask_id.clone(), act == Act::Allow)
                        .await
                        .map_err(fail),
                    (
                        AttentionKind::ScheduleConfirm {
                            schedule_id,
                            revision,
                            occurrence_id,
                            ..
                        },
                        Act::Run | Act::Skip,
                    ) => connection
                        .decide_schedule_occurrence(DecideScheduleOccurrence {
                            target: ScheduleMutation {
                                id: schedule_id.clone(),
                                expected_revision: *revision,
                            },
                            occurrence_id: occurrence_id.clone(),
                            decision: match act {
                                Act::Run => ScheduleDecision::Confirm,
                                _ => ScheduleDecision::Skip,
                            },
                        })
                        .await
                        .map(|_| ())
                        .map_err(fail),
                    (
                        AttentionKind::Changes {
                            target, revision, ..
                        },
                        Act::Discard,
                    ) => connection
                        .discard_bot_changes(target.clone(), Some(revision.clone()))
                        .await
                        .map_err(fail),
                    (AttentionKind::FailedRun { run_id, .. }, Act::Retry) => {
                        let chat = row.chat_id.ok_or_else(|| "no chat".to_owned())?;
                        let request = crate::chat::retry::request(
                            session.runtime_id.clone(),
                            chat,
                            run_id.clone(),
                        );
                        match connection.retry_run(&request).await.map_err(fail)? {
                            RetryOutcome::Accepted(_) => {}
                            _ => return Err("not retried".into()),
                        }
                        // The new run carries on; the failure it answers leaves the list.
                        connection
                            .dismiss_attention(row.event_id.clone())
                            .await
                            .map_err(fail)
                    }
                    (_, Act::Dismiss) => connection
                        .dismiss_attention(row.event_id.clone())
                        .await
                        .map_err(fail),
                    _ => Err("unsupported".into()),
                }
            },
            move |this, result: Result<(), String>, cx| {
                if result.is_err() {
                    this.settled.remove(&id);
                    crate::toast::show(act.error(), cx);
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn open_sign_in(&mut self, need: &Need, cx: &mut Context<Self>) {
        let AttentionKind::AccountSignIn {
            account_id,
            provider_id,
            ..
        } = &need.row.kind
        else {
            return;
        };
        self.sign_in = Some(NeedSignIn {
            id: (need.machine.clone(), need.row.event_id.clone()),
            machine: need.key.clone(),
            service: crate::settings::provider_name(provider_id),
            account_id: account_id.clone(),
            starting: false,
            page: None,
            _watch: None,
        });
        cx.notify();
    }

    fn close_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in = None;
        cx.notify();
    }

    fn continue_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(sign_in) = self
            .sign_in
            .as_mut()
            .filter(|sign_in| !sign_in.starting && sign_in.page.is_none())
        else {
            return;
        };
        sign_in.starting = true;
        let local = self.session.clone();
        let source = sign_in.machine.clone();
        let id = sign_in.id.clone();
        net::run_owned(
            cx,
            async move {
                match source.as_deref() {
                    Some(id) => Session::paired(id).await,
                    None => Ok(local),
                }
            },
            move |this, result, cx| {
                let Some(sign_in) = this.sign_in.as_mut().filter(|sign_in| sign_in.id == id) else {
                    return;
                };
                sign_in.starting = false;
                let Ok(session) = result else {
                    crate::toast::show("Couldn't start sign-in.", cx);
                    cx.notify();
                    return;
                };
                let account = sign_in.account_id.clone();
                let page = cx.new(|cx| {
                    let mut page = crate::settings::ProvidersPage::new(session, cx);
                    page.show_flow_only();
                    page.on_open(cx);
                    page.sign_in_account(account, cx);
                    page
                });
                sign_in._watch =
                    Some(cx.observe(&page, |this, page, cx| this.sign_in_changed(page, cx)));
                sign_in.page = Some(page);
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// A finished sign-in settles the row; one that ended asks again (the page said why).
    fn sign_in_changed(
        &mut self,
        page: gpui::Entity<crate::settings::ProvidersPage>,
        cx: &mut Context<Self>,
    ) {
        let Some(signed_in) = page.read(cx).sign_in_outcome() else {
            cx.notify();
            return;
        };
        let Some(sign_in) = self.sign_in.take() else {
            return;
        };
        if signed_in {
            self.settled.insert(sign_in.id, "Signed in");
        } else {
            self.sign_in = Some(NeedSignIn {
                page: None,
                _watch: None,
                ..sign_in
            });
        }
        cx.notify();
    }

    pub(super) fn sign_in_dialog(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sign_in = self.sign_in.as_ref()?;
        let service = &sign_in.service;
        let waiting = sign_in.starting || sign_in.page.is_some();
        let words = if sign_in.page.is_some() {
            format!("Finish signing in to {service} in your browser.")
        } else {
            format!("{service} opens in your browser.")
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(19.5))
                    .text_color(theme.secondary)
                    .child(words),
            )
            .children(sign_in.page.clone());
        let go: AnyElement = if waiting {
            layout::primary_button_off("need-sign-in-continue", "Waiting\u{2026}", theme)
                .into_any_element()
        } else {
            layout::primary_button("need-sign-in-continue", "Continue in browser", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.continue_sign_in(cx)))
                .into_any_element()
        };
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                layout::outline_button("need-sign-in-cancel", "Cancel", theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_sign_in(cx))),
            )
            .child(go);
        Some(crate::settings::modal::render(
            &format!("Sign in to {service}"),
            body,
            footer,
            theme,
            window,
            cx,
            Self::close_sign_in,
        ))
    }

    /// Open the place a row is about: its chat, its schedule or the settings page that fixes it.
    pub(super) fn open_need(&mut self, need: &Need, cx: &mut Context<Self>) {
        let local = self.session.clone();
        let source = need.key.clone();
        let row = need.row.clone();
        let task = net::run_owned(
            cx,
            async move {
                match source.as_deref() {
                    Some(id) => Session::paired(id).await,
                    None => Ok(local),
                }
            },
            move |_, result, cx| {
                match result {
                    Ok(session) => {
                        let page = match &row.kind {
                            AttentionKind::SecretExpiring { .. } => Some(Page::Secrets),
                            AttentionKind::AccountSignIn { .. } => Some(Page::Providers),
                            AttentionKind::QuotaLow { .. }
                            | AttentionKind::ResetExpiring { .. } => Some(Page::Usage),
                            AttentionKind::ConnectorDown { .. } => Some(Page::Bots),
                            AttentionKind::Changes { .. } if row.chat_id.is_none() => {
                                Some(Page::Bots)
                            }
                            _ => None,
                        };
                        let schedule = match &row.kind {
                            AttentionKind::ScheduleBlocked { schedule_id, .. }
                            | AttentionKind::ScheduleConfirm { schedule_id, .. } => {
                                Some(schedule_id.clone())
                            }
                            _ => None,
                        };
                        if let Some(page) = page {
                            cx.emit(DashboardEvent::Settings(session, page, row.bot_id));
                        } else if let Some(schedule) = schedule {
                            cx.emit(DashboardEvent::Schedules(session, Some(schedule)));
                        } else if let Some(chat) = row.chat_id {
                            cx.emit(DashboardEvent::Open(session, chat, String::new()));
                        }
                    }
                    Err(_) => crate::toast::show("Couldn't open the notice.", cx),
                }
                cx.notify();
            },
        );
        self.pending_open = Some(task);
    }

    /// Answer a question in place when one typed line answers it; otherwise in its chat.
    fn answer(&mut self, need: &Need, window: &mut Window, cx: &mut Context<Self>) {
        let AttentionKind::Question { question } = &need.row.kind else {
            return;
        };
        let key = (need.machine.clone(), question.id.clone());
        if let Some(answer) = self.answers.get(&key) {
            if !answer.sending {
                self.answers.remove(&key);
                cx.notify();
            }
            return;
        }
        let session = self
            .listing
            .as_ref()
            .and_then(|listing| listing.sessions.get(&need.machine).cloned());
        let Some(session) = session.filter(|_| inline_answer(&question.questions)) else {
            self.open_need(need, cx);
            return;
        };
        let input = cx.new(|cx| TextInput::new(cx, "Your answer", false, false));
        let submit = key.clone();
        cx.subscribe(&input, move |this, _, event: &InputEvent, cx| match event {
            InputEvent::Submit => this.send_answer(&submit, cx),
            // Send is off while the field is empty.
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        window.focus(&input.focus_handle(cx));
        self.answers.insert(
            key,
            Answer {
                session,
                machine: need.machine.clone(),
                pending: question.clone(),
                input,
                sending: false,
                error: None,
            },
        );
        cx.notify();
    }

    pub(super) fn needs_section(
        &self,
        needs: &[Need],
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = if self.all_needs || needs.len() <= SHOWN {
            needs.len()
        } else {
            SHOWN
        };
        let mut list = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.content);
        for (index, need) in needs.iter().take(shown).enumerate() {
            list = list.child(
                div()
                    .when(index > 0, |row| row.border_t_1().border_color(theme.line))
                    .child(self.need_row(need, theme, window, cx)),
            );
        }
        if shown < needs.len() {
            list = list.child(
                super::more_row("dashboard-needs-all", needs.len(), 46., theme).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.all_needs = true;
                        cx.notify();
                    }),
                ),
            );
        }
        super::section("Needs you", Some(needs.len()), theme)
            .child(list)
            .into_any_element()
    }

    fn need_row(
        &self,
        need: &Need,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &need.row;
        let names = self.names(&need.machine, cx);
        let said = said(row, &names, timeline::clock);
        let id = format!("need-{}-{}", need.machine, row.event_id);
        let settled = self
            .settled
            .get(&(need.machine.clone(), row.event_id.clone()))
            .copied();
        let answer = match &row.kind {
            AttentionKind::Question { question } => self
                .answers
                .get(&(need.machine.clone(), question.id.clone())),
            _ => None,
        };
        let opens = row.chat_id.is_some()
            || matches!(
                row.kind,
                AttentionKind::ConnectorDown { .. }
                    | AttentionKind::ScheduleBlocked { .. }
                    | AttentionKind::ScheduleConfirm { .. }
            );
        let host = avatar::Host::new(SharedString::from(format!("{id}-gaze")), window, cx);
        let lead = match (&row.bot_id, &row.kind) {
            (Some(bot), _) => {
                let look = self
                    .listing
                    .as_ref()
                    .and_then(|listing| listing.bots.get(&need.machine))
                    .and_then(|bots| bots.iter().find(|saved| saved.id == *bot))
                    .map_or_else(|| avatar::Look::face(bot), avatar::Look::of);
                avatar::avatar(SharedString::from(format!("{id}-face")), look, 20., theme)
                    .attention(true)
                    .host(&host)
                    .into_any_element()
            }
            (None, AttentionKind::AccountSignIn { provider_id, .. }) => gpui::svg()
                .path(format!("providers/{provider_id}.svg"))
                .size(px(16.))
                .text_color(theme.text)
                .into_any_element(),
            (None, kind) => {
                let color = match kind {
                    AttentionKind::FailedRun { .. } => theme.danger,
                    _ => theme.secondary,
                };
                icons::icon(kind_icon(kind), px(16.), color).into_any_element()
            }
        };
        let open = need.clone();
        // Plain truncation: a line clamp in this shrinking column laid the words out at no width.
        let who = div()
            .id(SharedString::from(format!("{id}-who")))
            .min_w_0()
            .truncate()
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(said.who.clone())
            .when(opens, |who| {
                who.cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.open_need(&open, cx)),
                    )
            });
        let head = div()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_w_0()
            .line_height(px(20.))
            .child(who)
            .when(!said.place.is_empty(), |head| {
                head.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(said.place.clone()),
                )
            });
        let mut text = div()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(theme.secondary);
        if let Some(code) = &said.code {
            text = text
                .child(div().flex_none().child(said.what.clone()))
                .child(
                    div()
                        .min_w_0()
                        .px(px(5.))
                        .rounded(px(5.))
                        .bg(theme.raised)
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(theme.text)
                        .truncate()
                        .child(code.clone()),
                );
        } else {
            text = text.child(div().min_w_0().truncate().child(said.what.clone()));
        }
        if said.meanwhile {
            text = text.child(
                div()
                    .flex_none()
                    .text_color(theme.muted)
                    .child("· carrying on meanwhile"),
            );
        }
        let buttons = self.need_buttons(need, settled, answer.is_some(), theme, cx);
        let faded = if settled.is_some() { 0.55 } else { 1. };
        let mut body = motion::feedback(
            div()
                .id(SharedString::from(id.clone()))
                .relative()
                .min_h(px(56.))
                .px(px(14.))
                .py(px(8.))
                .flex()
                .flex_col()
                .when(answer.is_some(), |row| row.bg(theme.hover)),
            gpui::transparent_black(),
            theme.hover,
            theme.hover,
            true,
        )
        .timing(Duration::from_millis(150), motion::ease)
        .child(host.layer())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(faded)
                        .child(lead),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .opacity(faded)
                        .child(head)
                        .child(text),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(theme.muted)
                        .opacity(faded)
                        .child(ago(row.since, self.time.now)),
                )
                .child(
                    div()
                        .flex_none()
                        .min_h(px(26.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.))
                        .child(buttons),
                ),
        );
        if let Some(answer) = answer {
            let send = (need.machine.clone(), answer.pending.id.clone());
            let close = send.clone();
            let ready = !answer.sending && !answer.input.read(cx).text().trim().is_empty();
            body = body.child(
                div()
                    // Escape in the field closes the answer, as clicking Answer again does.
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key != "escape"
                            || event.keystroke.modifiers != gpui::Modifiers::default()
                        {
                            return;
                        }
                        cx.stop_propagation();
                        if this
                            .answers
                            .get(&close)
                            .is_some_and(|answer| !answer.sending)
                        {
                            this.answers.remove(&close);
                            cx.notify();
                        }
                    }))
                    .mt(px(8.))
                    .ml(px(32.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .min_h(px(30.))
                            .child(answer.input.clone()),
                    )
                    .child(
                        layout::primary_button(
                            SharedString::from(format!("{id}-send")),
                            "Send",
                            theme,
                        )
                        .min_h(px(30.))
                        .when(!ready, |button| button.opacity(0.5).cursor_default())
                        .when(ready, |button| {
                            button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.send_answer(&send, cx)
                            }))
                        }),
                    ),
            );
            if let Some(error) = answer.error {
                body = body.child(
                    div()
                        .mt(px(4.))
                        .ml(px(32.))
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(error),
                );
            }
        }
        body.into_any_element()
    }

    fn need_buttons(
        &self,
        need: &Need,
        settled: Option<&'static str>,
        answering: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(word) = settled {
            return div()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.5))
                .text_color(theme.secondary)
                .child(icons::icon(icons::KIT_CHECK, px(14.), theme.success))
                .child(word)
                .into_any_element();
        }
        let row = &need.row;
        let base = format!("need-{}-{}", need.machine, row.event_id);
        let act_button = |label: &str, act: Act, primary: bool, cx: &mut Context<Self>| {
            let need = need.clone();
            need_button(
                SharedString::from(format!("{base}-{label}")),
                label,
                primary,
                theme,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.act(&need, act, cx)))
            .into_any_element()
        };
        let open_button = |label: &str, primary: bool, cx: &mut Context<Self>| {
            let need = need.clone();
            need_button(
                SharedString::from(format!("{base}-{label}")),
                label,
                primary,
                theme,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_need(&need, cx)))
            .into_any_element()
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        match &row.kind {
            AttentionKind::BotAsk {
                command_truncated, ..
            } => {
                buttons.push(act_button("Deny", Act::Deny, false, cx));
                // A cut-off command is allowed only after reading all of it in the chat.
                buttons.push(match command_truncated {
                    Some(true) if row.chat_id.is_some() => open_button("Allow\u{2026}", true, cx),
                    _ => act_button("Allow", Act::Allow, true, cx),
                });
            }
            AttentionKind::Question { .. } => {
                let need = need.clone();
                buttons.push(
                    need_button(
                        SharedString::from(format!("{base}-answer")),
                        "Answer",
                        false,
                        theme,
                    )
                    .when(answering, |button| button.bg(theme.selected))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.answer(&need, window, cx)
                    }))
                    .into_any_element(),
                );
            }
            AttentionKind::FailedRun { .. } => {
                buttons.push(act_button("Dismiss", Act::Dismiss, false, cx));
                if row.chat_id.is_some() {
                    buttons.push(act_button("Retry", Act::Retry, true, cx));
                }
            }
            AttentionKind::Changes { .. } => {
                buttons.push(act_button("Discard", Act::Discard, false, cx));
                buttons.push(open_button("Review", true, cx));
            }
            AttentionKind::ConnectorDown { .. } | AttentionKind::ScheduleBlocked { .. } => {
                buttons.push(open_button("Fix", false, cx));
            }
            AttentionKind::ScheduleConfirm { .. } => {
                buttons.push(act_button("Skip", Act::Skip, false, cx));
                buttons.push(act_button("Run", Act::Run, true, cx));
            }
            AttentionKind::BrowserTakeover { .. } if row.chat_id.is_some() => {
                buttons.push(open_button("Open", false, cx));
            }
            AttentionKind::AccountSignIn { .. } => {
                let need = need.clone();
                buttons.push(
                    need_button(
                        SharedString::from(format!("{base}-sign-in")),
                        "Sign in",
                        false,
                        theme,
                    )
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.open_sign_in(&need, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
            _ => {}
        }
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(buttons)
            .into_any_element()
    }

    pub(super) fn upkeep_section(
        &self,
        items: Vec<Upkeep>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = items.len();
        let mut card = layout::card(theme);
        for (index, item) in items.into_iter().enumerate() {
            let key = item.key.clone();
            let page = item.page;
            let local = self.session.clone();
            let row = layout::row(theme, index + 1 == count)
                .child(div().size(px(16.)).flex_none().child(icons::icon(
                    item.icon,
                    px(16.),
                    theme.secondary,
                )))
                .child(layout::row_text(item.name, item.text, theme))
                .child(
                    layout::outline_button(
                        SharedString::from(format!("dashboard-upkeep-{}", item.id)),
                        item.action,
                        theme,
                    )
                    .h(px(26.))
                    .text_size(px(12.5)),
                )
                .child(layout::chevron(theme));
            card = card.child(
                div()
                    .id(SharedString::from(format!(
                        "dashboard-upkeep-row-{}",
                        item.id
                    )))
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let local = local.clone();
                        let key = key.clone();
                        this.pending_open = Some(net::run_owned(
                            cx,
                            async move {
                                match key.as_deref() {
                                    Some(id) => Session::paired(id).await,
                                    None => Ok(local),
                                }
                            },
                            move |this, result, cx| {
                                if let Ok(session) = result {
                                    let event = DashboardEvent::Settings(session, page, None);
                                    this.navigate(event, cx);
                                }
                            },
                        ));
                    }))
                    .child(row),
            );
        }
        super::section("Upkeep", None, theme)
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(event: &str, since: i64, kind: serde_json::Value) -> AttentionRow {
        AttentionRow {
            event_id: event.into(),
            kind: serde_json::from_value(kind).unwrap(),
            bot_id: None,
            project_id: None,
            chat_id: None,
            since,
            seen: false,
        }
    }

    fn need(row: AttentionRow) -> Need {
        Need {
            key: None,
            machine: LOCAL.into(),
            row,
        }
    }

    #[test]
    fn needs_are_newest_first_without_upkeep() {
        let failed = serde_json::json!({
            "kind":"failed_run", "run_id":"r", "title":"Review", "message":"", "settled_at":1
        });
        let secret = serde_json::json!({
            "kind":"secret_expiring", "name":"GitHub", "expires_at":10, "state":"configured"
        });
        let rows = waiting(vec![
            need(row("old", 1, failed.clone())),
            need(row("secret", 5, secret)),
            need(row("new", 9, failed)),
        ]);
        let order: Vec<_> = rows.iter().map(|need| need.row.event_id.as_str()).collect();
        assert_eq!(order, ["new", "old"]);
    }

    #[test]
    fn rows_say_who_where_and_what() {
        let names = Names {
            projects: HashMap::from([("dir".to_owned(), "Kanto".to_owned())]),
            ..Names::default()
        };
        let mut changes = row(
            "changes",
            1,
            serde_json::json!({
                "kind":"changes", "target":{"bot_id":"b", "project_id":"dir"}, "revision":"r",
                "files":1, "added":2, "removed":0
            }),
        );
        changes.project_id = Some("dir".into());
        let said_changes = said(&changes, &names, |_| "09:30".into());
        assert_eq!(said_changes.what, "Changed 1 file in its copy");
        assert_eq!(said_changes.place, "Kanto");
        let confirm = row(
            "confirm",
            100,
            serde_json::json!({
                "kind":"schedule_confirm", "schedule_id":"s", "revision":1,
                "occurrence_id":"o", "title":"Morning brief"
            }),
        );
        let said_confirm = said(&confirm, &names, |_| "09:30".into());
        assert_eq!(said_confirm.who, "Morning brief");
        assert_eq!(said_confirm.what, "Was due at 09:30. Run it now?");
        let ask = row(
            "ask",
            1,
            serde_json::json!({
                "kind":"bot_ask", "ask_id":"a", "run_id":"r", "bot_name":"Forge",
                "action":"Run a command", "command":"npm publish", "scope":"commands"
            }),
        );
        let said_ask = said(&ask, &names, |_| String::new());
        assert_eq!(said_ask.who, "Forge");
        assert_eq!(said_ask.what, "Wants to run");
        assert_eq!(said_ask.code.as_deref(), Some("npm publish"));
        assert!(!said_ask.meanwhile);

        // A project request names the project asked for, not the one the run works in, and the
        // bot waits on it.
        let mut project = row(
            "project",
            1,
            serde_json::json!({
                "kind":"bot_ask", "ask_id":"p", "run_id":"r", "bot_name":"Juno",
                "action":"use this project", "command":null, "scope":"project:dir"
            }),
        );
        project.bot_id = Some("juno".into());
        project.project_id = Some("elsewhere".into());
        let said_project = said(&project, &names, |_| String::new());
        assert_eq!(said_project.who, "Juno");
        assert_eq!(said_project.what, "Wants to use this project");
        assert_eq!(said_project.place, "Kanto");
        assert_eq!(said_project.code, None);
        assert!(!said_project.meanwhile);
    }

    #[test]
    fn upkeep_names_secrets_and_groups_resets_per_account() {
        let now = 1_000_000;
        let secret = row(
            "secret",
            1,
            serde_json::json!({
                "kind":"secret_expiring", "name":"GitHub token",
                "expires_at": now + 3 * 86_400, "state":"configured"
            }),
        );
        let gone = row(
            "gone",
            1,
            serde_json::json!({
                "kind":"secret_expiring", "name":"Old key", "expires_at": now - 5,
                "state":"configured"
            }),
        );
        let reset = |id: &str, at: i64| {
            row(
                id,
                1,
                serde_json::json!({
                    "kind":"reset_expiring", "account_id":"acct", "benefit_id":id, "expires_at":at
                }),
            )
        };
        let (first, second) = (reset("r1", now + 2 * 86_400), reset("r2", now + 5 * 86_400));
        let rows = [
            (None, &secret),
            (None, &gone),
            (None, &first),
            (None, &second),
        ];
        let items = upkeep(&rows, |_, _| Some(("OpenAI".into(), "Work".into())), now);
        let lines: Vec<_> = items
            .iter()
            .map(|item| (item.name.as_str(), item.text.as_str(), item.action))
            .collect();
        assert_eq!(
            lines,
            [
                ("GitHub token", "Expires in 3d", "Renew"),
                ("Old key", "Expired", "Renew"),
                ("2 saved resets", "OpenAI · Work · gone in 2d", "Usage"),
            ]
        );
    }

    #[test]
    fn times_read_short() {
        assert_eq!(ago(100, 130), "now");
        assert_eq!(ago(100, 100 + 4 * 60), "4m");
        assert_eq!(ago(0, 100), "");
        assert_eq!(ahead(100 + 2 * 3600, 100), "in 2h");
        assert_eq!(Act::Retry.word(), "Retrying");
        assert_eq!(Act::Skip.error(), "Couldn't skip the run.");
    }
}
