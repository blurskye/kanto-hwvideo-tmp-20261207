//! Signing an account in from outside Settings: Needs you's Sign in dialog and
//! setup's account tiles. A subscription signs in in the browser and is waited
//! on here until it finishes or ends; a key connects at once.
use super::state::AccountDraft;
use super::SettingsOAuthStatus;
use crate::features::connections;
use crate::features::provider_catalog::state::ProviderAccount;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::providers::accounts::{OAuthAttemptView, OAuthStartIntent};
use kanto_frontend_shared::presentation::provider_accounts::blocks_connection;

const START_ERROR: &str = "Couldn't start sign-in.";
const CHANGING: &str = "This account is still changing. Try again in a moment.";

fn waiting(attempt: &OAuthAttemptView) -> bool {
    matches!(
        attempt.status.as_str(),
        "browser_authorization_required" | "device_code_required"
    )
}

/// One connection at a time, and the browser sign-in it waits on.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Connect {
    app: Signal<AppState>,
    scope: ScopeId,
    /// The company and method being connected, while it is.
    busy: Signal<Option<(String, String)>>,
    attempt: Signal<Option<OAuthAttemptView>>,
    draft: Signal<AccountDraft>,
}

/// `on_done` runs once a browser sign-in has finished and the account reads back.
pub(crate) fn use_connect(app: Signal<AppState>, on_done: Callback<()>) -> Connect {
    let busy = use_signal(|| None::<(String, String)>);
    let attempt = use_signal(|| None::<OAuthAttemptView>);
    let draft = use_signal(AccountDraft::default);
    let connect = Connect {
        app,
        scope: dioxus::core::current_scope_id(),
        busy,
        attempt,
        draft,
    };
    // While the browser or the device code is pending, look every two seconds
    // so the sign-in finishes on its own.
    use_future(move || async move {
        let Connect {
            mut busy,
            mut attempt,
            mut draft,
            ..
        } = connect;
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
            let Some(current) = attempt.peek().clone().filter(waiting) else {
                continue;
            };
            let Ok(next) = connections::capture(app)
                .oauth_status(current.id.clone())
                .await
            else {
                continue;
            };
            if attempt.peek().as_ref().map(|a| &a.id) != Some(&current.id) {
                continue;
            }
            if waiting(&next) {
                if next != current {
                    attempt.set(Some(next));
                }
                continue;
            }
            let ended = draft.write().release_ended_oauth(&next);
            attempt.set(None);
            draft.set(AccountDraft::default());
            if ended {
                busy.set(None);
                crate::features::notice::show(
                    app,
                    next.error
                        .unwrap_or_else(|| "The sign-in ended. Start again.".into()),
                );
                continue;
            }
            // Signed in: read the accounts back so every list shows it ready.
            let _ = connections::capture(app)
                .accounts(next.provider_id.clone())
                .await;
            busy.set(None);
            on_done.call(());
        }
    });
    connect
}

