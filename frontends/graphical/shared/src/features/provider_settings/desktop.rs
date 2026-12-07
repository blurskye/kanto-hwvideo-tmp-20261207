//! Wide Providers page parts: account rows with brand marks, the Add provider picker,
//! the method choice and the account's plan. The phone keeps its rows and sheet.
use super::{format_money, ProviderLogo};
use crate::features::provider_catalog::state::{ProviderAccount, ProviderAccountStatus};
use crate::features::settings::kit::{SkIcon, SkRow, SkSwitch};
use crate::primitives::controls::{Button, Input};
use dioxus::prelude::*;
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::metadata::UNKNOWN_PROVIDER_LOGO_SVG;
use kanto_contracts::providers::usage::ProviderUsageView;
use kanto_frontend_shared::presentation::connection_methods::{
    connectable_providers, methods, provider_connection_label,
};

pub(super) const CSS: &str = include_str!("../../../assets/settings-ai-providers.css");

pub(super) fn logo(provider_id: &str) -> &'static str {
    find_provider(provider_id).map_or(UNKNOWN_PROVIDER_LOGO_SVG, |provider| provider.logo_svg)
}

/// What a row says about its account when something is wrong. A working or
/// switched-off account says nothing.
pub(super) fn status_chip(account: &ProviderAccount) -> Option<&'static str> {
    if account.status == ProviderAccountStatus::Claimed {
        None
    } else if !account.credential_present {
        Some("Reconnect required")
    } else if account.status == ProviderAccountStatus::Ready
        || account.status == ProviderAccountStatus::Disabled
    {
        None
    } else {
        Some(account.status.label())
    }
}

/// One connection: the company's mark, its name and method, the account name,
/// then a problem chip if any and the on/off switch. An account whose provider
/// this app no longer knows shows by its own name, with Remove.
#[component]
pub(super) fn AccountRow(
    account: ProviderAccount,
    busy: bool,
    blocked: bool,
    on_open: EventHandler<String>,
    on_claim: EventHandler<String>,
    on_toggle: EventHandler<String>,
    on_remove: EventHandler<String>,
) -> Element {
    let unknown = find_provider(&account.provider_id).is_none();
    let (title, meta) = if unknown {
        (account.label.clone(), String::new())
    } else {
        (
            provider_connection_label(&account.provider_id, &account.method, &account.region),
            account.label.clone(),
        )
    };
    let claim = account.status == ProviderAccountStatus::ClaimRequired;
    let refresh_roster = account.status == ProviderAccountStatus::Claimed;
    let chip = status_chip(&account).filter(|_| !unknown);
    let (open_id, claim_id, toggle_id, remove_id) = (
        account.id.clone(),
        account.id.clone(),
        account.id.clone(),
        account.id.clone(),
    );
    let end = rsx! {
        if let Some(chip) = chip { span { class: "sk-chip warn", "{chip}" } }
        if unknown {
            Button { r#type: "button", class: "sk-btn danger", disabled: busy || blocked,
                onclick: move |_| on_remove.call(remove_id.clone()), "Remove" }
        } else if claim || refresh_roster {
            Button { r#type: "button", class: "sk-btn", disabled: busy || blocked,
                onclick: move |_| on_claim.call(claim_id.clone()),
                if refresh_roster { "Refresh account list" } else { "Claim account" } }
        } else {
            SkSwitch { label: "Use {account.label}", value: account.status != ProviderAccountStatus::Disabled,
                disabled: busy || blocked, on_change: move |_| on_toggle.call(toggle_id.clone()) }
        }
    };
    rsx! {
        SkRow { title, meta,
            leading: rsx! { ProviderLogo { logo_svg: logo(&account.provider_id) } },
            onclick: (!unknown && !claim && !refresh_roster && !blocked).then(|| EventHandler::new(move |_: ()| on_open.call(open_id.clone()))),
            end }
    }
}

