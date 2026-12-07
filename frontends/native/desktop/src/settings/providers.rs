//! Providers & accounts: the accounts the daemon holds, and the changes the web offers on them.
//! Every read and change goes through the same provider account calls the web makes, and what a
//! row says and does comes from the shared presentation rules.

use super::capture_settings_failures;
use super::layout::{
    add_row, card, chevron, compact_section, note, outline_button, row, row_text, run, search_box,
    switch,
};
use super::modal;
use crate::composer::input::{InputEvent, TextInput};
use crate::theme::{px, Theme};
use crate::{net, session::Session};
#[cfg(test)]
use add_flow::Step;
use add_flow::{AddFlow, Choice};
use futures_util::StreamExt;
use gpui::{
    div, prelude::*, svg, AnyElement, ClickEvent, Context, Div, Entity, Render, Stateful,
    Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::events::{subscribe, tokio_sleeper, Update};
use kanto_client::provider_accounts::OAuthVerificationUrl;
use kanto_client::providers::{self, ProviderAccountsConnection};
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_contracts::providers::accounts::{
    AccountOperationKind, ConnectProviderAccountRequest, OAuthAttemptView, OAuthFlow,
    OAuthStartIntent, OAuthTarget, ProviderAccountView, RefreshProviderAccountRequest,
    UpdateProviderAccountRequest,
};
use kanto_contracts::providers::inventory::{all_providers, find_provider};
use kanto_contracts::providers::metadata::{AuthType, ConnectionMethod};
use kanto_frontend_shared::presentation::connection_methods::{
    find_method, method_kind, provider_connection_label, stored_connection, ConfirmedMethods,
    MethodKind,
};
use kanto_frontend_shared::presentation::provider_accounts as rules;
use std::time::{SystemTime, UNIX_EPOCH};

const SAVE_ERROR: &str = "Couldn't save the account.";
const NAME_SAVE_ERROR: &str = "Couldn't save the name.";
const REFRESH_ERROR: &str = "Couldn't refresh the account.";
const REMOVE_ERROR: &str = "Couldn't remove the account.";
const SIGN_IN_ERROR: &str = "Couldn't sign in to the account.";
const SIGN_IN_UNCONFIRMED: &str = "Couldn't confirm the sign-in.";
const KEY_FAILED: &str = "Couldn't connect.";
const KEY_UNCONFIRMED: &str = "Couldn't confirm the connection.";

/// A browser sign-in the page is running for one provider.
struct SignIn {
    provider: &'static str,
    attempt: String,
    account: Option<String>,
    name: Option<String>,
    phase: SignInPhase,
    submitting_redirect: bool,
}

enum SignInPhase {
    Starting,
    Checking,
    Unconfirmed,
    Browser(OAuthVerificationUrl),
    DeviceCode {
        uri: OAuthVerificationUrl,
        code: String,
    },
    SavingName,
    NameNotSaved {
        account: String,
    },
    Ended,
}

impl SignIn {
    fn can_check(&self) -> bool {
        matches!(
            self.phase,
            SignInPhase::Checking
                | SignInPhase::Unconfirmed
                | SignInPhase::Browser(_)
                | SignInPhase::DeviceCode { .. }
        ) && !self.submitting_redirect
    }
}

/// An API-key connection being entered for one provider.
struct KeyEntry {
    provider: &'static str,
    method: &'static ConnectionMethod,
    region: &'static str,
    submission: Option<KeySubmission>,
    label: Entity<TextInput>,
    key: Entity<TextInput>,
    /// Keeps the form repainting while its fields change.
    _changes: [Subscription; 2],
}

/// The original fields, including any whitespace, until the connection is settled.
struct KeySubmission {
    operation_id: String,
    label: String,
    key: String,
}

enum KeyConnection {
    Connected(Option<ProviderAccountView>),
    Failed,
    Unconfirmed,
}

/// The Providers & accounts page. It reads the accounts when it is made and again after each change.
pub struct ProvidersPage {
    session: Session,
    /// The accounts of every provider; `None` until the first read finishes.
    accounts: Option<Vec<ProviderAccountView>>,
    account_read_failed: bool,
    reload_task: Option<Task<()>>,
    reload_pending: bool,
    account_events: Option<Task<()>>,
    /// The account whose change is in flight.
    busy: Option<String>,
    /// The account whose removal is waiting for its second click.
    confirming: Option<String>,
    /// The "Add connection" dialog, with what it has asked so far; `None` when it is closed.
    adding: Option<AddFlow>,
    pending_provider: Option<&'static str>,
    provider_search: Entity<TextInput>,
    add_name: Entity<TextInput>,
    _provider_search_changes: Subscription,
    /// The Unofficial methods the person has already accepted.
    confirmed: ConfirmedMethods,
    selected: Option<String>,
    sign_in: Option<SignIn>,
    status_read: Option<Task<()>>,
    /// The API-key connection being entered, if any.
    key_entry: Option<KeyEntry>,
    key_busy: bool,
    /// The computer's name from the daemon configuration; `None` until it is read.
    machine_name: Option<String>,
    /// Where a pasted sign-in address goes. It is made when a sign-in starts.
    redirect: Option<Entity<TextInput>>,
    query: Entity<TextInput>,
    _query_changes: Subscription,
    /// Setup's Account step: only the sign-in flow shows, under setup's own tiles.
    flow_only: bool,
    /// Needs you's Sign in on one saved account.
    reconnect: Option<Reconnect>,
}

/// Where Needs you's Sign in stands (see [ProvidersPage::sign_in_account]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Reconnect {
    /// The accounts are still being read; this one signs in once they are.
    Waiting(String),
    Started,
    Failed,
}

