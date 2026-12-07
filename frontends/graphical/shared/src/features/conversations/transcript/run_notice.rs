//! Retry countdown and the controls for one stopped chat run.
use crate::{
    features::{
        attention,
        conversations::state::{ChatMessage, MessageRole},
        draft::Edit,
        run_view,
    },
    models::AppState,
    platform::{clock::now_seconds, frame},
    primitives::controls::Button,
};
use dioxus::prelude::*;
use kanto_client::{
    connection::{ClientError, RuntimeConnection},
    providers::ProviderAccountsConnection,
};
use kanto_contracts::{
    conversations::transcript::UsageLimitNotice,
    providers::inventory,
    runs::{RunStop, UsageLimitResume},
};
use kanto_frontend_shared::presentation::{resets::resets_in, runtime_selection::is_ready};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Retry {
    pub(super) deadline: u128,
    pub(super) attempt: u32,
}

impl Retry {
    pub(crate) fn new(attempt: u32, delay_ms: u64) -> Self {
        Self {
            deadline: frame::now() as u128 + u128::from(delay_ms),
            attempt,
        }
    }

    fn label(self, now: u128) -> String {
        let seconds = self.deadline.saturating_sub(now).div_ceil(1000);
        if seconds == 0 {
            "Retrying…".into()
        } else {
            format!("Retrying in {seconds}s…")
        }
    }
}

#[component]
pub(super) fn RetryLabel(retry: Retry) -> Element {
    let mut now = use_signal(|| frame::now() as u128);
    use_future(move || async move {
        loop {
            let remaining = retry.deadline.saturating_sub(frame::now() as u128);
            if remaining == 0 {
                now.set(retry.deadline);
                break;
            }
            let tick = 1 + (remaining - 1) % 1000;
            futures_timer::Delay::new(Duration::from_millis(tick as u64)).await;
            now.set(frame::now() as u128);
        }
    });
    rsx! { span { class: "activity-label", aria_live: "polite", {retry.label(now())} } }
}

/// The line under a message the runtime kept because its account was
/// signed out: "<Provider> is signed out" with Sign in again (Settings ›
/// Providers at that account), or Retry once an account for it can run. Only
/// the chat's last message keeps its button; an older one is a record.
#[component]
pub(super) fn SignedOutNotice(
    app: Signal<AppState>,
    id: usize,
    notice: kanto_contracts::conversations::transcript::SignedOutSend,
) -> Element {
    let sign_in = crate::features::provider_catalog::state::SignIn::from(&notice);
    let state = app.read();
    let chat_id = state.chat.selected_chat as i64;
    let current = state
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::User)
        .is_some_and(|m| m.persisted && m.id == id)
        && state.chat.unsent_retry.is_none()
        && crate::features::chat_sessions::pending_send::pending_message(&state).is_none();
    let ready = crate::features::provider_catalog::state::signed_out(
        &state.auth.accounts,
        &sign_in.provider_id,
    )
    .is_none();
    drop(state);
    let unsent = kanto_contracts::runs::submissions::UnsentMessage {
        chat_id,
        message_id: id as i64,
    };
    let line = sign_in.line();
    let route = sign_in.route();
    rsx! {
        div { class: "run-notice", "data-type": "failed", role: "status",
            span { class: "run-notice-icon",
                svg { view_box: "0 0 24 24", "aria-hidden": "true",
                    circle { cx: "12", cy: "12", r: "10" }
                    path { d: "M12 8v4" }
                    path { d: "M12 16h.01" }
                }
            }
            span { class: "run-notice-body",
                span { class: "run-notice-text", "{line}" }
                if current {
                    if ready {
                        button { r#type: "button", class: "run-notice-action",
                            onclick: move |_| crate::features::conversations::run::retry_unsent(app, unsent),
                            "Retry"
                        }
                    } else {
                        button { r#type: "button", class: "run-notice-action",
                            onclick: move |_| {
                                if let Some(router) = dioxus::router::try_router() {
                                    router.push(route.clone());
                                }
                            },
                            "Sign in again"
                        }
                    }
                }
            }
        }
    }
}

// A received marker can precede its canonical notice.
pub(super) fn is_live_limit(message: &ChatMessage) -> bool {
    !message.persisted
        && matches!(message.role, MessageRole::Error | MessageRole::Assistant)
        && message.content == "Usage limit reached."
}

