//! The phone dashboard's Usage, after the crisp mock's PhoneDashboard: one
//! row per account with the limit that runs out first and a meter that
//! drains, its other limits in a sheet, then what was used today against the
//! week.
use super::Ctx;
use crate::{
    components::mobile::sheet::{use_sheet_gate, Sheet},
    features::{
        provider_settings::ProviderLogo,
        quota_usage,
        workspace::dashboard::{
            usage::{
                dollars, logo, narrow_weekday, scale, series, tokens_text, usual_day, versus_usual,
                Account, Day, Usage,
            },
            Glyph,
        },
    },
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;

#[component]
pub(super) fn PhoneUsage(usage: Usage, now: i64) -> Element {
    let ctx = use_context::<Ctx>();
    let mut limits = use_signal(|| None::<Account>);
    let Some(accounts) = usage.accounts.clone() else {
        return rsx! {};
    };
    let used = usage.used();
    rsx! {
        section { class: "pd-usage", aria_label: "Usage",
            h2 { class: "pd-title", "Usage" }
            Div { class: "pd-card",
                for account in accounts.iter().cloned() {
                    AccountRow { key: "{account.provider_id}/{account.account_id}", account: account.clone(), now,
                        on_open: {
                            let account = account.clone();
                            move |_| if account.limits.is_empty() { ctx.settings("quota-usage") } else { limits.set(Some(account.clone())) }
                        } }
                }
                if accounts.is_empty() {
                    Button { r#type: "button", class: "pd-usage-row", onclick: move |_| ctx.settings("providers"),
                        span { class: "pd-usage-main", strong { if usage.connected { "These accounts don’t report a limit" } else { "Connect an account" } } }
                        Glyph { name: "right", size: 18 }
                    }
                }
            }
            if used {
                if let Some(days) = usage.days.clone() {
                    UsedToday { days }
                }
            }
        }
        if let Some(account) = limits() {
            LimitsSheet { account, now, on_close: move |_| limits.set(None) }
        }
    }
}

#[component]
fn AccountRow(account: Account, now: i64, on_open: EventHandler<()>) -> Element {
    let figure = account.figure();
    let note = account.phone_note(now);
    let label = format!("{}, {}: {figure} left. {note}", account.name, account.sub);
    rsx! {
        Button { r#type: "button", class: "pd-account", "data-level": account.level().attr(),
            aria_haspopup: (!account.limits.is_empty()).then_some("dialog"),
            aria_label: "{label}", onclick: move |_| on_open.call(()),
            span { class: "pd-usage-lead", ProviderLogo { logo_svg: logo(&account.provider_id) } }
            span { class: "pd-usage-main", strong { "{account.name}" } small { "{account.sub}" } }
            span { class: "pd-left", span { b { "{figure}" } " left" } small { "{note}" } }
            if let Some(fill) = account.fill() {
                span { class: "pd-meter", i { style: "width:{fill}%" } }
            }
        }
    }
}

#[component]
fn UsedToday(days: Vec<Day>) -> Element {
    let ctx = use_context::<Ctx>();
    let Some(today) = days.last().cloned() else {
        return rsx! {};
    };
    let last = days.len() - 1;
    let (usual, peak) = scale(&days);
    let money = dollars(today.cost);
    let tokens = tokens_text(today.tokens);
    let versus = versus_usual(today.cost, usual_day(&days, true));
    let label = match &tokens {
        Some(tokens) => format!("Used today: {money} at API prices, {tokens}. Open Usage."),
        None => format!("Used today: {money} at API prices. Open Usage."),
    };
    let basis = match &tokens {
        Some(tokens) => format!("at API prices · {tokens}"),
        None => "at API prices".to_owned(),
    };
    let legend: Vec<(usize, String, u64)> = today
        .parts
        .iter()
        .enumerate()
        .filter(|(_, (_, cost))| *cost >= 5_000)
        .map(|(index, (id, cost))| (index, quota_usage::provider_name(id), *cost))
        .collect();
    rsx! {
        Button { r#type: "button", class: "pd-used", aria_label: "{label}", onclick: move |_| ctx.settings("quota-usage"),
            span { class: "pd-used-text",
                span { class: "pd-used-title", "Used today" }
                span { class: "pd-figure", b { "{money}" } }
                small { "{basis}" }
                if let Some(versus) = versus { small { "{versus}" } }
            }
            span { class: "pd-bars", aria_hidden: "true",
                if let Some(usual) = usual {
                    span { class: "pd-usual", style: "bottom:calc(18px + (100% - 18px) * {usual as f64 / peak as f64})" }
                }
                for (index, day) in days.iter().cloned().enumerate() {
                    span { key: "{day.start}", class: if index == last { "pd-col on" } else { "pd-col" },
                        span { class: "pd-stack", style: "height:calc((100% - 18px) * {day.cost as f64 / peak as f64})",
                            for (part, (id, cost)) in day.parts.iter().cloned().enumerate().filter(|(_, (_, cost))| *cost > 0) {
                                i { key: "{id}", style: "flex-grow:{cost};background:{series(part)}" }
                            }
                        }
                        small { "{narrow_weekday(day.start)}" }
                    }
                }
            }
            span { class: "pd-legend",
                for (index, name, cost) in legend {
                    span { key: "{name}", i { style: "background:{series(index)}" } "{name}" b { "{dollars(cost)}" } }
                }
            }
        }
    }
}

/// An account's limits, each with what is left and when it starts over.
#[component]
fn LimitsSheet(account: Account, now: i64, on_close: EventHandler<()>) -> Element {
    let ctx = use_context::<Ctx>();
    let gate = use_sheet_gate();
    let resets = account.saved_resets;
    rsx! {
        Sheet { label: "{account.name} limits", gate, variant: "dashboard", on_close,
            header { class: "pd-sheet-heading pd-limits-head",
                h2 { class: "pd-sheet-title", "{account.name}" }
                if !account.sub.is_empty() { p { class: "pd-sheet-sub", "{account.sub}" } }
            }
            Div { class: "pd-sheet-options",
                for limit in account.limits.iter().cloned() {
                    Div { key: "{limit.id}", class: "pd-window", "data-level": limit.level().attr(),
                        span { "{limit.label}" }
                        b { "{limit.left}% left" }
                        span { class: "pd-meter", i { style: "width:{limit.left}%" } }
                        if let Some(at) = limit.reset_at {
                            small { "Resets {crate::features::workspace::dashboard::usage::reset_text(at, now)}" }
                        }
                    }
                }
                if resets > 0 {
                    p { class: "pd-sheet-note", if resets == 1 { "1 saved reset" } else { "{resets} saved resets" } }
                }
                Button { r#type: "button", class: "pd-sheet-option",
                    onclick: move |_| if !gate.swallowed() { on_close.call(()); ctx.settings("quota-usage") },
                    "Open usage" Glyph { name: "right", size: 14 } }
            }
        }
    }
}