impl ProvidersPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.account_events.is_none() {
            self.account_events = Some(self.watch_accounts(cx));
        }
        self.reload(cx);
        self.check_sign_in(cx);
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new(cx, "Search accounts", false, false));
        let query_changes = cx.subscribe(
            &query,
            |_this: &mut Self, _input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    cx.notify();
                }
            },
        );
        let provider_search =
            cx.new(|cx| TextInput::new(cx, "Find a provider", false, false).tab_stop());
        let provider_search_changes = cx.subscribe(
            &provider_search,
            |_this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    cx.notify();
                }
            },
        );
        Self {
            session,
            accounts: None,
            account_read_failed: false,
            reload_task: None,
            reload_pending: false,
            account_events: None,
            busy: None,
            confirming: None,
            adding: None,
            pending_provider: None,
            provider_search,
            add_name: cx.new(|cx| {
                TextInput::new(cx, "", false, false)
                    .faint_placeholder()
                    .tab_stop()
            }),
            _provider_search_changes: provider_search_changes,
            confirmed: ConfirmedMethods::default(),
            selected: None,
            sign_in: None,
            status_read: None,
            key_entry: None,
            key_busy: false,
            machine_name: None,
            redirect: None,
            query,
            _query_changes: query_changes,
            flow_only: false,
            reconnect: None,
        }
    }

    /// Re-read after account changes (including OAuth settlement) or reconnects.
    fn watch_accounts(&self, cx: &mut Context<Self>) -> Task<()> {
        let connection = self.session.connection.clone();
        let (send, mut changes) = tokio::sync::watch::channel(());
        let stream = net::spawn(cx, async move {
            let mut events = subscribe(move || Ok(connection.clone()), tokio_sleeper());
            while let Some(update) = events.next().await {
                if matches!(
                    update,
                    Update::Event(AppEvent::DataChanged {
                        domain: ChangeDomain::All | ChangeDomain::Accounts,
                    })
                ) && send.send(()).is_err()
                {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let _stream = stream;
            while changes.changed().await.is_ok() {
                if this
                    .update(cx, |page, cx| {
                        page.reload(cx);
                        page.check_sign_in(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Keep the last rows for providers whose read fails; replace successful reads.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reload_task.is_some() {
            self.reload_pending = true;
            return;
        }
        let connection = self.session.connection.clone();
        let read = net::spawn(cx, async move {
            let client = &connection;
            let machine = connection.load_configuration().await.ok();
            // Every known provider, then the id the default model names when no provider has it,
            // so that account shows and can be removed instead of vanishing.
            let mut ids: Vec<(String, bool)> = all_providers()
                .into_iter()
                .map(|provider| (provider.id.to_owned(), true))
                .collect();
            let named = machine
                .as_ref()
                .and_then(|machine| machine.default_runtime.as_ref())
                .map(|runtime| runtime.provider_id.clone())
                .filter(|id| !id.is_empty() && find_provider(id).is_none());
            ids.extend(named.map(|id| (id, false)));
            let accounts = futures_util::stream::iter(ids)
                .map(move |(id, known)| async move {
                    let rows = retry_read(|| client.list_provider_accounts(id.clone())).await;
                    (id, known, rows)
                })
                .buffered(8)
                .collect::<Vec<_>>()
                .await;
            (accounts, machine)
        });
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            let (results, machine) = read.await;
            this.update(cx, |page, cx| {
                page.reload_task = None;
                let previous = page.accounts.take().unwrap_or_default();
                let mut accounts = Vec::new();
                page.account_read_failed = false;
                for (provider, known, result) in results {
                    match result {
                        Ok(rows) => accounts.extend(rows),
                        // An id no provider has may simply be refused; that is not a failed read.
                        Err(_) if !known => accounts.extend(
                            previous
                                .iter()
                                .filter(|row| row.provider_id == provider)
                                .cloned(),
                        ),
                        Err(_) => {
                            page.account_read_failed = true;
                            accounts.extend(
                                previous
                                    .iter()
                                    .filter(|row| row.provider_id == provider)
                                    .cloned(),
                            );
                        }
                    }
                }
                page.accounts = Some(accounts);
                if let Some(Reconnect::Waiting(id)) = page.reconnect.clone() {
                    page.sign_in_account(id, cx);
                }
                if let Some(machine) = machine {
                    page.machine_name = machine.machine_name;
                }
                if std::mem::take(&mut page.reload_pending) {
                    page.reload(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Opens Add provider at one provider, and at one of its methods when given, as the setup's
    /// Account step does. An id no provider has opens the plain list.
    pub(crate) fn start_add(
        &mut self,
        provider_id: &str,
        method_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.open_provider_picker(cx);
        let Some(provider) = find_provider(provider_id) else {
            return;
        };
        let id = provider.id;
        self.add_pick(cx, |flow| flow.pick_provider(id));
        if let Some(method) = method_id {
            if let Some(found) = provider.method(method) {
                let method = found.id;
                self.add_pick(cx, |flow| flow.pick_method(method));
            }
        }
    }

    /// Whether any account is signed in, once the accounts are read.
    pub(crate) fn any_signed_in(&self) -> Option<bool> {
        self.accounts.as_ref().map(|accounts| {
            accounts
                .iter()
                .any(|account| account.credential_present && account.enabled)
        })
    }

    /// The signed-in accounts, for the setup's Account step.
    pub(crate) fn signed_in(&self) -> Vec<ProviderAccountView> {
        self.accounts
            .iter()
            .flatten()
            .filter(|account| account.credential_present)
            .cloned()
            .collect()
    }

    /// Whether the Add provider dialog, a key entry or a sign-in is open.
    pub(crate) fn flow_open(&self) -> bool {
        self.adding.is_some() || self.key_entry.is_some() || self.sign_in.is_some()
    }

    /// Setup's Account step shows only the sign-in flow: Add provider at one method, a key entry
    /// and a running sign-in. Its tiles stand in for the toolbar and the account list.
    pub(crate) fn show_flow_only(&mut self) {
        self.flow_only = true;
    }

    /// The provider a browser sign-in is running for, so its setup tile says to finish there.
    pub(crate) fn signing_in(&self) -> Option<&'static str> {
        self.sign_in
            .as_ref()
            .filter(|sign_in| !matches!(sign_in.phase, SignInPhase::Ended))
            .map(|sign_in| sign_in.provider)
    }

    /// Needs you's Sign in: signs a saved account in again with the method it was saved with,
    /// as its Edit / reconnect does, once the accounts are read.
    pub(crate) fn sign_in_account(&mut self, account_id: String, cx: &mut Context<Self>) {
        let Some(accounts) = self.accounts.as_ref() else {
            self.reconnect = Some(Reconnect::Waiting(account_id));
            return;
        };
        let target = accounts
            .iter()
            .find(|account| account.id == account_id)
            .and_then(|account| {
                Some((
                    find_provider(&account.provider_id)?.id,
                    reconnect_method(account)?.id,
                    OAuthTarget {
                        account_id: account.id.clone(),
                        expected_revision: account.revision?,
                    },
                ))
            });
        match target {
            Some((provider, method, target)) => {
                self.reconnect = Some(Reconnect::Started);
                self.start_sign_in(provider, method.to_owned(), Some(target), None, cx);
            }
            None => {
                self.reconnect = Some(Reconnect::Failed);
                crate::toast::show(SIGN_IN_ERROR, cx);
                cx.notify();
            }
        }
    }

    /// How Needs you's Sign in went: none while it runs, then whether the account signed in.
    pub(crate) fn sign_in_outcome(&self) -> Option<bool> {
        match self.reconnect.as_ref()? {
            Reconnect::Waiting(_) => None,
            Reconnect::Failed => Some(false),
            Reconnect::Started => match &self.sign_in {
                None => Some(true),
                Some(sign_in) => matches!(sign_in.phase, SignInPhase::Ended).then_some(false),
            },
        }
    }

    pub(super) fn open_account(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_dialog(cx);
        self.selected = Some(id);
        // The detail also resolves after the account list finishes loading.
        cx.notify();
    }

    fn find_account(&self, id: &str) -> Option<ProviderAccountView> {
        self.accounts
            .as_ref()?
            .iter()
            .find(|account| account.id == id)
            .cloned()
    }

    fn begin_account_action(&mut self, account: &ProviderAccountView) -> bool {
        if self.busy.is_some() {
            return false;
        }
        self.busy = Some(account.id.clone());
        true
    }

    /// Ends an account change; a failed one says so in the toast.
    fn finish_account_action(
        &mut self,
        succeeded: bool,
        failure: impl Into<gpui::SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.busy = None;
        if !succeeded {
            crate::toast::show(failure, cx);
        }
        self.reload(cx);
        cx.notify();
    }

    /// Pauses or resumes an account. The account is read again first, so its revision is current.
    fn toggle(&mut self, account: &ProviderAccountView, cx: &mut Context<Self>) {
        if !self.begin_account_action(account) {
            return;
        }
        let connection = self.session.connection.clone();
        let (provider, id) = (account.provider_id.clone(), account.id.clone());
        let enable = !account.enabled;
        run(
            cx,
            async move {
                if capture_settings_failures() {
                    return Err(SAVE_ERROR.to_owned());
                }
                let rows = retry_read(|| connection.list_provider_accounts(provider.clone()))
                    .await
                    .map_err(|_| SAVE_ERROR.to_owned())?;
                let current = rows
                    .into_iter()
                    .find(|row| row.id == id)
                    .ok_or_else(|| SAVE_ERROR.to_owned())?;
                let revision = current.revision.ok_or_else(|| SAVE_ERROR.to_owned())?;
                connection
                    .update_provider_account(UpdateProviderAccountRequest {
                        region: current.region,
                        method: current.method,
                        operation_id: rules::operation_id(clock_nanos()),
                        expected_revision: revision,
                        id,
                        provider_id: provider,
                        label: current.label,
                        enabled: enable,
                    })
                    .await
                    .map_err(|_| SAVE_ERROR.to_owned())?;
                Ok(())
            },
            move |page, result, cx| {
                page.finish_account_action(result.is_ok(), SAVE_ERROR, cx);
            },
        );
    }

    /// Re-reads one account's usage, as the web's row Refresh does.
    fn refresh_account(&mut self, account: &ProviderAccountView, cx: &mut Context<Self>) {
        if !self.begin_account_action(account) {
            return;
        }
        let Some(revision) = account.revision else {
            self.finish_account_action(false, REFRESH_ERROR, cx);
            return;
        };
        let connection = self.session.connection.clone();
        let request = RefreshProviderAccountRequest {
            provider_id: account.provider_id.clone(),
            account_id: account.id.clone(),
            operation_id: rules::operation_id(clock_nanos()),
            expected_revision: revision,
        };
        run(
            cx,
            async move {
                if capture_settings_failures() {
                    return Err(REFRESH_ERROR.to_owned());
                }
                let operation_id = request.operation_id.clone();
                connection
                    .refresh_provider_account(request)
                    .await
                    .map(|_| ())
                    .map_err(|error| {
                        if providers::refresh_was_rejected(&error) {
                            error.to_string()
                        } else {
                            format!(
                                "Couldn't confirm refresh {operation_id}. Check whether it finished."
                            )
                        }
                    })
            },
            move |page, result, cx| {
                page.finish_account_action(result.is_ok(), result.err().unwrap_or_default(), cx);
            },
        );
    }

    /// Removes an account once its second click confirms it.
    fn remove(&mut self, account: &ProviderAccountView, cx: &mut Context<Self>) {
        if !self.begin_account_action(account) {
            return;
        }
        self.confirming = None;
        let connection = self.session.connection.clone();
        let (provider, id) = (account.provider_id.clone(), account.id.clone());
        run(
            cx,
            async move {
                connection
                    .delete_provider_account(provider, id)
                    .await
                    .map_err(|_| REMOVE_ERROR.to_owned())
            },
            move |page, result, cx| {
                page.finish_account_action(result.is_ok(), REMOVE_ERROR, cx);
            },
        );
    }

    /// Opens the form that connects one provider with a key, by the method chosen.
    fn start_key_entry(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let label = self.add_name.clone();
        let placeholder = match choice.method.auth {
            AuthType::ApiKey { placeholder, .. } if !placeholder.contains("JSON:") => placeholder,
            _ => "••••••••",
        };
        let key = cx.new(|cx| {
            TextInput::new(cx, placeholder, false, true)
                .faint_placeholder()
                .tab_stop()
        });
        let _changes = [
            cx.subscribe(&label, key_field_changed),
            cx.subscribe(&key, key_field_changed),
        ];
        self.key_entry = Some(KeyEntry {
            provider: choice.provider.id,
            method: choice.method,
            region: choice.region,
            submission: None,
            label,
            key,
            _changes,
        });
        cx.notify();
    }

    /// Connects once, or checks the original operation if its result was unclear.
    fn connect_key(&mut self, cx: &mut Context<Self>) {
        if self.key_busy {
            return;
        }
        let Some(entry) = self.key_entry.as_mut() else {
            return;
        };
        let provider = entry.provider;
        let connection = self.session.connection.clone();
        let (operation, request) = if let Some(submission) = &entry.submission {
            (submission.operation_id.clone(), None)
        } else {
            let label = entry.label.read(cx).text().to_owned();
            let key = entry.key.read(cx).text().to_owned();
            let requires_key =
                find_provider(provider).is_some_and(|found| found.requires_credential);
            if !rules::new_connection_ready(label.trim(), &key, requires_key) {
                return;
            }
            let operation = rules::operation_id(clock_nanos());
            let request = ConnectProviderAccountRequest {
                region: entry.region.to_owned(),
                method: entry.method.id.to_owned(),
                operation_id: operation.clone(),
                expected_revision: None,
                id: String::new(),
                provider_id: provider.to_owned(),
                label: label.trim().to_owned(),
                credential: key.clone(),
            };
            entry.submission = Some(KeySubmission {
                operation_id: operation.clone(),
                label,
                key,
            });
            (operation, Some(request))
        };

        self.key_busy = true;
        let work = net::spawn(cx, async move {
            if capture_settings_failures() {
                return KeyConnection::Failed;
            }
            if let Some(request) = request {
                match connection.connect_provider_account(request).await {
                    Ok(account) => return KeyConnection::Connected(Some(account)),
                    Err(error) if error.definitely_rejected() => return KeyConnection::Failed,
                    Err(_) => {}
                }
            }
            let Ok(receipt) = connection
                .provider_account_operation_status(format!("credential-edit:{operation}"))
                .await
            else {
                return KeyConnection::Unconfirmed;
            };
            if receipt.provider_id != provider
                || receipt.kind != AccountOperationKind::CredentialReplacement
                || receipt.account_id.as_ref().is_none_or(String::is_empty)
            {
                return KeyConnection::Unconfirmed;
            }
            match receipt.status.as_str() {
                "failed" => KeyConnection::Failed,
                "connected" => KeyConnection::Connected(None),
                _ => KeyConnection::Unconfirmed,
            }
        });
        let form = entry.key.clone();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |page, cx| page.apply_key_connection(&form, result, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn apply_key_connection(
        &mut self,
        form: &Entity<TextInput>,
        result: KeyConnection,
        cx: &mut Context<Self>,
    ) {
        self.key_busy = false;
        let entry = self.key_entry.as_mut().filter(|entry| &entry.key == form);
        match result {
            KeyConnection::Connected(account) => {
                if let Some(account) = account {
                    let accounts = self.accounts.get_or_insert_with(Vec::new);
                    accounts.retain(|row| row.id != account.id);
                    accounts.push(account);
                }
                if let Some(entry) = entry {
                    let unchanged = entry.submission.take().is_some_and(|submission| {
                        entry.label.read(cx).text() == submission.label.as_str()
                            && entry.key.read(cx).text() == submission.key.as_str()
                    });
                    if unchanged {
                        self.close_dialog(cx);
                    }
                }
                self.reload(cx);
            }
            KeyConnection::Failed => {
                if let Some(entry) = entry {
                    entry.submission = None;
                    crate::toast::show(KEY_FAILED, cx);
                }
            }
            KeyConnection::Unconfirmed => {
                if entry.is_some() {
                    crate::toast::show(KEY_UNCONFIRMED, cx);
                }
            }
        }
        cx.notify();
    }

    /// Starts the browser or device-code sign-in of one connection method.
    fn start_sign_in(
        &mut self,
        provider: &'static str,
        method: String,
        target: Option<OAuthTarget>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let attempt = rules::operation_id(clock_nanos());
        let started = attempt.clone();
        let flow: OAuthFlow = rules::default_oauth_flow(provider, &method);
        self.adding = None;
        self.close_sign_in(cx);
        self.sign_in = Some(SignIn {
            provider,
            attempt: attempt.clone(),
            account: target.as_ref().map(|target| target.account_id.clone()),
            name,
            phase: SignInPhase::Starting,
            submitting_redirect: false,
        });
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            if capture_settings_failures() {
                return Ok(OAuthAttemptView {
                    id: attempt,
                    provider_id: provider.into(),
                    status: "browser_authorization_required".into(),
                    verification_uri: Some("https://claude.ai/capture-sign-in".into()),
                    user_code: None,
                    account_id: target.map(|target| target.account_id),
                    error: None,
                });
            }
            connection
                .start_provider_oauth(OAuthStartIntent {
                    provider_id: provider.to_owned(),
                    method,
                    attempt_id: attempt,
                    flow,
                    target,
                })
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                let Some(sign_in) = page
                    .sign_in
                    .as_mut()
                    .filter(|sign_in| sign_in.attempt == started)
                else {
                    return;
                };
                if matches!(&result, Err(error) if error.definitely_rejected()) {
                    sign_in.phase = SignInPhase::Ended;
                    crate::toast::show(SIGN_IN_ERROR, cx);
                } else {
                    sign_in.phase = SignInPhase::Checking;
                    if result.is_ok() && page.apply_sign_in(result, cx) {
                        page.reload(cx);
                    }
                }
                // A missing reply is not a failed start. Read the original attempt.
                page.check_sign_in(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Reads on a push or when asked, never on a timer.
    fn check_sign_in(&mut self, cx: &mut Context<Self>) {
        if capture_settings_failures() {
            return;
        }
        let Some(sign_in) = self.sign_in.as_ref().filter(|sign_in| sign_in.can_check()) else {
            return;
        };
        let attempt = sign_in.attempt.clone();
        let connection = self.session.connection.clone();
        let read = net::spawn(cx, async move {
            retry_read(|| connection.provider_oauth_status(attempt.clone())).await
        });
        self.status_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |page, cx| {
                if page.apply_sign_in(result, cx) {
                    page.reload(cx);
                }
            })
            .ok();
        }));
    }

    /// Sends the address once, then checks the sign-in separately.
    fn finish_redirect(&mut self, cx: &mut Context<Self>) {
        let Some(sign_in) = self.sign_in.as_mut().filter(|sign_in| {
            matches!(sign_in.phase, SignInPhase::Browser(_)) && sign_in.can_check()
        }) else {
            return;
        };
        let Some(input) = self.redirect.as_ref() else {
            return;
        };
        let address = input.read(cx).text().trim().to_owned();
        if address.is_empty() {
            return;
        }
        if capture_settings_failures() {
            let expired = OAuthAttemptView {
                id: sign_in.attempt.clone(),
                provider_id: sign_in.provider.into(),
                status: "expired".into(),
                verification_uri: None,
                user_code: None,
                account_id: sign_in.account.clone(),
                error: None,
            };
            self.apply_sign_in(Ok(expired), cx);
            return;
        }
        sign_in.submitting_redirect = true;
        self.status_read = None;
        let attempt = sign_in.attempt.clone();
        let submitted = attempt.clone();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .submit_provider_oauth_redirect(attempt, address)
                    .await
                    .map_err(|_| SIGN_IN_ERROR.to_owned())
            },
            move |page, result, cx| {
                if let Some(sign_in) = page
                    .sign_in
                    .as_mut()
                    .filter(|sign_in| sign_in.attempt == submitted)
                {
                    sign_in.submitting_redirect = false;
                    if result.is_err() {
                        crate::toast::show(SIGN_IN_ERROR, cx);
                    }
                    // Even a lost reply may have landed; only re-read, never replay the submit.
                    page.check_sign_in(cx);
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    /// A failed read keeps the attempt and any instructions already shown.
    fn apply_sign_in(
        &mut self,
        result: Result<OAuthAttemptView, ClientError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sign_in) = self.sign_in.as_mut().filter(|sign_in| sign_in.can_check()) else {
            return false;
        };
        let Ok(view) = result else {
            if matches!(sign_in.phase, SignInPhase::Checking) {
                sign_in.phase = SignInPhase::Unconfirmed;
                crate::toast::show(SIGN_IN_UNCONFIRMED, cx);
                cx.notify();
            }
            return false;
        };
        if sign_in.attempt != view.id
            || sign_in.provider != view.provider_id
            || sign_in
                .account
                .as_ref()
                .is_some_and(|account| view.account_id.as_ref() != Some(account))
        {
            return false;
        }
        match view.status.as_str() {
            "connected" => {
                if let (Some(name), Some(account)) = (sign_in.name.clone(), view.account_id) {
                    self.save_sign_in_name(account, name, cx);
                    false
                } else {
                    self.close_sign_in(cx);
                    true
                }
            }
            "browser_authorization_required" | "device_code_required" => {
                let open = matches!(
                    sign_in.phase,
                    SignInPhase::Checking | SignInPhase::Unconfirmed
                );
                sign_in.phase = match (view.status.as_str(), OAuthVerificationUrl::decode(&view)) {
                    ("browser_authorization_required", Ok(uri)) => {
                        if self.redirect.is_none() {
                            self.redirect = Some(cx.new(|cx| {
                                TextInput::new(cx, "Paste the address here", false, false)
                                    .faint_placeholder()
                                    .tab_stop()
                            }));
                        }
                        SignInPhase::Browser(uri)
                    }
                    ("device_code_required", Ok(uri)) => {
                        self.redirect = None;
                        match view.user_code.filter(|code| !code.trim().is_empty()) {
                            Some(code) => SignInPhase::DeviceCode { uri, code },
                            None => SignInPhase::Ended,
                        }
                    }
                    _ => SignInPhase::Ended,
                };
                if matches!(sign_in.phase, SignInPhase::Ended) {
                    crate::toast::show(SIGN_IN_ERROR, cx);
                }
                if open && !capture_settings_failures() {
                    match &sign_in.phase {
                        SignInPhase::Browser(uri) | SignInPhase::DeviceCode { uri, .. } => {
                            cx.open_url(uri.as_str());
                        }
                        _ => {}
                    }
                }
                cx.notify();
                false
            }
            "failed" | "expired" => {
                sign_in.phase = SignInPhase::Ended;
                crate::toast::show(SIGN_IN_ERROR, cx);
                cx.notify();
                false
            }
            _ => false,
        }
    }

    fn save_sign_in_name(&mut self, account: String, name: String, cx: &mut Context<Self>) {
        let Some(sign_in) = self.sign_in.as_mut() else {
            return;
        };
        let provider = sign_in.provider.to_owned();
        let attempt = sign_in.attempt.clone();
        sign_in.phase = SignInPhase::SavingName;
        self.redirect = None;
        let connection = self.session.connection.clone();
        let target = account.clone();
        run(
            cx,
            async move {
                let rows = retry_read(|| connection.list_provider_accounts(provider.clone()))
                    .await
                    .map_err(|_| NAME_SAVE_ERROR.to_owned())?;
                let current = rows
                    .into_iter()
                    .find(|row| row.id == target)
                    .ok_or_else(|| NAME_SAVE_ERROR.to_owned())?;
                if current.label != name {
                    let request = account_name_edit(current, name)
                        .ok_or_else(|| NAME_SAVE_ERROR.to_owned())?;
                    connection
                        .update_provider_account(request)
                        .await
                        .map_err(|_| NAME_SAVE_ERROR.to_owned())?;
                }
                Ok(())
            },
            move |page, result, cx| {
                if let Some(sign_in) = page
                    .sign_in
                    .as_mut()
                    .filter(|sign_in| sign_in.attempt == attempt)
                {
                    if result.is_ok() {
                        page.close_sign_in(cx);
                    } else {
                        sign_in.phase = SignInPhase::NameNotSaved { account };
                        crate::toast::show(NAME_SAVE_ERROR, cx);
                    }
                }
                page.reload(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn close_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in = None;
        self.status_read = None;
        self.redirect = None;
        cx.notify();
    }

    /// The search shows only once there are many accounts or a query is typed, so the page
    /// starts with Accounts as the mock's.
    fn toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Div> {
        let shown = !self.query.read(cx).text().trim().is_empty()
            || self
                .accounts
                .as_ref()
                .is_some_and(|accounts| accounts.len() > 8);
        shown.then(|| search_box(self.query.clone(), theme))
    }

    /// Accounts: a row per account, the empty line when none match, and Add provider last.
    fn account_list(&self, query: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        // Before the first read only Add provider shows.
        let accounts = self.accounts.as_deref().unwrap_or_default();
        let mut list = card(theme);
        if self.accounts.is_some()
            && !accounts.iter().any(|account| matches_query(account, query))
            && !self.account_read_failed
        {
            let empty = if query.is_empty() {
                "No providers yet"
            } else {
                "No matching accounts"
            };
            list = list.child(row(theme, false).child(row_text(empty, "", theme)));
        }
        for (index, account) in accounts.iter().enumerate() {
            if matches_query(account, query) {
                list = list.child(self.account_row(index, account, theme, cx));
            }
        }
        let add = add_row("add-connection", "Add provider", theme)
            .debug_selector(|| "Add provider".into())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if !this.key_busy {
                    this.open_provider_picker(cx);
                }
            }));
        compact_section("Accounts", div(), list.child(add), theme).into_any_element()
    }

    fn account_actions(
        &self,
        index: usize,
        account: &ProviderAccountView,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let busy = self.busy.as_deref() == Some(account.id.as_str());
        let id = account.id.clone();
        let mut actions = div().flex().flex_row().flex_wrap().gap(px(8.));
        // The web's order: Edit / reconnect, Refresh, Pause or Resume, Remove. A sign-in account
        // signs in again with its own stored method, never the company's default.
        if let (Some(provider), Some(method), Some(expected_revision)) = (
            find_provider(&account.provider_id),
            reconnect_method(account),
            account.revision,
        ) {
            let (provider_id, method_id) = (provider.id, method.id);
            let target = OAuthTarget {
                account_id: id.clone(),
                expected_revision,
            };
            actions = actions.child(
                outline_button(("reconnect", index), "Edit / reconnect", theme)
                    .focus_hover()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !busy {
                            this.start_sign_in(
                                provider_id,
                                method_id.to_owned(),
                                Some(target.clone()),
                                None,
                                cx,
                            );
                        }
                    })),
            );
        }
        let refresh_id = id.clone();
        actions = actions.child(
            outline_button(("refresh", index), "Refresh", theme)
                .focus_hover()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let (false, Some(view)) = (busy, this.find_account(&refresh_id)) {
                        this.refresh_account(&view, cx);
                    }
                })),
        );
        let pause_id = id.clone();
        actions = actions.child(
            outline_button(("pause", index), rules::pause_label(account), theme)
                .focus_hover()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let (false, Some(view)) = (busy, this.find_account(&pause_id)) {
                        this.toggle(&view, cx);
                    }
                })),
        );
        let confirming = self.confirming.as_deref() == Some(account.id.as_str());
        let remove_label = if confirming {
            "Confirm remove"
        } else {
            "Remove"
        };
        let remove_id = id.clone();
        actions = actions.child(
            outline_button(("remove", index), remove_label, theme)
                .focus_hover()
                .text_color(theme.danger)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if busy {
                        return;
                    }
                    if confirming {
                        if let Some(view) = this.find_account(&remove_id) {
                            this.remove(&view, cx);
                        }
                    } else {
                        this.confirming = Some(remove_id.clone());
                        cx.notify();
                    }
                })),
        );

        actions
    }

    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selected.is_none() && self.adding.is_none() && self.key_entry.is_none() {
            return false;
        }
        self.close_dialog(cx);
        true
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if self.key_busy {
            return;
        }
        self.selected = None;
        self.adding = None;
        self.key_entry = None;
        self.confirming = None;
        cx.notify();
    }

    fn account_row(
        &self,
        index: usize,
        account: &ProviderAccountView,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = account.id.clone();
        let toggle_id = account.id.clone();
        let busy = self.busy.as_deref() == Some(account.id.as_str());
        // The provider is the title and the account its line, as in the mock.
        let provider = account_title(account);
        row(theme, false)
            .child(
                div()
                    .id(("account-detail", index))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.selected = Some(id.clone());
                        cx.notify();
                    }))
                    .child(logo(&account.provider_id, theme))
                    .child(row_text(provider, account.label.clone(), theme)),
            )
            // The mock's warn chip: an account whose sign-in is gone says so beside its switch;
            // opening it shows "Edit / reconnect".
            .when(!account.credential_present, |row| {
                row.child(super::schedules::chip(
                    "Signed out",
                    Some(theme.accent),
                    theme,
                ))
            })
            .child(
                switch(("account-enabled", index), account.enabled, theme).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        if let (false, Some(view)) = (busy, this.find_account(&toggle_id)) {
                            this.toggle(&view, cx);
                        }
                    },
                )),
            )
            .child(chevron(theme))
    }

    fn sign_in_panel(
        &self,
        sign_in: &SignIn,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut buttons = div().flex().flex_row().flex_wrap().gap(px(14.));
        let (uri, instructions) = match &sign_in.phase {
            SignInPhase::Browser(uri) => (
                Some(uri),
                Some("Finish the sign-in in your browser, then check here.".to_owned()),
            ),
            SignInPhase::DeviceCode { uri, code } => (
                Some(uri),
                Some(format!(
                    "Enter {code} on the sign-in page, then check here."
                )),
            ),
            _ => (None, None),
        };
        if let Some(uri) = uri.cloned() {
            buttons = buttons.child(
                action(("sign-in-page", 0), "Open sign-in page", theme, false).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(uri.as_str())),
                ),
            );
        }
        if sign_in.can_check() {
            buttons = buttons.child(
                action(("check-sign-in", 0), "Check this sign-in", theme, false)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_sign_in(cx))),
            );
        }
        if let SignInPhase::NameNotSaved { account } = &sign_in.phase {
            if let Some(name) = sign_in.name.clone() {
                let account = account.clone();
                buttons = buttons.child(
                    outline_button("save-sign-in-name", "Save", theme)
                        .focus_hover()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.save_sign_in_name(account.clone(), name.clone(), cx);
                        })),
                );
            }
        }
        let mut panel = div()
            .mt(px(8.))
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_1()
            .border_color(theme.line)
            .rounded(px(8.));
        if let Some(instructions) = instructions {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.secondary)
                    .child(instructions),
            );
        }
        panel = panel.child(buttons);
        if let Some(redirect) = self
            .redirect
            .clone()
            .filter(|_| matches!(sign_in.phase, SignInPhase::Browser(_)))
        {
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(theme.line)
                            .rounded(px(6.))
                            .child(redirect),
                    )
                    .when(sign_in.can_check(), |row| {
                        row.child(
                            outline_button(("finish-sign-in", 0_usize), "Finish", theme)
                                .focus_hover()
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.finish_redirect(cx)
                                })),
                        )
                    }),
            );
        }
        panel.child(
            div().flex().justify_end().child(
                outline_button("close-sign-in", "Close", theme)
                    .focus_hover()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_sign_in(cx))),
            ),
        )
    }
}

