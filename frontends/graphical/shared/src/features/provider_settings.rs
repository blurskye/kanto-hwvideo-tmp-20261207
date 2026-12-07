//! Provider account settings: rows, usage summaries and OAuth status.
mod accounts;
mod desktop;
mod sign_in;
mod state;
use crate::features::provider_catalog::state::ProviderAccount;
use crate::features::provider_catalog::state::ProviderAccountStatus;
use crate::models::AppState;
use crate::primitives::controls::{Anchor, Button, Div, Input, Section};
pub(crate) use accounts::ProvidersAccountsPanel;
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, providers::ProviderAccountsConnection};
use kanto_contracts::providers::accounts::{OAuthAttemptView, UpdateProviderAccountRequest};
pub(crate) use sign_in::{use_connect, Connect, SignInDialog};
pub(crate) use state::Refreshes;
use state::RetainedRefresh;

const REFRESH_ERROR: &str = "Couldn't refresh the models.";

#[component]
pub(crate) fn ProviderUsageSummary(
    usage: kanto_contracts::providers::usage::ProviderUsageView,
) -> Element {
    let quota = match &usage.usage.subscription_quota {
        kanto_contracts::providers::quota::Status::Available(snapshot) => Some(snapshot.clone()),
        kanto_contracts::providers::quota::Status::Unavailable => None,
    };
    let payg = match &usage.usage.payg {
        kanto_contracts::providers::payg::Status::Available(snapshot) => Some(snapshot.clone()),
        kanto_contracts::providers::payg::Status::Unavailable => None,
    };
    if quota.is_none() && payg.is_none() {
        return rsx! {};
    }

    rsx! {
        Div { class: "provider-usage-sections my-5 grid grid-cols-2 gap-3 max-[760px]:grid-cols-1",
            if let Some(snapshot) = quota {
                Section { class: "provider-usage-card subscription-usage-card min-w-0 rounded-xl border border-kanto-border border-t-2 border-t-kanto-accent bg-kanto-content p-4",
                    Div { class: "provider-usage-heading flex items-start justify-between [gap:12px] [&_small]:[color:var(--text-muted)] [&_small]:[font-size:10px] [&_small]:[font-weight:700] [&_small]:[letter-spacing:0.11em] [&_h2]:[margin:3px_0_0] [&_h2]:[font-size:16px]",
                        Div {
                            small { "SUBSCRIPTION" }
                            h2 { "Plan allowance" }
                        }
                        if let Some(plan) = snapshot.plan { span { class: "usage-plan-pill rounded-md border border-kanto-accent/40 bg-kanto-selected px-2 py-1 text-[11px] text-kanto-primary", "{plan}" } }
                    }
                    Div { class: "provider-window-list grid [gap:14px] [margin-top:16px]",
                        for window in snapshot.windows {
                            Div { key: "{window.label}", class: "provider-window-row grid [gap:7px]",
                                Div { class: "provider-window-copy flex items-start justify-between [gap:12px] [&_span]:[color:var(--text-muted)] [&_span]:[font-size:11px] [&_strong]:[color:var(--text-primary)] [&_strong]:[font-size:12px] [&_strong]:[font-weight:600]",
                                    span { "{window.label}" }
                                    strong { "{format_quota_window(&window)}" }
                                }
                                if let Some(percent) = window.used_percent {
                                    Div { class: "provider-usage-track block h-1 overflow-hidden rounded-full bg-kanto-switch [&_span]:block [&_span]:h-full [&_span]:rounded-[inherit] [&_span]:bg-kanto-accent", aria_label: "{window.label} usage {percent:.0}%",
                                        span { style: "width: {percent.clamp(0.0, 100.0):.2}%" }
                                    }
                                }
                                if let Some(reset) = window.reset_at {
                                    small { class: "provider-reset [color:var(--text-muted)] [font-size:11px]", "Resets {format_reset(&reset)}" }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(snapshot) = payg {
                Section { class: "provider-usage-card payg-usage-card min-w-0 rounded-xl border border-kanto-border border-t-2 border-t-kanto-success bg-kanto-content p-4",
                    Div { class: "provider-usage-heading flex items-start justify-between [gap:12px] [&_small]:[color:var(--text-muted)] [&_small]:[font-size:10px] [&_small]:[font-weight:700] [&_small]:[letter-spacing:0.11em] [&_h2]:[margin:3px_0_0] [&_h2]:[font-size:16px]",
                        Div {
                            small { "PAY AS YOU GO" }
                            h2 { "Billing" }
                        }
                    }
                    Div { class: "payg-metric-grid grid [grid-template-columns:repeat(2,_minmax(0,_1fr))] [gap:10px] [margin-top:16px] max-[760px]:[grid-template-columns:1fr]",
                        for balance in snapshot.balances {
                            Div { key: "{balance.label}", class: "payg-metric grid gap-1 rounded-lg border border-kanto-border bg-kanto-raised p-3 [&_small]:text-[10px] [&_small]:font-bold [&_small]:tracking-[0.11em] [&_small]:text-kanto-muted [&_span]:text-[11px] [&_span]:text-kanto-muted [&_strong]:text-base [&_strong]:text-kanto-success",
                                small { "{balance.label}" }
                                strong { "{format_money(balance.available, &balance.currency)}" }
                                if let Some(cash) = balance.cash { span { "Cash {format_money(cash, &balance.currency)}" } }
                                if let Some(granted) = balance.granted { span { "Granted {format_money(granted, &balance.currency)}" } }
                            }
                        }
                        for budget in snapshot.budgets {
                            Div { key: "{budget.label}", class: "payg-metric payg-budget grid gap-1 rounded-lg border border-kanto-border bg-kanto-raised p-3 [&_small]:text-[10px] [&_small]:font-bold [&_small]:tracking-[0.11em] [&_small]:text-kanto-muted [&_span]:text-[11px] [&_span]:text-kanto-muted [&_strong]:text-base [&_strong]:text-kanto-success",
                                small { "{budget.label}" }
                                strong { "{format_money(budget.remaining, &budget.currency)} left" }
                                span { "{format_money(budget.used, &budget.currency)} used of {format_money(budget.limit, &budget.currency)}" }
                            }
                        }
                        for spend in snapshot.spend {
                            Div { key: "{spend.label}", class: "payg-metric grid gap-1 rounded-lg border border-kanto-border bg-kanto-raised p-3 [&_small]:text-[10px] [&_small]:font-bold [&_small]:tracking-[0.11em] [&_small]:text-kanto-muted [&_span]:text-[11px] [&_span]:text-kanto-muted [&_strong]:text-base [&_strong]:text-kanto-success",
                                small { "{spend.label}" }
                                strong { "{format_money(spend.amount, &spend.currency)} used" }
                            }
                        }
                    }
                }
            }
        }
    }
}
pub(crate) fn format_quota_window(window: &kanto_contracts::providers::quota::Window) -> String {
    if let Some(percent) = window.used_percent {
        return format!("{percent:.0}% used");
    }
    match (window.used, window.limit, window.remaining) {
        (Some(used), Some(limit), Some(remaining)) => {
            format!("{used:.0} used · {remaining:.0} left of {limit:.0}")
        }
        (_, _, Some(remaining)) => format!("{remaining:.0} left"),
        (Some(used), Some(limit), _) => format!("{used:.0} used of {limit:.0}"),
        _ => "Usage not reported".to_owned(),
    }
}
pub(crate) fn format_reset(reset: &str) -> String {
    reset.replace('T', " ").trim_end_matches('Z').to_owned()
}
pub(crate) fn format_money(amount: f64, currency: &str) -> String {
    let symbol = match currency {
        "USD" => "$",
        "CNY" => "¥",
        "EUR" => "€",
        _ => "",
    };
    if symbol.is_empty() {
        format!("{amount:.2} {currency}")
    } else {
        format!("{symbol}{amount:.2}")
    }
}
enum ProviderAction {
    SignIn,
    Claim,
    Remove,
}

impl ProviderAction {
    fn failure(self, error: ClientError) -> Option<String> {
        if error == ClientError::StaleContext {
            return None;
        }
        Some(
            match self {
                Self::SignIn => "Couldn't sign in.",
                Self::Claim => "Couldn't add the account.",
                Self::Remove => "Couldn't remove the connection.",
            }
            .into(),
        )
    }
}

#[component]
pub(crate) fn SettingsOAuthStatus(
    attempt: OAuthAttemptView,
    on_forwarded: EventHandler<()>,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let origin = use_signal(|| crate::features::run_view::capture(app));
    let mut redirect_url = use_signal(String::new);
    let mut forwarding = use_signal(|| false);
    let mut submitted_attempt = use_signal(|| Option::<String>::None);
    let mut edit = use_signal(crate::features::draft::Activity::default);
    let id = attempt.id.clone();
    let mut forward = move || {
        if !origin.read().current()
            || forwarding()
            || edit().composing
            || submitted_attempt().as_deref() == Some(id.as_str())
        {
            return;
        }
        let value = redirect_url();
        if value.is_empty() {
            return;
        }
        let submitted = edit().edit;
        submitted_attempt.set(Some(id.clone()));
        forwarding.set(true);
        let request = crate::features::connections::capture(app).oauth_redirect(id.clone(), value);
        spawn(async move {
            let result = request.await;
            if result
                .as_ref()
                .err()
                .is_some_and(kanto_client::connection::ClientError::definitely_rejected)
            {
                submitted_attempt.set(None);
            }
            if edit.try_peek().is_ok_and(|edit| edit.accepts(&submitted)) {
                match result {
                    Ok(()) => {
                        redirect_url.set(String::new());
                        on_forwarded.call(());
                    }
                    Err(error) => {
                        if let Some(message) = ProviderAction::SignIn.failure(error) {
                            crate::features::notice::show(app, message);
                        }
                    }
                }
            }
            if let Ok(mut busy) = forwarding.try_write() {
                *busy = false;
            }
        });
    };
    let mut forward_key = forward.clone();
    let verification_uri = attempt.verification_uri;
    let code = attempt.user_code.clone().unwrap_or_default();
    let browser_flow = attempt.status == "browser_authorization_required";
    rsx! {
        Div { class: "mt-3 border-y border-kanto-border py-3",
            if browser_flow {
                Div { class: "grid gap-3",
                    Div { class: "flex items-center justify-between gap-4",
                        Div { class: "grid gap-1",
                            strong { class: "text-[13px] font-medium text-kanto-primary", "Authorize in your browser" }
                            span { class: "text-[11px] leading-[1.45] text-kanto-muted", "Finish sign-in in your browser." }
                        }
                        if let Some(uri) = verification_uri.as_deref() {
                            Anchor { class: "shrink-0 text-xs text-kanto-accent no-underline hover:underline", href: "{uri}", target: "_blank", rel: "noreferrer", "Open sign-in page" }
                        }
                    }
                    Div { class: "grid gap-1.5",
                        label { class: "text-[11px] font-medium text-kanto-secondary", r#for: "oauth-redirect-url", "Using a remote computer? Paste the address your browser ends on." }
                        Div { class: "flex gap-2 max-[620px]:grid",
                            Input { id: "oauth-redirect-url", class: "min-h-9 min-w-0 flex-1 rounded-lg border border-kanto-border bg-kanto-input px-2.5 text-xs text-kanto-primary outline-none placeholder:text-kanto-muted focus:border-kanto-accent max-[760px]:min-h-11", r#type: "password", placeholder: "http://localhost:…/callback?code=…", value: "{redirect_url}", oninput: move |event: FormEvent| { edit.write().edited(); redirect_url.set(event.value()); },
                                oncompositionstart: move |_| edit.write().composition(true), oncompositionupdate: move |_| edit.write().composition(true), oncompositionend: move |_| edit.write().composition(false),
                                onkeydown: move |event: KeyboardEvent| { if crate::features::draft::submit_key(&event) { event.prevent_default(); forward_key(); } } }
                            Button { class: "min-h-9 cursor-pointer rounded-lg border-0 bg-kanto-primary px-3 text-xs font-semibold text-kanto-inverse hover:opacity-90 disabled:cursor-default disabled:opacity-40 max-[760px]:min-h-11", r#type: "button", disabled: !origin.read().current() || forwarding() || submitted_attempt().as_deref() == Some(attempt.id.as_str()) || redirect_url().trim().is_empty(), onclick: move |event: MouseEvent| { event.prevent_default(); forward(); }, if forwarding() { "Finishing…" } else { "Finish sign-in" } }
                        }
                    }
                }
            } else if attempt.status == "device_code_required" {
                Div { class: "flex items-center justify-between gap-5",
                    Div { class: "grid gap-1",
                        span { class: "text-[11px] text-kanto-muted", "Enter this code" }
                        strong { class: "text-[17px] tracking-[0.08em] text-kanto-primary", "{code}" }
                        if let Some(uri) = verification_uri.as_deref() {
                            span { class: "text-[11px] text-kanto-muted", "at {uri}" }
                        }
                    }
                    if let Some(uri) = verification_uri.as_deref() {
                        Anchor { class: "text-xs text-kanto-accent no-underline hover:underline", href: "{uri}", target: "_blank", rel: "noreferrer", "Open sign-in page" }
                    }
                }
            } else {
                p { class: "text-xs text-kanto-muted", "Check if the last sign-in finished before starting another." }
            }
        }
    }
}
#[component]
pub(crate) fn ProviderLogo(logo_svg: &'static str) -> Element {
    rsx! {
        div {
            class: "settings-provider-mark grid size-6 shrink-0 place-items-center text-kanto-primary [&_svg]:size-[17px]",
            aria_hidden: "true",
            // A leaf element is required: a control's children placeholder can
            // overwrite inner HTML during client mounting. Adapter-owned SVG only.
            dangerous_inner_html: logo_svg,
        }
    }
}
#[component]
pub(crate) fn ProviderAccountRow(
    account: ProviderAccount,
    #[props(default)] active: bool,
    busy: bool,
    #[props(default)] blocked: bool,
    #[props(default)] on_set_active: Option<EventHandler<String>>,
    #[props(default)] on_edit: Option<EventHandler<String>>,
    on_refresh: EventHandler<String>,
    on_toggle_enabled: EventHandler<String>,
) -> Element {
    // Legacy shell props are still accepted but never rendered as a global
    // account default or selection action.
    let _ = (active, on_set_active);
    let account_id = account.id.clone();
    let refresh_id = account.id.clone();
    let enabled_id = account.id.clone();
    let provider = kanto_contracts::providers::inventory::find_provider(&account.provider_id);
    let provider_label =
        kanto_frontend_shared::presentation::connection_methods::provider_connection_label(
            &account.provider_id,
            &account.method,
            &account.region,
        );
    let provider_logo_svg = provider
        .map(|provider| provider.logo_svg)
        .unwrap_or(kanto_contracts::providers::metadata::UNKNOWN_PROVIDER_LOGO_SVG);
    let claim = account.status == ProviderAccountStatus::ClaimRequired;
    let refresh_roster = account.status == ProviderAccountStatus::Claimed;
    let status_label = if refresh_roster {
        Some("Claimed")
    } else if !account.credential_present {
        Some("Reconnect required")
    } else if account.status == ProviderAccountStatus::Ready {
        None
    } else {
        Some(account.status.label())
    };

    rsx! {
        Div { class: "settings-connection-row min-h-11 border-b border-kanto-border px-3 py-2",
            Button { class: "settings-provider-open", disabled: busy || blocked || on_edit.is_none() || claim || refresh_roster,
                onclick: move |_| if let Some(edit) = on_edit { edit.call(account_id.clone()); },
            ProviderLogo { logo_svg: provider_logo_svg }
            Div { class: "settings-connection-copy grid min-w-0 gap-1 [&_>div]:flex [&_>div]:items-center [&_>div]:gap-2 [&_strong]:text-[13px] [&_strong]:font-medium [&_strong]:text-kanto-primary [&_>span]:text-[11px] [&_>span]:text-kanto-muted",
                Div {
                    strong { "{account.label}" }
                }
                // The provider, or nothing for one this app no longer knows;
                // a problem shows on its own, never chained.
                if provider.is_some() { span { class: "truncate", "{provider_label}" } }
                if let Some(status) = status_label { span { "{status}" } }
            }
            }
            Input { r#type: "checkbox", role: "switch", aria_label: "Enable {account.label}", checked: account.status != ProviderAccountStatus::Disabled,
                disabled: busy || blocked || claim || refresh_roster,
                onchange: move |_| on_toggle_enabled.call(enabled_id.clone()) }
            if claim || refresh_roster {
                Button { class: "kanto-button", disabled: busy || blocked, onclick: move |_| on_refresh.call(refresh_id.clone()),
                    if refresh_roster { "Refresh account list" } else { "Claim account" } }
            }
        }
    }
}
pub(crate) fn set_active_account(app: &mut Signal<AppState>, id: &str) {
    if app
        .read()
        .auth
        .accounts
        .iter()
        .any(|account| account.id == id)
    {
        let mut app = app.write();
        app.auth.selection_epoch = Default::default();
        if let Some(provider) = app
            .auth
            .accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.provider_id.clone())
        {
            app.runtime.provider = provider;
            app.runtime.selection_epoch = Default::default();
        }
        app.auth.active_account_id = Some(id.to_owned());
    }
    let signal = *app;
    let provider = signal.peek().effective_provider();
    let request = crate::features::connections::capture(signal).selection(provider);
    spawn(async move {
        if let Err(error) = request.await {
            let mut signal = signal;
            if let Ok(mut app) = signal.try_write() {
                app.settings.error = Some(format!("Account catalog unavailable: {error}"));
            };
        }
    });
}

pub(crate) fn refresh_account(
    app: &mut Signal<AppState>,
    id: &str,
    mut action: Signal<Option<String>>,
    mut refreshes: Signal<Refreshes>,
) {
    if action.peek().is_some() {
        return;
    }
    let target = app
        .peek()
        .auth
        .accounts
        .iter()
        .find(|a| a.id == id)
        .map(|a| (a.provider_id.clone(), a.id.clone()));
    if target
        .as_ref()
        .is_some_and(|key| refreshes.peek().get(key).is_some_and(|r| !r.confirmed))
    {
        crate::features::notice::show(
            *app,
            "The refresh may not have finished. Check if it worked.",
        );
        return;
    }
    let app = *app;
    let Some(account) = app
        .read()
        .auth
        .accounts
        .iter()
        .find(|account| account.id == id)
        .cloned()
    else {
        return;
    };
    action.set(Some(account.id.clone()));
    let operation = crate::features::connections::capture(app);
    const ROSTER_ERROR: &str = "Account claimed. Couldn't refresh the account list.";
    if account.status == ProviderAccountStatus::ClaimRequired {
        let request = operation.claim(account.provider_id, account.id);
        spawn(async move {
            let message = match request.await {
                Ok(Ok(())) => None,
                Ok(Err(_)) => Some(ROSTER_ERROR.to_owned()),
                Err(failure) => ProviderAction::Claim.failure(failure),
            };
            if let Some(message) = message {
                crate::features::notice::show(app, message);
            }
            if let Ok(mut action) = action.try_write() {
                *action = None;
            }
        });
        return;
    }
    if account.status == ProviderAccountStatus::Claimed {
        let request = operation.accounts(account.provider_id);
        spawn(async move {
            if request.await.is_err() {
                crate::features::notice::show(app, ROSTER_ERROR);
            }
            if let Ok(mut action) = action.try_write() {
                *action = None;
            }
        });
        return;
    }
    let source = crate::features::run_view::capture(app);
    let key = (account.provider_id.clone(), account.id.clone());
    spawn(async move {
        let rows = match source.endpoint() {
            Ok(endpoint) => {
                endpoint
                    .list_provider_accounts(account.provider_id.clone())
                    .await
            }
            Err(failure) => Err(failure),
        };
        if !source.current() {
            action.set(None);
            return;
        }
        let rows = match rows {
            Ok(rows) => rows,
            Err(failure) => {
                if !matches!(failure, ClientError::StaleContext) {
                    crate::features::notice::show(
                        app,
                        format!("Couldn't load accounts: {failure}"),
                    );
                }
                action.set(None);
                return;
            }
        };
        let Some(revision) = rows
            .iter()
            .find(|r| r.id == account.id)
            .and_then(|r| r.revision)
        else {
            crate::features::notice::show(app, "Reload the account list before refreshing.");
            action.set(None);
            return;
        };
        let operation_id = match crate::features::connections::new_account_operation_id() {
            Ok(id) => id,
            Err(_) => {
                crate::features::notice::show(app, "Couldn't prepare the account refresh.");
                action.set(None);
                return;
            }
        };
        let request = kanto_contracts::providers::accounts::RefreshProviderAccountRequest {
            provider_id: account.provider_id,
            account_id: account.id,
            operation_id,
            expected_revision: revision,
        };
        refreshes.write().insert(
            key.clone(),
            RetainedRefresh {
                request: request.clone(),
                source: source.clone(),
                confirmed: false,
            },
        );
        match operation.refresh(request).await {
            Ok(_) => {
                if let Some(retained) = refreshes.write().get_mut(&key) {
                    retained.confirmed = true;
                }
            }
            Err(ClientError::StaleContext) => {}
            Err(failure) if source.current() => {
                if kanto_client::providers::refresh_was_rejected(&failure) {
                    refreshes.write().remove(&key);
                    crate::features::notice::show(app, failure.to_string());
                } else {
                    crate::features::notice::show(
                        app,
                        "Couldn't confirm the refresh. Check if it worked.",
                    );
                }
            }
            Err(_) => {}
        }
        action.set(None);
    });
}
/// Turning an account on or off is safe to repeat, so a failed or unanswered
/// change just reloads the account list and shows what is really saved.
pub(crate) fn toggle_account_enabled(
    app: &mut Signal<AppState>,
    id: &str,
    mut action: Signal<Option<String>>,
) {
    if action.peek().is_some() {
        return;
    }
    let app = *app;
    let Some(account) = app
        .read()
        .auth
        .accounts
        .iter()
        .find(|account| account.id == id)
        .cloned()
    else {
        return;
    };
    let enabled = account.status == ProviderAccountStatus::Disabled;
    action.set(Some(account.id.clone()));
    let operation = crate::features::connections::capture(app);
    let reload = crate::features::connections::capture(app);
    let source = crate::features::run_view::capture(app);
    spawn(async move {
        let provider = account.provider_id.clone();
        let label = account.label.clone();
        let result = async {
            let rows = source
                .endpoint()?
                .list_provider_accounts(account.provider_id.clone())
                .await?;
            if !source.current() {
                return Err(kanto_client::connection::ClientError::StaleContext);
            }
            let saved = rows
                .iter()
                .find(|r| r.id == account.id)
                .ok_or(kanto_client::connection::ClientError::InvalidResponse)?;
            // Already in the wanted state, e.g. changed from another device.
            if saved.enabled == enabled {
                return reload.accounts(provider.clone()).await.map(|_| ());
            }
            let expected_revision = saved
                .revision
                .ok_or(kanto_client::connection::ClientError::InvalidResponse)?;
            let request = UpdateProviderAccountRequest {
                region: saved.region.clone(),
                method: saved.method.clone(),
                operation_id: crate::features::connections::new_account_operation_id()?,
                expected_revision,
                id: account.id,
                provider_id: account.provider_id,
                label: saved.label.clone(),
                enabled,
            };
            with_timeout(operation.update(request)).await.map(|_| ())
        }
        .await;
        if let Err(failure) = result {
            if failure != ClientError::StaleContext {
                let _ = reload.accounts(provider).await;
                if source.authority_current() {
                    let message = if failure == ClientError::Conflict {
                        "This account changed elsewhere.".to_owned()
                    } else {
                        format!(
                            "Couldn't turn {label} {}.",
                            if enabled { "on" } else { "off" }
                        )
                    };
                    crate::features::notice::show(app, message);
                }
            }
        }
        action.set(None);
    });
}

/// A settings change that has had no answer for 20 seconds is treated as failed.
async fn with_timeout<T>(
    request: impl std::future::Future<Output = Result<T, kanto_client::connection::ClientError>>,
) -> Result<T, kanto_client::connection::ClientError> {
    futures_util::pin_mut!(request);
    let timer = futures_timer::Delay::new(std::time::Duration::from_secs(20));
    match futures_util::future::select(request, timer).await {
        futures_util::future::Either::Left((result, _)) => result,
        futures_util::future::Either::Right(_) => {
            Err(kanto_client::connection::ClientError::InvalidResponse)
        }
    }
}
fn remove_account(
    app: Signal<AppState>,
    id: &str,
    mut pending: Signal<bool>,
    on_removed: impl FnOnce() + 'static,
) {
    let Some(account) = app
        .read()
        .auth
        .accounts
        .iter()
        .find(|account| account.id == id)
        .cloned()
    else {
        return;
    };
    pending.set(true);
    let request =
        crate::features::connections::capture(app).delete(account.provider_id, account.id);
    spawn(async move {
        let result = request.await;
        pending.set(false);
        match result {
            Ok(_) => on_removed(),
            Err(failure) => {
                if let Some(message) = ProviderAction::Remove.failure(failure) {
                    crate::features::notice::show(app, message);
                }
            }
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_action_refusals_hide_client_details() {
        let refused = ClientError::Refused {
            status: 422,
            message: "raw sentinel".into(),
        };
        for (action, message) in [
            (ProviderAction::SignIn, "Couldn't sign in."),
            (ProviderAction::Claim, "Couldn't add the account."),
            (ProviderAction::Remove, "Couldn't remove the connection."),
        ] {
            assert_eq!(action.failure(refused.clone()).as_deref(), Some(message));
        }
    }
}

pub(crate) fn set_subagents_enabled(app: Signal<AppState>, enabled: bool) {
    crate::features::configuration::set_flag(
        app,
        crate::features::configuration::PreferenceFlag::Subagents,
        enabled,
    );
}
