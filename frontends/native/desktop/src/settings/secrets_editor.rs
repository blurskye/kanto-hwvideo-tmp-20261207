//! One secret's page, opened from Settings › Secrets. The name, login and note save after a pause;
//! where it belongs, when it expires and what it is given to save at once; a new value saves when
//! the field is left. Revoke and Delete sit in the ⋯ menu and ask first.

use super::{
    catalog::Page,
    detail,
    layout::{self, row, row_icon, row_text, SelectMenu},
    modal,
    schedules::{chip, format_time},
    secrets::{field, kind_line, name_taken, with_shell, Kind, Owner, SecretsPage},
};
use crate::{
    avatar,
    composer::input::{InputEvent, TextInput},
    icons, net,
    theme::{px, Theme, TEXT_BASE},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, FocusHandle, Focusable, SharedString,
    Subscription, Task, Window,
};
use kanto_client::secrets::SecretsConnection;
use kanto_contracts::secrets::{
    ChangeSecretRequest, SaveSecretRequest, SecretAuditAction, SecretAuditView, SecretConsumer,
    SecretConsumerKind, SecretDefinition, SecretInput, SecretMetadata, SecretState, SecretView,
};
use kanto_frontend_shared::presentation::{relative_time::relative_time, secrets::ConfiguredUse};
use std::time::Duration;

const AUTOSAVE: Duration = Duration::from_millis(600);
const SAVED_FOR: Duration = Duration::from_millis(1600);
/// Activity rows shown on the page.
const ACTIVITY_ROWS: usize = 8;
const DAY: i64 = 86_400;
/// The expiry choices after Never: in 30 days, 90 days and a year.
const EXPIRES_IN: [(&str, i64); 3] = [
    ("In 30 days", 30 * DAY),
    ("In 90 days", 90 * DAY),
    ("In a year", 365 * DAY),
];
/// An HTTP MCP server's bearer token is the machine's, never a bot's.
const BEARER_SLOT: &str = "BEARER_TOKEN";

/// The two ways a secret leaves use. Both ask first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Removal {
    Revoke,
    Delete,
}

impl Removal {
    fn verb(self) -> &'static str {
        match self {
            Self::Revoke => "Revoke",
            Self::Delete => "Delete",
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Self::Revoke => "Couldn't revoke secret",
            Self::Delete => "Couldn't delete secret",
        }
    }
}

/// How a save ended: the stored secret, or what the daemon holds after a failed one.
enum Saved {
    Landed(SecretView),
    Lost(Option<SecretView>),
}

/// The open secret. `draft` holds the place, expiry and uses; the text fields hold the rest.
pub(super) struct Detail {
    id: String,
    kind: Kind,
    draft: SecretDefinition,
    name: Entity<TextInput>,
    login: Entity<TextInput>,
    note: Entity<TextInput>,
    value: Entity<TextInput>,
    /// The typed value is finished: the field was left or Enter was pressed.
    value_ready: bool,
    problem: Option<&'static str>,
    pause: Option<Task<()>>,
    saved: Option<Task<()>>,
    menu: bool,
    owner_menu: bool,
    expiry_menu: bool,
    confirm: Option<Removal>,
    removing: bool,
    /// The newest activity, and whether it is all of it.
    activity: Vec<SecretAuditView>,
    activity_complete: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// The uses this secret's place can give it to. A bot's secret goes only to MCP servers' slots
/// the bot runs; an HTTP server's bearer token stays the machine's. A namespace's secrets reach
/// only shell commands, through the bots and projects given the namespace.
pub(super) fn offered<'a>(owner: &Owner, uses: &'a [ConfiguredUse]) -> Vec<&'a ConfiguredUse> {
    uses.iter()
        .filter(|choice| match owner {
            Owner::You => choice.permits(None),
            Owner::Project(id) => choice.permits(Some(id)),
            Owner::Space(_) => choice.consumer == SecretConsumer::shell(),
            Owner::Bot(_) => {
                choice.consumer.kind == SecretConsumerKind::McpEnvironment
                    && choice.consumer.slot != BEARER_SLOT
            }
        })
        .collect()
}