impl Render for ProvidersPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let query = self.query.read(cx).text().trim().to_lowercase();
        let flow_only = self.flow_only;
        let mut page =
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(self.toolbar(theme, cx).filter(|_| !flow_only))
                .when(self.account_read_failed && !flow_only, |page| {
                    page.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(note("Couldn't load all accounts.", theme))
                            .child(outline_button("retry-accounts", "Retry", theme).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.reload(cx)),
                            )),
                    )
                });
        if let Some(flow) = self.adding.as_ref() {
            let (body, footer) = self.add_panel(flow, theme, cx);
            page = page.child(modal::provider(
                "Add provider",
                body,
                footer,
                theme,
                window,
                cx,
                Self::close_dialog,
            ));
        }
        let selected = self
            .selected
            .as_deref()
            .and_then(|id| self.find_account(id));
        if let Some(sign_in) = self.sign_in.as_ref().filter(|sign_in| {
            sign_in.account.is_none()
                || sign_in.account.as_deref()
                    != selected.as_ref().map(|account| account.id.as_str())
        }) {
            page = page.child(self.sign_in_panel(sign_in, theme, cx));
        }
        if let Some(account) = selected {
            let body = div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(row_text(
                    account.label.clone(),
                    account_detail_line(&account),
                    theme,
                ))
                .children(
                    account
                        .connection_message
                        .as_deref()
                        .map(|message| note(message.to_owned(), theme)),
                )
                .child(self.account_actions(0, &account, theme, cx))
                .children(
                    self.sign_in
                        .as_ref()
                        .filter(|sign_in| sign_in.account.as_deref() == Some(account.id.as_str()))
                        .map(|sign_in| self.sign_in_panel(sign_in, theme, cx)),
                );
            let footer = div().flex().justify_end().child(
                outline_button("account-done", "Done", theme)
                    .focus_hover()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_dialog(cx))),
            );
            page = page.child(modal::render(
                "Account",
                body,
                footer,
                theme,
                window,
                cx,
                Self::close_dialog,
            ));
        }
        if flow_only {
            return page;
        }
        page.child(self.account_list(&query, theme, cx))
    }
}