impl Connect {
    /// Whether this company and method is connecting now.
    pub(crate) fn connecting(&self, provider: &str, method: &str) -> bool {
        self.busy
            .read()
            .as_ref()
            .is_some_and(|(p, m)| p == provider && m == method)
    }
    pub(crate) fn busy(&self) -> bool {
        self.busy.read().is_some()
    }
    /// The browser sign-in waiting now, with its link or device code.
    pub(crate) fn attempt(&self) -> Option<OAuthAttemptView> {
        self.attempt.read().clone()
    }
    /// Stops waiting. A started sign-in left in the browser just expires.
    pub(crate) fn cancel(self) {
        let Connect {
            mut busy,
            mut attempt,
            mut draft,
            ..
        } = self;
        busy.set(None);
        attempt.set(None);
        draft.set(AccountDraft::default());
    }
    /// Signs in in the browser: `existing` signs that saved account in again,
    /// at the version read now; without it a new account is added.
    pub(crate) fn browser(
        self,
        provider: String,
        method: String,
        existing: Option<ProviderAccount>,
    ) {
        let Connect {
            app,
            scope,
            mut busy,
            mut attempt,
            mut draft,
        } = self;
        if busy.peek().is_some() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        let operation = connections::capture(app);
        busy.set(Some((provider.clone(), method.clone())));
        dioxus::core::Runtime::current().spawn(scope, async move {
            let result: Result<OAuthAttemptView, &'static str> = async {
                // Another change to this account still running blocks a new sign-in.
                let page = operation
                    .pending_account_operations()
                    .await
                    .map_err(|_| START_ERROR)?;
                let account_id = existing.as_ref().map_or("", |a| a.id.as_str());
                if blocks_connection(&page, &provider, account_id) {
                    return Err(CHANGING);
                }
                let mut next = match &existing {
                    Some(account) => {
                        let saved = operation
                            .account_revision(account.provider_id.clone(), account.id.clone())
                            .await
                            .map_err(|_| START_ERROR)?;
                        let mut next = AccountDraft::existing(account);
                        next.source = Some(source.clone());
                        next.revision = saved.revision;
                        next
                    }
                    None => {
                        let mut next = AccountDraft::adding(&provider, source.clone());
                        next.choose_method(&method);
                        next
                    }
                };
                let attempt_id = next.begin_oauth().ok_or(START_ERROR)?;
                let intent = OAuthStartIntent {
                    provider_id: provider.clone(),
                    method: next.oauth_method().to_owned(),
                    attempt_id,
                    flow: next.oauth_flow(),
                    target: next.oauth_target(),
                };
                if let Ok(mut held) = draft.try_write() {
                    *held = next;
                }
                operation.oauth_start(intent).await.map_err(|refusal| {
                    if refusal != ClientError::StaleContext && refusal.definitely_rejected() {
                        START_ERROR
                    } else {
                        "Couldn't confirm that sign-in started."
                    }
                })
            }
            .await;
            // Cancelled meanwhile: nothing waits on it any more.
            if busy.try_peek().map_or(true, |b| b.is_none()) {
                return;
            }
            match result {
                Ok(view) => attempt.set(Some(view)),
                Err(message) => {
                    busy.set(None);
                    draft.set(AccountDraft::default());
                    crate::features::notice::show(app, message);
                }
            }
        });
    }
    /// Connects a new account with a pasted key, named `label`.
    pub(crate) fn key(self, provider: String, method: String, label: String, key: String) {
        let Connect {
            app,
            scope,
            mut busy,
            ..
        } = self;
        let key = key.trim().to_owned();
        if busy.peek().is_some() || key.is_empty() {
            return;
        }
        let source = crate::features::run_view::capture(app);
        let operation = connections::capture(app);
        let mut next = AccountDraft::adding(&provider, source);
        next.choose_method(&method);
        next.label = label;
        next.secret = key;
        next.edited();
        let Some(request) = next.begin_connect() else {
            crate::features::notice::show(app, "Couldn't connect with that key.");
            return;
        };
        busy.set(Some((provider.clone(), method)));
        dioxus::core::Runtime::current().spawn(scope, async move {
            let blocked = match operation.pending_account_operations().await {
                Ok(page) => blocks_connection(&page, &provider, ""),
                Err(_) => true,
            };
            let result = if blocked {
                Err(CHANGING)
            } else {
                operation
                    .connect(request)
                    .await
                    .map(|_| ())
                    .map_err(|refusal| {
                        if refusal.definitely_rejected() {
                            "Couldn't connect with that key."
                        } else {
                            "Couldn't confirm the connection. Check Settings › Providers."
                        }
                    })
            };
            busy.set(None);
            if let Err(message) = result {
                crate::features::notice::show(app, message);
            }
        });
    }
}

/// `service` is the provider's name; `on_done` runs once the account is signed in.
#[component]
pub(crate) fn SignInDialog(
    service: String,
    account_id: String,
    #[props(default)] compact: bool,
    on_close: EventHandler<()>,
    on_done: EventHandler<()>,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let done = use_callback(move |_: ()| on_done.call(()));
    let connect = use_connect(app, done);
    let account = app
        .read()
        .auth
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned();
    let start = move |_: MouseEvent| {
        let Some(account) = account.clone() else {
            crate::features::notice::show(app, START_ERROR);
            return;
        };
        connect.browser(
            account.provider_id.clone(),
            account.method.clone(),
            Some(account),
        );
    };
    let close = move |_| {
        connect.cancel();
        on_close.call(());
    };
    let waiting = connect.attempt();
    let busy = connect.busy();
    let body = if waiting.is_some() {
        format!("Finish signing in to {service} in your browser.")
    } else {
        format!("{service} opens in your browser.")
    };
    rsx! {
        Div { class: "settings-release need-sign-in-dialog", "data-compact": compact,
            crate::features::settings_controls::SettingsModal {
                title: format!("Sign in to {service}"), open: true, compact,
                on_close: close,
                footer: rsx! {
                    Button { class: "settings-release-action", r#type: "button", onclick: move |_| close(()), "Cancel" }
                    Button { class: "settings-release-action settings-primary", r#type: "button", disabled: busy, onclick: start,
                        if busy { "Waiting…" } else { "Continue in browser" } }
                },
                p { class: "need-sign-in", "{body}" }
                if let Some(view) = waiting {
                    SettingsOAuthStatus { attempt: view, on_forwarded: move |_| {} }
                }
            }
        }
    }
}