/// The saved value's version, once the whole history is known.
pub(super) fn version(activity: &[SecretAuditView]) -> usize {
    activity
        .iter()
        .filter(|entry| {
            matches!(
                entry.action,
                SecretAuditAction::Created | SecretAuditAction::Replaced
            )
        })
        .count()
}

fn value_hint(activity: &[SecretAuditView], complete: bool) -> String {
    let count = version(activity);
    if complete && count > 0 {
        format!("Version {count} · hidden. Type a new one to replace it.")
    } else {
        "Hidden. Type a new one to replace it.".into()
    }
}

/// now, 4m, 2h, 3d, Nov 21.
fn when(at: i64, now: i64) -> String {
    if now - at < 60 {
        "now".into()
    } else {
        relative_time(Some(at), now)
    }
}

fn action_label(entry: &SecretAuditView, uses: &[ConfiguredUse]) -> String {
    match entry.action {
        SecretAuditAction::Created => "Added".into(),
        SecretAuditAction::Replaced => "Value replaced".into(),
        SecretAuditAction::MetadataChanged => "Changed".into(),
        SecretAuditAction::ProjectGranted => "Given to a project".into(),
        SecretAuditAction::ProjectGrantRemoved => "Removed from a project".into(),
        SecretAuditAction::Revoked => "Revoked".into(),
        SecretAuditAction::Deleted => "Deleted".into(),
        SecretAuditAction::Resolved => match &entry.consumer {
            Some(consumer) if *consumer == SecretConsumer::shell() => {
                "Used by a shell command".into()
            }
            Some(consumer) => uses
                .iter()
                .find(|choice| choice.consumer == *consumer)
                .map_or_else(
                    || "Used".into(),
                    |choice| format!("Used by {}", choice.label),
                ),
            None => "Used".into(),
        },
    }
}

/// A use the secret still names that this machine no longer has.
fn gone_label(consumer: &SecretConsumer) -> String {
    let kind = match consumer.kind {
        SecretConsumerKind::ToolEnvironment => "Tool",
        SecretConsumerKind::HookEnvironment => "Hook",
        SecretConsumerKind::ConnectorCredential => "Connector",
        SecretConsumerKind::McpEnvironment => "MCP",
        SecretConsumerKind::ProxyPassword => "Proxy",
    };
    format!("{kind} {} · {}", consumer.id, consumer.slot)
}

fn sorted(mut consumers: Vec<SecretConsumer>) -> Vec<SecretConsumer> {
    consumers.sort();
    consumers
}

/// Whether the daemon holds what a save tried to store, in any order of uses.
fn holds(saved: &SecretDefinition, attempted: &SecretDefinition) -> bool {
    let mut saved = saved.clone();
    saved.consumers = sorted(saved.consumers);
    let mut attempted = attempted.clone();
    attempted.consumers = sorted(attempted.consumers);
    saved == attempted
}