/// Reads can be repeated once; later changes, reconnects or opening the page re-read the list.
async fn retry_read<T, F>(mut read: impl FnMut() -> F) -> Result<T, ClientError>
where
    F: std::future::Future<Output = Result<T, ClientError>>,
{
    match read().await {
        Err(error) if !error.definitely_rejected() => read().await,
        result => result,
    }
}

/// Editing only the label leaves the saved connection method and region alone.
fn account_name_edit(
    current: ProviderAccountView,
    name: String,
) -> Option<UpdateProviderAccountRequest> {
    Some(UpdateProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        operation_id: rules::operation_id(clock_nanos()),
        expected_revision: current.revision?,
        id: current.id,
        provider_id: current.provider_id,
        label: name,
        enabled: current.enabled,
    })
}

/// Repaints the page when a field of the key form changes, so Connect follows the typing.
fn key_field_changed(
    _this: &mut ProvidersPage,
    _input: Entity<TextInput>,
    event: &InputEvent,
    cx: &mut Context<ProvidersPage>,
) {
    if matches!(event, InputEvent::Changed) {
        cx.notify();
    }
}

/// Whether an account matches the search: its name, or its provider's.
fn matches_query(account: &ProviderAccountView, query: &str) -> bool {
    query.is_empty()
        || account.label.to_lowercase().contains(query)
        || provider_name(&account.provider_id)
            .to_lowercase()
            .contains(query)
}