/// Step one of Add provider: find the company, Claude first.
#[component]
pub(super) fn ConnectPicker(disabled: bool, on_pick: EventHandler<&'static str>) -> Element {
    let mut query = use_signal(String::new);
    let needle = query().to_lowercase();
    let choices = connectable_providers()
        .into_iter()
        .filter(|provider| {
            needle.split_whitespace().all(|word| {
                format!("{} {}", provider.label, provider.id)
                    .to_lowercase()
                    .contains(word)
            })
        })
        .collect::<Vec<_>>();
    rsx! {
        div { class: "connect-pick",
            Input { class: "sk-input", r#type: "search", aria_label: "Find a provider", placeholder: "Find a provider",
                value: query(), oninput: move |event: FormEvent| query.set(event.value()) }
            div { class: "connect-list", role: "list",
                for provider in choices.iter().copied() {
                    Button { key: "{provider.id}", r#type: "button", class: "connect-choice", disabled,
                        onclick: move |_| on_pick.call(provider.id),
                        ProviderLogo { logo_svg: provider.logo_svg }
                        span { "{provider.label}" }
                        SkIcon { name: "right", size: 14 }
                    }
                }
                if choices.is_empty() { p { class: "sk-note", "No matching providers" } }
            }
        }
    }
}

/// The picked company over its methods, with a way back to the list.
#[component]
pub(super) fn ConnectPicked(
    provider: String,
    disabled: bool,
    on_change: EventHandler<()>,
) -> Element {
    let label = find_provider(&provider).map_or("Unknown provider", |found| found.label);
    rsx! {
        div { class: "connect-picked",
            ProviderLogo { logo_svg: logo(&provider) }
            strong { "{label}" }
            Button { r#type: "button", class: "sk-btn ghost", disabled, onclick: move |_| on_change.call(()), "Change" }
        }
    }
}

pub(super) fn method_title(label: &'static str) -> &'static str {
    if label == "Claude Code (default)" {
        "Claude Code"
    } else {
        label
    }
}

/// Step two: how to connect. Only shown when the company has several ways.
#[component]
pub(super) fn MethodChoice(
    provider: String,
    selected: String,
    disabled: bool,
    on_choose: EventHandler<&'static str>,
) -> Element {
    rsx! {
        div { class: "sk-field",
            span { "Connect with" }
            div { class: "connect-methods", role: "radiogroup", aria_label: "Connect with",
                for method in methods(&provider) {
                    Button { key: "{method.id}", r#type: "button", role: "radio", class: "connect-method",
                        aria_checked: (method.id == selected).to_string(), disabled,
                        onclick: move |_| on_choose.call(method.id),
                        i { class: "connect-dot", aria_hidden: "true" }
                        strong { {method_title(method.label)} }
                        small { "{method.hint}" }
                        if !method.is_official() { span { class: "connect-tag", "Unofficial" } }
                    }
                }
            }
        }
    }
}

/// A secret on one line, hidden, with an eye button inside the field.
#[component]
pub(super) fn SecretField(
    value: String,
    label: String,
    #[props(default)] placeholder: String,
    on_input: EventHandler<String>,
    on_composition: EventHandler<bool>,
) -> Element {
    let mut shown = use_signal(|| false);
    rsx! {
        span { class: "sk-secret",
            Input { class: "sk-input mono", r#type: if shown() { "text" } else { "password" }, aria_label: label,
                autocomplete: "new-password", spellcheck: "false", placeholder, value,
                oninput: move |event: FormEvent| on_input.call(event.value()),
                oncompositionstart: move |_| on_composition.call(true),
                oncompositionend: move |_| on_composition.call(false) }
            Button { r#type: "button", class: "sk-secret-eye", aria_label: if shown() { "Hide" } else { "Show" },
                aria_pressed: shown().to_string(), onclick: move |_| shown.toggle(),
                svg { class: "lucide-icon", width: "14", height: "14", view_box: "0 0 24 24", fill: "none", stroke: "currentColor",
                    stroke_width: "1.5", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                    if shown() {
                        path { d: "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49M14.084 14.158a3 3 0 0 1-4.242-4.242M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143M2 2l20 20" }
                    } else {
                        path { d: "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0" }
                    }
                }
            }
        }
    }
}

/// Relative for future resets; retain the actual timestamp for a past reset.
fn reset_note(reset: &str, now: i64) -> String {
    let Some(at) = kanto_frontend_shared::presentation::relative_time::parse_timestamp(reset)
    else {
        return format!("Resets {}", super::format_reset(reset));
    };
    let gap = at.saturating_sub(now);
    if gap < 0 {
        return format!("Reset at {}", super::format_reset(reset));
    }
    if gap < 60 {
        return "Resets shortly".to_owned();
    }
    let (count, unit) = if gap < 3600 {
        ((gap as f64 / 60.0).round() as i64, "minute")
    } else if gap < 86_400 {
        ((gap as f64 / 3600.0).round() as i64, "hour")
    } else {
        ((gap as f64 / 86_400.0).round() as i64, "day")
    };
    format!(
        "Resets in {count} {unit}{}",
        if count == 1 { "" } else { "s" }
    )
}

/// The account's plan windows and billing, read only. Nothing when the
/// provider reports neither.
#[component]
pub(super) fn PlanUsage(usage: ProviderUsageView, now: i64) -> Element {
    use kanto_contracts::providers::{payg, quota};
    let quota = match &usage.usage.subscription_quota {
        quota::Status::Available(snapshot) => Some(snapshot.clone()),
        quota::Status::Unavailable => None,
    };
    let payg = match &usage.usage.payg {
        payg::Status::Available(snapshot) => Some(snapshot.clone()),
        payg::Status::Unavailable => None,
    };
    let plan = quota.as_ref().and_then(|snapshot| snapshot.plan.clone());
    let windows = quota.map(|snapshot| snapshot.windows).unwrap_or_default();
    let mut billing = Vec::new();
    if let Some(snapshot) = payg {
        for balance in snapshot.balances {
            let parts = [
                balance
                    .cash
                    .map(|cash| format!("{} paid", format_money(cash, &balance.currency))),
                balance
                    .granted
                    .map(|granted| format!("{} credit", format_money(granted, &balance.currency))),
            ];
            let meta = parts.into_iter().flatten().collect::<Vec<_>>().join(", ");
            billing.push((
                balance.label,
                meta,
                format_money(balance.available, &balance.currency),
            ));
        }
        for budget in snapshot.budgets {
            billing.push((
                budget.label,
                format!(
                    "{} of {} budget",
                    format_money(budget.used, &budget.currency),
                    format_money(budget.limit, &budget.currency)
                ),
                format!("{} left", format_money(budget.remaining, &budget.currency)),
            ));
        }
        for spend in snapshot.spend {
            billing.push((
                spend.label,
                String::new(),
                format_money(spend.amount, &spend.currency),
            ));
        }
    }
    if plan.is_none() && windows.is_empty() && billing.is_empty() {
        return rsx! {};
    }
    let both = !windows.is_empty() && !billing.is_empty();
    rsx! {
        hr { class: "sk-divider" }
        div { class: "sk-form sk-plan",
            if let Some(plan) = plan { div { class: "sk-inline", span { "{plan} plan" } } }
            for window in windows {
                div { key: "{window.id}", class: "sk-inline",
                    span { "{window.label}"
                        if let Some(reset) = &window.reset_at { small { "{reset_note(reset, now)}" } }
                    }
                    span { class: "sk-plan-end",
                        if let Some(percent) = window.used_percent {
                            progress { aria_label: "{window.label}", max: "100", value: "{percent.clamp(0.0, 100.0):.0}" }
                            b { "{percent:.0}%" }
                        } else {
                            b { {super::format_quota_window(&window)} }
                        }
                    }
                }
            }
            if both { hr { class: "sk-divider" } }
            for (title, meta, value) in billing {
                div { key: "{title}", class: "sk-inline",
                    span { "{title}" if !meta.is_empty() { small { "{meta}" } } }
                    b { "{value}" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resets_read_like_the_mock() {
        let now = 1_794_657_600; // 2026-11-14 12:00:00 UTC
        assert_eq!(reset_note("2026-11-14T15:00:00Z", now), "Resets in 3 hours");
        assert_eq!(reset_note("2026-11-18T12:00:00Z", now), "Resets in 4 days");
        assert_eq!(
            reset_note("2026-11-14T12:01:00Z", now),
            "Resets in 1 minute"
        );
        assert_eq!(
            reset_note("2026-11-14T11:00:00Z", now),
            "Reset at 2026-11-14 11:00:00"
        );
    }

    #[test]
    fn provider_rows_use_the_brand_mark_and_say_nothing_when_fine() {
        assert!(logo("claude").contains("<title>Claude</title>"));
        assert_eq!(logo("no-such-provider"), UNKNOWN_PROVIDER_LOGO_SVG);
        let mut account = ProviderAccount {
            id: "a".into(),
            provider_id: "claude".into(),
            label: "Personal".into(),
            credential_present: true,
            status: ProviderAccountStatus::Ready,
            detail: None,
            method: String::new(),
            region: String::new(),
        };
        assert_eq!(status_chip(&account), None);
        account.status = ProviderAccountStatus::Disabled;
        assert_eq!(status_chip(&account), None);
        account.credential_present = false;
        assert_eq!(status_chip(&account), Some("Reconnect required"));
    }

    #[test]
    fn the_picker_lists_claude_first() {
        assert_eq!(connectable_providers()[0].id, "claude");
    }
}