#[component]
pub(super) fn LimitNotice(
    app: Signal<AppState>,
    chat_id: i64,
    latest: bool,
    #[props(default)] saved: Option<UsageLimitNotice>,
) -> Element {
    let live = try_consume_context::<attention::Live>();
    let popover = crate::routes::use_wide_layout() && cfg!(target_arch = "wasm32");
    let menu_id = format!("limit-accounts-{}", dioxus::core::current_scope_id().0);
    let mut open = use_signal(|| false);
    let mut saving = use_signal(|| false);
    let mut notice = use_signal(|| None::<(Edit, UsageLimitResume)>);
    let mut accounts = use_signal(|| None::<Result<Vec<(String, String)>, ()>>);
    let mut loading_accounts = use_signal(|| false);
    let latest_now = use_memo(use_reactive!(|latest| latest));
    let mut canonical = use_signal(|| (saved.clone(), Edit::default()));
    if canonical.peek().0 != saved {
        canonical.set((saved.clone(), Edit::default()));
    }

    use_resource(use_reactive!(|(chat_id, latest)| {
        let (saved, version) = canonical();
        let saved_run = saved.map(|notice| notice.run_id);
        if let Some(live) = live {
            let _ = (live.runs)();
        }
        let source = run_view::capture(app);
        async move {
            let Some(id) = saved_run.filter(|_| latest && chat_id > 0 && source.chat_id == chat_id)
            else {
                return;
            };
            let result = async {
                source.revalidate().await?;
                let run = source
                    .endpoint()?
                    .inspect_run(&id)
                    .await?
                    .ok_or(ClientError::InvalidResponse)?;
                if run.chat_id != chat_id || run.run_id != id {
                    return Err(ClientError::InvalidResponse);
                }
                run.usage_limit.ok_or(ClientError::InvalidResponse)
            }
            .await;
            if source.file_current()
                && *latest_now.peek()
                && canonical.peek().1 == version
                && !saving()
            {
                if let Ok(state) = result {
                    notice.set(Some((version, state)));
                }
            }
        }
    }));

    let Some(UsageLimitNotice { run_id, state }) = saved else {
        return rsx! {
            div { class: "run-notice limit-notice", "data-type": "limit", role: "status",
                span { class: "run-notice-icon",
                    svg { view_box: "0 0 24 24", "aria-hidden": "true", circle { cx: "12", cy: "12", r: "9" } path { d: "M12 7v5l3 2" } }
                }
                span { class: "run-notice-body", span { class: "run-notice-text", "Usage limit" } }
            }
        };
    };
    let version = canonical.peek().1.clone();
    let state = notice()
        .filter(|(inspected, _)| *inspected == version)
        .map_or(state, |(_, state)| state);
    let RunStop::UsageLimit {
        provider,
        account_label,
        account_id,
        model,
        resets_at,
    } = &state.stop;
    let provider_id = provider.clone();
    let excluded = account_id.clone();
    let provider = inventory::find_provider(provider).map_or(provider.as_str(), |info| info.label);
    // The mock's quiet "Usage limit" line; which account and model sit in its tooltip.
    let details = format!("{provider}, {account_label}, {model}");
    let resumed = state.resumed.as_ref().map(|resumed| {
        match (resumed.trigger, resumed.account_label.as_deref()) {
            (Some(kanto_contracts::runs::ResumeTrigger::AtReset), _) => "Resumed at reset".into(),
            (_, Some(account)) => format!("Resumed on {account}"),
            _ => "Resumed".into(),
        }
    });
    let pending = saving();
    let armed = state.resume_at_reset;
    let actionable = latest && state.resumed.is_none();
    let change = EventHandler::new(move |account: Option<String>| {
        if !actionable || !*latest_now.peek() || *saving.peek() || canonical.peek().1 != version {
            return;
        }
        let source = run_view::capture(app);
        if !source.file_current() || source.chat_id != chat_id {
            return;
        }
        let run_id = run_id.clone();
        let version = version.clone();
        saving.set(true);
        open.set(false);
        spawn(async move {
            let result = async {
                source.revalidate_retained().await?;
                if !source.file_current()
                    || !*latest_now.peek()
                    || canonical.peek().1 != version
                    || notice.peek().as_ref().is_some_and(|(observed, state)| {
                        *observed == version && state.resumed.is_some()
                    })
                {
                    return Err(ClientError::StaleContext);
                }
                let endpoint = source.owner_endpoint()?;
                if let Some(account) = account {
                    endpoint.resume_run(&run_id, &account).await?;
                    // The continuation is already committed; a missed read cannot turn it into a write failure.
                    Ok(endpoint
                        .inspect_run(&run_id)
                        .await
                        .ok()
                        .flatten()
                        .and_then(|run| run.usage_limit))
                } else {
                    endpoint
                        .set_resume_at_reset(&run_id, !armed)
                        .await
                        .map(Some)
                }
            }
            .await;
            saving.set(false);
            if source.file_current() && *latest_now.peek() {
                match result {
                    Ok(Some(saved)) if canonical.peek().1 == version => {
                        notice.set(Some((version, saved)));
                    }
                    Ok(_) => {}
                    Err(ClientError::StaleContext) => {}
                    Err(_) => crate::features::notice::show(app, "Couldn't save."),
                }
            }
        });
    });

    let load_accounts = EventHandler::new(move |retry: bool| {
        if !actionable
            || !*latest_now.peek()
            || *loading_accounts.peek()
            || (!retry && accounts.peek().is_some())
        {
            return;
        }
        loading_accounts.set(true);
        accounts.set(None);
        let source = run_view::capture(app);
        let provider_id = provider_id.clone();
        let excluded = excluded.clone();
        spawn(async move {
            let result = async {
                if !source.file_current() || source.chat_id != chat_id {
                    return Err(ClientError::StaleContext);
                }
                source.revalidate_retained().await?;
                if !source.file_current() || !*latest_now.peek() {
                    return Err(ClientError::StaleContext);
                }
                source
                    .owner_endpoint()?
                    .list_provider_accounts(provider_id)
                    .await
            }
            .await;
            loading_accounts.set(false);
            if source.file_current() && *latest_now.peek() {
                if result
                    .as_ref()
                    .is_err_and(|error| !matches!(error, ClientError::StaleContext))
                {
                    crate::features::notice::show(app, "Couldn't load accounts.");
                }
                accounts.set(Some(
                    result
                        .map(|items| {
                            items
                                .into_iter()
                                .filter(|account| account.id != excluded && is_ready(account))
                                .map(|account| (account.id, account.label))
                                .collect()
                        })
                        .map_err(|_| ()),
                ));
            }
        });
    });
    let choices = rsx! {
        div { class: "limit-choices flex min-w-52 flex-col p-1",
            if let Some(Ok(accounts)) = accounts() {
                if accounts.is_empty() {
                    span { class: "px-2 py-1 text-kanto-muted", "No other account" }
                }
                for (id, label) in accounts {
                    button { key: "{id}", r#type: "button", class: "cursor-pointer rounded px-2 py-1.5 text-left transition-colors duration-150 hover:bg-kanto-hover active:bg-kanto-selected motion-reduce:transition-none",
                        popovertarget: popover.then(|| menu_id.clone()),
                        popovertargetaction: popover.then_some("hide"),
                        onclick: move |_| change.call(Some(id.clone())), "{label}"
                    }
                }
            } else if let Some(Err(())) = accounts() {
                // The failure itself was one toast; this row only offers the retry.
                button { r#type: "button", class: "cursor-pointer rounded px-2 py-1.5 text-left hover:bg-kanto-hover",
                    onclick: move |_| load_accounts.call(true), "Try again"
                }
            } else {
                span { class: "px-2 py-1", crate::components::shared::loading::LoadingMark { label: "Loading accounts" } }
            }
            button { r#type: "button", class: "cursor-pointer border-t border-kanto-border px-2 py-1.5 text-left transition-colors duration-150 hover:bg-kanto-hover active:bg-kanto-selected motion-reduce:transition-none",
                popovertarget: popover.then(|| menu_id.clone()),
                popovertargetaction: popover.then_some("hide"),
                onclick: move |_| {
                    open.set(false);
                    dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection { section: "pools-models".into() });
                },
                "Models"
            }
        }
    };
    // The mock's run-notice action: 24px, hairline, 6px radius.
    const CONTROL: &str = "run-notice-action";
    rsx! {
        div { class: "run-notice limit-notice", "data-type": "limit", role: "status", title: details,
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && open() { event.stop_propagation(); open.set(false); },
            span { class: "run-notice-icon",
                svg { view_box: "0 0 24 24", "aria-hidden": "true",
                    circle { cx: "12", cy: "12", r: "9" }
                    path { d: "M12 7v5l3 2" }
                }
            }
            span { class: "run-notice-body",
                span { class: "run-notice-text", "Usage limit" }
                if let Some(resumed) = resumed {
                    span { class: "run-notice-meta", "{resumed}" }
                } else if actionable {
                    if let Some(reset) = *resets_at {
                        ResetTime { key: "{reset}", reset }
                        if state.can_resume {
                            Button { class: CONTROL, disabled: pending, aria_pressed: armed,
                                onclick: move |_| change.call(None), "Resume at reset"
                            }
                        }
                    }
                    if state.can_resume && popover {
                        // The browser's top layer escapes the transcript's scroll clip and stacking context.
                        button { class: CONTROL, r#type: "button", disabled: pending,
                            popovertarget: menu_id.clone(),
                            onclick: move |_| load_accounts.call(false),
                            "Switch account"
                        }
                        div { id: menu_id, class: "limit-account-popover", "popover": "auto",
                            role: "group", aria_label: "Switch account",
                            {choices}
                        }
                    } else if state.can_resume {
                        Button { class: CONTROL, disabled: pending, aria_expanded: open(),
                            onclick: move |_| {
                                if open() { open.set(false); return; }
                                open.set(true);
                                load_accounts.call(false);
                            },
                            "Switch account"
                        }
                        if open() { {choices} }
                    }
                }
            }
        }
    }
}

#[component]
fn ResetTime(reset: i64) -> Element {
    let mut now = use_signal(now_seconds);
    use_future(move || async move {
        while now() < reset {
            futures_timer::Delay::new(Duration::from_secs(1)).await;
            now.set(now_seconds());
        }
    });
    rsx! { span { class: "run-notice-meta limit-reset-time", {resets_in(reset, now())} } }
}

#[cfg(test)]
#[test]
fn retry_label_counts_down_and_clamps_at_zero() {
    let retry = Retry {
        deadline: 1740,
        attempt: 2,
    };
    assert_eq!(retry.label(600), "Retrying in 2s…");
    assert_eq!(retry.label(1900), "Retrying…");
}