/// A provider's name: its label, or for an id no provider has, the id in words.
pub(crate) fn provider_name(provider_id: &str) -> String {
    if let Some(provider) = find_provider(provider_id) {
        return provider.label.to_owned();
    }
    let words = provider_id.replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Unknown provider".to_owned(),
    }
}

/// An account row's title: its provider and method, or for a provider that isn't found, the
/// provider's name as best it can be told.
fn account_title(account: &ProviderAccountView) -> String {
    if find_provider(&account.provider_id).is_some() {
        provider_connection_label(&account.provider_id, &account.method, &account.region)
    } else {
        provider_name(&account.provider_id)
    }
}

/// The method an account signs in with again: the one it was saved with, when that is a sign-in.
/// An empty stored method is the company's default. A key account has nothing to sign in to.
fn reconnect_method(account: &ProviderAccountView) -> Option<&'static ConnectionMethod> {
    let (method, _) = stored_connection(account);
    find_method(&account.provider_id, method)
        .filter(|found| method_kind(found) == MethodKind::SignIn)
}

/// Keep action-needed states, but don't announce ordinary connected accounts as Ready.
fn account_detail_line(account: &ProviderAccountView) -> String {
    if account.credential_present && rules::account_status(account) == rules::AccountStatus::Ready {
        let provider =
            provider_connection_label(&account.provider_id, &account.method, &account.region);
        match rules::account_detail(account) {
            Some(detail) => format!("{provider}, {detail}"),
            None => provider,
        }
    } else {
        rules::account_connection_line(account)
    }
}