impl SecretsPage {
    pub(super) fn open_secret(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.secrets.iter().find(|secret| secret.reference.id == id) else {
            return;
        };
        let definition = view.definition.clone();
        let (username, note) = match &definition.metadata {
            Some(SecretMetadata::Account { username, note }) => (username.clone(), note.clone()),
            _ => (String::new(), String::new()),
        };
        let kind = Kind::of(definition.metadata.as_ref());
        let text = |cx: &mut Context<Self>, value: &str, placeholder: &str, multiline: bool| {
            let placeholder = placeholder.to_owned();
            cx.new(|cx| {
                let mut input = TextInput::new(cx, placeholder, multiline, false)
                    .faint_placeholder()
                    .tab_stop();
                input.set_text(value, cx);
                input
            })
        };
        let name = text(cx, &definition.name, "SECRET_NAME", false);
        let login = text(cx, &username, "name@example.com", false);
        let note = text(
            cx,
            &note,
            "Where it signs in, how to get past a second step",
            true,
        );
        let value = cx.new(|cx| {
            let input = TextInput::new(cx, "Replace…", kind == Kind::Ssh, true)
                .faint_placeholder()
                .tab_stop();
            if kind == Kind::Ssh {
                input
            } else {
                input.reject_multiline_paste()
            }
        });
        let left = value.focus_handle(cx);
        let mut subscriptions = vec![
            cx.subscribe(&name, |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    page.renamed(cx);
                }
            }),
            cx.on_blur(&left, window, |page, _, cx| page.value_done(cx)),
            cx.subscribe(&value, |page: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Submit) {
                    page.value_done(cx);
                }
            }),
        ];
        for input in [&login, &note] {
            subscriptions.push(cx.subscribe(
                input,
                |page: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Changed) {
                        page.save_later(cx);
                    }
                },
            ));
        }
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Secrets, cx));
        }
        self.detail = Some(Detail {
            id: id.to_owned(),
            kind,
            draft: definition.clone(),
            name,
            login,
            note,
            value,
            value_ready: false,
            problem: None,
            pause: None,
            saved: None,
            menu: false,
            owner_menu: false,
            expiry_menu: false,
            confirm: None,
            removing: false,
            activity: Vec::new(),
            activity_complete: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        });
        let title = definition.name;
        self.trail
            .update(cx, |trail, cx| trail.open(Page::Secrets, title, cx));
        self.load_activity(id.to_owned(), cx);
        cx.notify();
    }

    fn load_activity(&mut self, id: String, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let asked = id.clone();
        net::run(
            cx,
            async move {
                connection
                    .secret_audit(asked, None)
                    .await
                    .map_err(|_| String::new())
            },
            move |page, result, cx| {
                let Some(detail) = page.detail.as_mut().filter(|detail| detail.id == id) else {
                    return;
                };
                // Activity is a side read: a failure leaves the section out.
                if let Ok(history) = result {
                    detail.activity = history.entries;
                    detail.activity_complete = history.next_before.is_none();
                    cx.notify();
                }
            },
        );
    }

    /// After the list is read again: the open secret takes the daemon's copy unless an edit is
    /// waiting, and closes if it is gone.
    pub(super) fn refresh_secret(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let latest = self
            .secrets
            .iter()
            .find(|secret| secret.reference.id == detail.id)
            .cloned();
        match latest {
            None => self.close_secret(cx),
            Some(view) if detail.pause.is_none() && !self.saving => self.adopt(&view, cx),
            Some(_) => {}
        }
    }

    /// Takes the daemon's copy into the open page.
    fn adopt(&mut self, view: &SecretView, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|d| d.id == view.reference.id) else {
            return;
        };
        detail.draft = view.definition.clone();
        detail.kind = Kind::of(view.definition.metadata.as_ref());
        let (username, note) = match &view.definition.metadata {
            Some(SecretMetadata::Account { username, note }) => (username.as_str(), note.as_str()),
            _ => ("", ""),
        };
        for (input, text) in [
            (&detail.name, view.definition.name.as_str()),
            (&detail.login, username),
            (&detail.note, note),
        ] {
            if input.read(cx).text() != text {
                input.update(cx, |input, cx| input.set_text(text, cx));
            }
        }
        detail.problem = None;
        let title = view.definition.name.clone();
        self.trail
            .update(cx, |trail, cx| trail.rename(Page::Secrets, title, cx));
    }

    fn renamed(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else {
            return;
        };
        let name = detail.name.read(cx).text().trim().to_owned();
        if !name.is_empty() {
            self.trail
                .update(cx, |trail, cx| trail.rename(Page::Secrets, name, cx));
        }
        self.save_later(cx);
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.pause = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(AUTOSAVE).await;
            let _ = page.update(cx, |page, cx| page.save_now(cx));
        }));
        // The reason a name is refused shows while typing.
        let problem = self.problem(cx);
        if let Some(detail) = &mut self.detail {
            detail.problem = problem;
        }
        cx.notify();
    }

    fn value_done(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.value.read(cx).text().is_empty() || detail.removing {
            return;
        }
        detail.value_ready = true;
        self.save_now(cx);
    }

    fn problem(&self, cx: &Context<Self>) -> Option<&'static str> {
        let detail = self.detail.as_ref()?;
        let name = detail.name.read(cx).text().trim();
        if name.is_empty() {
            return Some("Give it a name.");
        }
        let owner = Owner::of(&detail.draft);
        name_taken(name, &owner, &self.secrets, Some(&detail.id))
            .then_some("That name is taken there.")
    }

    /// The change to send, or nothing when there is none or the name is refused.
    fn request(&mut self, cx: &mut Context<Self>) -> Option<SaveSecretRequest> {
        let problem = self.problem(cx);
        let detail = self.detail.as_mut()?;
        detail.pause = None;
        detail.problem = problem;
        if problem.is_some() {
            cx.notify();
            return None;
        }
        let saved = self
            .secrets
            .iter()
            .find(|secret| secret.reference.id == detail.id)?;
        let mut definition = detail.draft.clone();
        definition.name = detail.name.read(cx).text().trim().to_owned();
        definition.metadata = Some(match detail.kind {
            Kind::Token => SecretMetadata::Token,
            Kind::Account => SecretMetadata::Account {
                username: detail.login.read(cx).text().trim().to_owned(),
                note: detail.note.read(cx).text().trim().to_owned(),
            },
            Kind::Ssh => SecretMetadata::Ssh,
        });
        definition.consumers = with_shell(definition.consumers, detail.kind, &definition.name);
        let value = detail.value.read(cx).text();
        let replacement =
            (detail.value_ready && !value.is_empty()).then(|| SecretInput::new(value.to_owned()));
        if replacement.is_none() && holds(&saved.definition, &definition) {
            return None;
        }
        Some(SaveSecretRequest {
            id: detail.id.clone(),
            expected_revision: Some(saved.reference.revision),
            definition,
            replacement,
        })
    }

    /// Saves now, or right after the save in flight.
    fn save_now(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request(cx) else {
            return;
        };
        if self.saving {
            self.queued = Some(request);
            return;
        }
        self.send_save(request, cx);
    }

    fn send_save(&mut self, mut request: SaveSecretRequest, cx: &mut Context<Self>) {
        // A queued change goes on top of the save before it.
        if let Some(saved) = self
            .secrets
            .iter()
            .find(|secret| secret.reference.id == request.id)
        {
            request.expected_revision = Some(saved.reference.revision);
        }
        self.saving = true;
        let with_value = request.replacement.is_some();
        let attempted = request.definition.clone();
        let id = request.id.clone();
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                Ok(match connection.save_secret(request).await {
                    Ok(view) => Saved::Landed(view),
                    Err(_) => Saved::Lost(connection.load_secret(id).await.ok().flatten()),
                })
            },
            move |page, result, cx| {
                page.saving = false;
                let saved = match result {
                    Ok(Saved::Landed(view)) => Some(view),
                    // The save landed but its reply did not.
                    Ok(Saved::Lost(Some(view)))
                        if !with_value && holds(&view.definition, &attempted) =>
                    {
                        Some(view)
                    }
                    Ok(Saved::Lost(latest)) => {
                        page.queued = None;
                        if let Some(view) = latest {
                            page.put(view.clone());
                            page.adopt(&view, cx);
                        }
                        crate::toast::show("Couldn't save secret", cx);
                        None
                    }
                    Err(_) => None,
                };
                if let Some(view) = saved {
                    page.landed(view, with_value, cx);
                }
                cx.notify();
            },
        );
    }

    fn landed(&mut self, view: SecretView, with_value: bool, cx: &mut Context<Self>) {
        let id = view.reference.id.clone();
        self.put(view);
        if let Some(detail) = self.detail.as_mut().filter(|detail| detail.id == id) {
            if with_value {
                detail.value_ready = false;
                detail.value.update(cx, |input, cx| input.set_text("", cx));
                self.load_activity(id.clone(), cx);
            }
            self.show_saved(cx);
        }
        if let Some(next) = self.queued.take() {
            self.send_save(next, cx);
        }
    }

    /// Puts the daemon's copy in the list.
    fn put(&mut self, view: SecretView) {
        match self
            .secrets
            .iter_mut()
            .find(|secret| secret.reference.id == view.reference.id)
        {
            Some(secret) => *secret = view,
            None => self.secrets.push(view),
        }
    }

    fn show_saved(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.saved = Some(cx.spawn(async move |page, cx| {
            cx.background_executor().timer(SAVED_FOR).await;
            let _ = page.update(cx, |page, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.saved = None;
                    cx.notify();
                }
            });
        }));
    }

    fn set_owner(&mut self, owner: Owner, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.owner_menu = false;
        if Owner::of(&detail.draft) == owner || detail.draft.owner.bot_id().is_some() {
            cx.notify();
            return;
        }
        // Uses the new place cannot give drop with the move.
        let allowed: Vec<SecretConsumer> = offered(&owner, &self.uses)
            .into_iter()
            .map(|choice| choice.consumer.clone())
            .collect();
        detail.draft.owner = owner.wire();
        detail
            .draft
            .consumers
            .retain(|consumer| allowed.contains(consumer));
        self.save_now(cx);
        cx.notify();
    }

    fn set_expiry(&mut self, at: Option<i64>, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.expiry_menu = false;
        detail.draft.expires_at = at;
        self.save_now(cx);
        cx.notify();
    }

    fn set_use(&mut self, consumer: SecretConsumer, on: bool, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        detail.draft.consumers.retain(|known| *known != consumer);
        if on {
            detail.draft.consumers.push(consumer);
        }
        self.save_now(cx);
        cx.notify();
    }

    fn ask_removal(&mut self, removal: Removal, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            detail.menu = false;
            detail.confirm = Some(removal);
            cx.notify();
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(removal) = detail.confirm.filter(|_| !detail.removing) else {
            return;
        };
        let Some(saved) = self
            .secrets
            .iter()
            .find(|secret| secret.reference.id == detail.id)
        else {
            return;
        };
        detail.removing = true;
        let request = ChangeSecretRequest {
            reference: saved.reference.clone(),
        };
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                match removal {
                    Removal::Revoke => connection.revoke_secret(request).await,
                    Removal::Delete => connection.delete_secret(request).await,
                }
                .map_err(|_| String::new())
            },
            move |page, result, cx| {
                match result {
                    Ok(view) if removal == Removal::Delete => {
                        page.secrets
                            .retain(|secret| secret.reference.id != view.reference.id);
                        page.close_secret(cx);
                    }
                    Ok(view) => {
                        page.put(view);
                        if let Some(detail) = &mut page.detail {
                            detail.removing = false;
                            detail.confirm = None;
                        }
                        let id = page.detail.as_ref().map(|detail| detail.id.clone());
                        if let Some(id) = id {
                            page.load_activity(id, cx);
                        }
                    }
                    Err(_) => {
                        if let Some(detail) = &mut page.detail {
                            detail.removing = false;
                        }
                        crate::toast::show(removal.failure(), cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn cancel_removal(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail.as_mut().filter(|detail| !detail.removing) {
            detail.confirm = None;
            cx.notify();
        }
    }

    /// Leaving the page saves what was typed first.
    pub(super) fn leave_secret(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            if !detail.value.read(cx).text().is_empty() {
                detail.value_ready = true;
            }
        }
        self.save_now(cx);
        self.close_secret(cx);
    }

    fn close_secret(&mut self, cx: &mut Context<Self>) {
        if self.detail.take().is_some() {
            self.trail
                .update(cx, |trail, cx| trail.close(Page::Secrets, cx));
        }
        cx.notify();
    }

    /// Escape closes the secret's menu or question first.
    pub(super) fn dismiss_secret_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(detail) = &mut self.detail else {
            return false;
        };
        if detail.confirm.is_some() {
            if !detail.removing {
                detail.confirm = None;
            }
        } else if detail.menu || detail.owner_menu || detail.expiry_menu {
            detail.menu = false;
            detail.owner_menu = false;
            detail.expiry_menu = false;
        } else {
            return false;
        }
        cx.notify();
        true
    }

    pub(super) fn secret_page(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(detail) = &self.detail else {
            return div().into_any_element();
        };
        let Some(saved) = self
            .secrets
            .iter()
            .find(|secret| secret.reference.id == detail.id)
        else {
            return div().into_any_element();
        };
        let owner = Owner::of(&detail.draft);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(self.secret_hero(detail, saved, &owner, theme, window, cx))
            .child(self.value_section(detail, theme))
            .child(self.where_card(detail, &owner, theme, cx))
            .children(self.used_by_card(&detail.id, &detail.draft, theme))
            .children(self.give_to_card(detail, &owner, theme, cx))
            .children(self.activity_card(detail, theme));
        let page = detail::view(body, None, theme)
            .id("secret-detail")
            .track_focus(&detail.focus);
        let dialog = detail
            .confirm
            .map(|removal| self.removal_dialog(detail, removal, theme, window, cx));
        div()
            .size_full()
            .child(page)
            .children(dialog)
            .into_any_element()
    }

    fn secret_hero(
        &self,
        detail: &Detail,
        saved: &SecretView,
        owner: &Owner,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lead = div()
            .size(px(40.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .bg(theme.raised)
            .child(icons::icon(detail.kind.icon(), px(20.), theme.secondary));
        let focused = detail.name.focus_handle(cx).is_focused(window);
        let line = kind_line(detail.kind, detail.login.read(cx).text().trim());
        let name = div()
            .flex()
            .flex_col()
            .child(detail::hero_name(detail.name.clone(), focused, theme))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(theme.muted)
                    .child(format!("{line} · {}", self.place(owner))),
            );
        let mut end = Vec::new();
        if detail.saved.is_some() {
            end.push(detail::saved_tick(theme).into_any_element());
        }
        let state = match saved.state {
            SecretState::Revoked => Some(chip("Revoked", Some(theme.danger), theme)),
            SecretState::Expired => Some(chip("Expired", Some(theme.danger), theme)),
            SecretState::Unavailable => Some(chip("Missing", None, theme)),
            SecretState::Configured => None,
        };
        end.extend(state.map(|state| state.into_any_element()));
        end.push(self.secret_menu(detail, saved.state, theme, cx));
        detail::hero(Some(lead.into_any_element()), name, end)
    }

    fn secret_menu(
        &self,
        detail: &Detail,
        state: SecretState,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let more = layout::icon_button("secret-menu", icons::MORE, "", theme)
            .border_color(gpui::transparent_black())
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = !detail.menu;
                    cx.notify();
                }
            }));
        let menu = detail.menu.then(|| {
            let revoke = (state != SecretState::Revoked).then(|| {
                crate::dropdown::row("secret-revoke", theme)
                    .child(icons::icon(icons::KIT_X, px(14.), theme.secondary))
                    .child(crate::dropdown::label("Revoke", None, theme))
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                        page.ask_removal(Removal::Revoke, cx)
                    }))
            });
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .children(revoke)
                .child(
                    crate::dropdown::row("secret-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label("Delete secret", None, theme))
                        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                            page.ask_removal(Removal::Delete, cx)
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            more,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.menu = false;
                    cx.notify();
                }
            }),
        )
        .into_any_element()
    }

    fn value_section(&self, detail: &Detail, theme: Theme) -> impl IntoElement {
        let problem = detail.problem.map(str::to_owned);
        let mut fields = div().flex().flex_col().gap(px(14.));
        if detail.kind == Kind::Account {
            fields = fields.child(field(
                "Login",
                layout::input_box(detail.login.clone(), theme),
                None,
                theme,
            ));
        }
        let value = if detail.kind == Kind::Ssh {
            layout::tall_box(detail.value.clone(), theme)
        } else {
            layout::input_box(detail.value.clone(), theme)
        };
        fields = fields.child(field(
            detail.kind.value_label(),
            value,
            Some(value_hint(&detail.activity, detail.activity_complete)),
            theme,
        ));
        if detail.kind == Kind::Account {
            fields = fields.child(field(
                "Note",
                layout::tall_box(detail.note.clone(), theme),
                None,
                theme,
            ));
        }
        fields.children(problem.map(|problem| layout::alert(problem, theme)))
    }

    fn where_card(
        &self,
        detail: &Detail,
        owner: &Owner,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let owners: Vec<Owner> = match owner {
            Owner::Bot(_) => vec![owner.clone()],
            _ => std::iter::once(Owner::You)
                .chain(
                    self.spaces
                        .iter()
                        .map(|space| Owner::Space(space.id.clone())),
                )
                .chain(
                    self.projects
                        .iter()
                        .map(|project| Owner::Project(project.id.clone())),
                )
                .collect(),
        };
        let labels: Vec<SharedString> = owners
            .iter()
            .map(|owner| self.place(owner).into())
            .collect();
        let selected = owners.iter().position(|known| known == owner);
        let place = layout::select_with_hint(
            "secret-owner",
            layout::CONTROL,
            &labels,
            selected,
            detail.owner_menu,
            matches!(owner, Owner::Bot(_)) || detail.removing,
            "",
            None,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.owner_menu = open;
                    detail.expiry_menu = false;
                    cx.notify();
                }
            },
            move |page, index, cx| {
                if let Some(owner) = owners.get(index) {
                    page.set_owner(owner.clone(), cx);
                }
            },
        );
        let now = chrono::Utc::now().timestamp();
        let mut expiries: Vec<(SharedString, Option<i64>)> = vec![("Never".into(), None)];
        if let Some(at) = detail.draft.expires_at {
            expiries.push((format_time(at).into(), Some(at)));
        }
        expiries.extend(
            EXPIRES_IN
                .iter()
                .map(|(label, after)| ((*label).into(), Some(now + after))),
        );
        let expiry_labels: Vec<SharedString> =
            expiries.iter().map(|(label, _)| label.clone()).collect();
        let chosen = usize::from(detail.draft.expires_at.is_some());
        let expires = layout::select_with_hint(
            "secret-expires",
            layout::CONTROL,
            &expiry_labels,
            Some(chosen),
            detail.expiry_menu,
            detail.removing,
            "",
            None,
            SelectMenu::Floating,
            theme,
            cx,
            |page, open, cx| {
                if let Some(detail) = &mut page.detail {
                    detail.expiry_menu = open;
                    detail.owner_menu = false;
                    cx.notify();
                }
            },
            move |page, index, cx| {
                if let Some((_, at)) = expiries.get(index) {
                    page.set_expiry(*at, cx);
                }
            },
        );
        layout::group(
            "Where",
            layout::card(theme)
                .child(
                    row(theme, false)
                        .child(row_icon(icons::KIT_FOLDER, theme))
                        .child(row_text("Belongs to", "", theme))
                        .child(place),
                )
                .child(
                    row(theme, true)
                        .child(row_icon(icons::SB_CALENDAR, theme))
                        .child(row_text("Expires", "", theme))
                        .child(expires),
                ),
        )
    }

    /// The bots that read this secret. Their grants decide it, so the list only shows them.
    fn used_by_card(
        &self,
        id: &str,
        definition: &SecretDefinition,
        theme: Theme,
    ) -> Option<AnyElement> {
        let users = self.users(id, definition);
        if users.is_empty() {
            return None;
        }
        let count = users.len();
        let mut rows = layout::card(theme);
        for (index, bot) in users.into_iter().enumerate() {
            rows = rows.child(
                row(theme, index + 1 == count)
                    .gap(px(10.))
                    .child(avatar::avatar(
                        SharedString::from(format!("secret-user-{}", bot.id)),
                        avatar::Look::of(bot),
                        20.,
                        theme,
                    ))
                    .child(row_text(bot.name.clone(), "", theme)),
            );
        }
        Some(layout::group("Used by", rows).into_any_element())
    }

    fn give_to_card(
        &self,
        detail: &Detail,
        owner: &Owner,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let choices = offered(owner, &self.uses);
        let shell = SecretConsumer::shell();
        let gone: Vec<&SecretConsumer> = detail
            .draft
            .consumers
            .iter()
            .filter(|consumer| {
                **consumer != shell && !choices.iter().any(|choice| choice.consumer == **consumer)
            })
            .collect();
        let count = choices.len() + gone.len();
        if count == 0 {
            return None;
        }
        let mut rows = layout::card(theme);
        for (index, choice) in choices.iter().enumerate() {
            let on = detail.draft.consumers.contains(&choice.consumer);
            let consumer = choice.consumer.clone();
            rows = rows.child(
                row(theme, index + 1 == count)
                    .child(row_icon(icons::KIT_PLUG, theme))
                    .child(row_text(choice.label.clone(), "", theme))
                    .child(
                        layout::switch(("secret-use", index), on, theme)
                            .when(detail.removing, |switch| {
                                switch.cursor_default().opacity(0.5)
                            })
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_use(consumer.clone(), !on, cx)
                            })),
                    ),
            );
        }
        for (index, consumer) in gone.into_iter().enumerate() {
            let last = choices.len() + index + 1 == count;
            let removed = consumer.clone();
            rows = rows.child(
                row(theme, last)
                    .child(row_icon(icons::KIT_PLUG, theme))
                    .child(row_text(gone_label(consumer), "Not available", theme))
                    .child(
                        layout::icon_button(("secret-gone", index), icons::KIT_X, "", theme)
                            .border_color(gpui::transparent_black())
                            .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                page.set_use(removed.clone(), false, cx)
                            })),
                    ),
            );
        }
        Some(layout::group("Give to", rows).into_any_element())
    }

    fn activity_card(&self, detail: &Detail, theme: Theme) -> Option<AnyElement> {
        if detail.activity.is_empty() {
            return None;
        }
        let now = chrono::Utc::now().timestamp();
        let shown = detail.activity.len().min(ACTIVITY_ROWS);
        let mut rows = layout::card(theme);
        for (index, entry) in detail.activity.iter().take(shown).enumerate() {
            rows = rows.child(
                row(theme, index + 1 == shown)
                    .child(row_icon(icons::KIT_ACTIVITY, theme))
                    .child(row_text(
                        action_label(entry, &self.uses),
                        when(entry.at, now),
                        theme,
                    )),
            );
        }
        Some(layout::group("Activity", rows).into_any_element())
    }

    fn removal_dialog(
        &self,
        detail: &Detail,
        removal: Removal,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = detail.name.read(cx).text().trim().to_owned();
        let body = div().flex().flex_col().gap(px(8.)).child(
            layout::note(format!("{name} stops being used right away."), theme)
                .text_size(px(TEXT_BASE)),
        );
        let buttons = layout::footer()
            .child(
                layout::ghost_button("secret-remove-cancel", "Cancel", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_removal(cx))),
            )
            .child(
                layout::danger_button("secret-remove-confirm", removal.verb(), theme)
                    .when(detail.removing, |button| {
                        button.cursor_default().opacity(0.5)
                    })
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.remove(cx))),
            );
        modal::render(
            &format!("{} {name}?", removal.verb()),
            body,
            buttons,
            theme,
            window,
            cx,
            Self::cancel_removal,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::secrets::SecretRef;

    fn entry(action: SecretAuditAction) -> SecretAuditView {
        SecretAuditView {
            sequence: 1,
            reference: SecretRef {
                id: "a".into(),
                revision: 1,
            },
            action,
            consumer: None,
            at: 0,
        }
    }

    fn choice(kind: SecretConsumerKind, slot: &str) -> SecretConsumer {
        SecretConsumer {
            kind,
            id: "server".into(),
            slot: slot.into(),
        }
    }

    #[test]
    fn the_value_hint_counts_versions_only_from_the_whole_history() {
        let history = [
            entry(SecretAuditAction::Created),
            entry(SecretAuditAction::Resolved),
            entry(SecretAuditAction::Replaced),
        ];
        assert_eq!(
            value_hint(&history, true),
            "Version 2 · hidden. Type a new one to replace it."
        );
        assert_eq!(
            value_hint(&history, false),
            "Hidden. Type a new one to replace it."
        );
        assert_eq!(when(1_000, 1_030), "now");
    }

    #[test]
    fn a_bot_secret_goes_to_mcp_slots_only() {
        let uses = [kanto_frontend_shared::presentation::secrets::shell_use()];
        assert_eq!(offered(&Owner::You, &uses).len(), 1);
        assert_eq!(offered(&Owner::Project("site".into()), &uses).len(), 1);
        assert!(offered(&Owner::Bot("bot".into()), &uses).is_empty());
        let mcp = choice(SecretConsumerKind::McpEnvironment, "API_KEY");
        assert_eq!(gone_label(&mcp), "MCP server · API_KEY");
    }

    #[test]
    fn a_save_that_lost_its_reply_counts_when_the_daemon_holds_it() {
        let one = choice(SecretConsumerKind::McpEnvironment, "A");
        let two = choice(SecretConsumerKind::HookEnvironment, "B");
        let saved = SecretDefinition {
            name: "TOKEN".into(),
            metadata: Some(SecretMetadata::Token),
            owner: kanto_contracts::secrets::SecretOwner::You,
            consumers: vec![one.clone(), two.clone()],
            expires_at: None,
        };
        let mut attempted = saved.clone();
        attempted.consumers = vec![two, one];
        assert!(holds(&saved, &attempted));
        attempted.name = "OTHER".into();
        assert!(!holds(&saved, &attempted));
    }
}