/// The provider's logo, drawn in the text colour. The icon source serves it under `providers/<id>`.
pub(super) fn logo(provider_id: &str, theme: Theme) -> impl IntoElement {
    // A provider that isn't found has no mark of its own; it gets the plug.
    let path = match find_provider(provider_id) {
        Some(provider) => format!("providers/{}.svg", provider.id),
        None => crate::icons::KIT_PLUG.to_owned(),
    };
    svg()
        .path(path)
        .w(px(20.))
        .h(px(20.))
        .flex_none()
        .text_color(theme.secondary)
}

/// A text action in a row: quiet until hovered, and red for removal.
fn action(id: (&'static str, usize), label: &str, theme: Theme, danger: bool) -> Stateful<Div> {
    let ink = if danger {
        theme.danger
    } else {
        theme.secondary
    };
    let interactive_ink = if danger { theme.danger } else { theme.text };
    div()
        .id(id)
        .tab_index(0)
        .focus(move |style| style.text_color(theme.text))
        .text_size(px(12.))
        .text_color(ink)
        .cursor_pointer()
        .hover(move |style| style.text_color(interactive_ink))
        .active(move |style| style.text_color(interactive_ink).bg(theme.selected))
        .child(label.to_owned())
}

mod add_flow;
#[cfg(test)]
mod tests;

/// The clock the operation ids are made from.
fn clock_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}
