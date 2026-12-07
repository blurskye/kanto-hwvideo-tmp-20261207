//! About: the installed versions and their update, diagnostics, and the
//! open-source licences. Updates go through the installation owner.
use super::kit::{SkCard, SkRow, SkSection};
use crate::{
    features::{notice, update_metadata::Updates},
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_contracts::update_metadata::*;

mod desktop;

/// Notices shipped inside the app, as (label, text).
const BUNDLED: [(&str, &str); 5] = [
    (
        "Inter, OFL-1.1",
        include_str!("../../../assets/fonts/Inter-LICENSE.txt"),
    ),
    (
        "JetBrains Mono, OFL-1.1",
        include_str!("../../../assets/fonts/JetBrainsMono-LICENSE.txt"),
    ),
    (
        "Feather icons, MIT",
        include_str!("../../../../../../licenses/feather.txt"),
    ),
    (
        "QuickJS, MIT",
        include_str!("../../../../../../licenses/quickjs.txt"),
    ),
    (
        "Bubblewrap, LGPL-2.0-or-later",
        include_str!("../../../../../../licenses/bubblewrap.txt"),
    ),
];

/// Update failures the user caused go to the notice; background loads stay quiet.
/// A failed intent read shows its message; a failed check shows only after the
/// user asked; a failed apply shows while the confirm dialog is open.
fn use_update_notices(
    app: Signal<AppState>,
    owner: Updates,
    asked: Signal<bool>,
    updating: Signal<bool>,
) {
    use_effect(move || {
        if let Some(error) = (owner.intent_error)() {
            notice::show(app, error);
        }
    });
    use_effect(move || {
        let Some(error) = (owner.error)() else { return };
        if *updating.peek() {
            notice::show(app, error);
        } else if *asked.peek() && owner.check.peek().is_none() {
            notice::show(app, "Couldn't check for updates.");
        }
    });
}

#[component]
pub(super) fn AboutUpdatesPanel(
    app: Signal<AppState>,
    active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    if !compact {
        return rsx! { desktop::DesktopAbout { app, active } };
    }
    let owner = try_consume_context::<Updates>();
    let mut licences_open = use_signal(|| false);
    let installed = owner.filter(|o| o.current()).and_then(|o| (o.licences)());
    let meta = if installed.as_ref().is_some_and(|l| !l.complete) {
        "List may be incomplete".to_owned()
    } else {
        "Open-source software in Kanto".to_owned()
    };
    rsx! {
        section { class: "sk-page", aria_label: "About and updates",
            if let Some(owner) = owner {
                PhoneUpdates { app, owner, active }
            }
            crate::features::diagnostics::DiagnosticsSettingsPanel { app, active, compact: true }
            SkCard { SkRow { title: "Licences", icon: "file", meta, onclick: move |_| licences_open.set(true) } }
        }
        if active && licences_open() {
            crate::features::dialogs::SettingsDialog { title: "Licences", sheet: true, on_close: move |_| licences_open.set(false),
                Div { class: "sk-form licences",
                    for (label, text) in BUNDLED {
                        desktop::Licence { key: "{label}", label: label.to_owned(), text: text.to_owned() }
                    }
                    if let Some(installed) = installed {
                        for notice in installed.notices {
                            desktop::Licence { key: "{notice.package}", label: format!("{} {}, {}", notice.package, notice.version, notice.expression), text: notice.notice }
                        }
                    }
                }
            }
        }
    }
}

/// The phone's update card: one row says where the server stands and holds
/// the next step; Review opens the update sheet.
#[component]
fn PhoneUpdates(app: Signal<AppState>, owner: Updates, active: bool) -> Element {
    let mut asked = use_signal(|| false);
    let mut updating = use_signal(|| false);
    use_update_notices(app, owner, asked, updating);
    let mut visible = use_signal(|| active);
    use_effect(use_reactive!(|active| {
        visible.set(active);
    }));
    use_effect(move || {
        if visible()
            && (owner.metadata)().is_none()
            && !(owner.pending)()
            && !owner.intent_in_flight()
            && !(owner.current() && (owner.error)().is_some())
        {
            owner.load_while(app, move || visible.try_peek().is_ok_and(|active| *active));
        }
    });
    let current = owner.current();
    let metadata = if current { (owner.metadata)() } else { None };
    let check = if current { (owner.check)() } else { None };
    let preview = if current { (owner.preview)() } else { None };
    let outcome = if current { (owner.outcome)() } else { None };
    let pending = (owner.pending)() || owner.intent_in_flight();
    let retained = owner.has_current_intent(app);
    let can_check = metadata
        .as_ref()
        .is_some_and(|m| matches!(m.update_support, UpdateSupport::InstallationOwner { .. }));
    let candidate = match &check {
        Some(UpdateCheck::Available { candidate, .. }) => Some(candidate.clone()),
        _ => None,
    };
    let version = metadata.as_ref().map(|m| m.daemon.version.clone());
    let status = match &outcome {
        Some(UpdateOutcome::Accepted { .. }) => Some("Updating…".to_owned()),
        Some(UpdateOutcome::Applied { installed, .. }) => {
            Some(format!("Updated to {}.", installed.version))
        }
        Some(UpdateOutcome::Blocked { reason, .. }) => Some(reason.clone()),
        Some(UpdateOutcome::Unknown { .. }) => {
            Some("Couldn't confirm the update. Check its status.".to_owned())
        }
        None => None,
    };
    let apply_allowed =
        preview.as_ref().is_some_and(|p| p.can_apply) && !pending && !retained && (owner.ready)();
    let intent_error = (owner.intent_error)();
    let confirming = active && updating() && outcome.is_none() && candidate.is_some();
    let mut check_now = move || {
        asked.set(true);
        if can_check {
            owner.check_now(app);
        } else {
            owner.load(app);
        }
    };
    let check_again = rsx! {
        Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| check_now(), "Check again" }
    };
    let row = match (
        metadata.as_ref().map(|m| &m.update_support),
        &check,
        &candidate,
    ) {
        (Some(UpdateSupport::Manual { reason }), _, _) => rsx! {
            SkRow { title: "Update server", icon: "download",
                meta: if reason.is_empty() { "Managed by whoever installed Kanto".to_owned() } else { reason.clone() } }
        },
        (_, Some(UpdateCheck::Unavailable { reason }), _) if asked() => rsx! {
            SkRow { title: "No update for this install", icon: "download", meta: reason.clone(), end: check_again }
        },
        (_, Some(UpdateCheck::Current { .. }), _) if asked() => rsx! {
            SkRow { title: "You're up to date", icon: "check", meta: version.clone().map(|v| format!("Version {v}")).unwrap_or_default(), end: check_again }
        },
        (_, _, Some(candidate)) => rsx! {
            SkRow { title: format!("Version {} is available", candidate.version), icon: "download",
                meta: version.clone().map(|v| format!("You have {v}")).unwrap_or_default(),
                end: rsx! { Button { r#type: "button", class: "sk-btn primary", disabled: pending || retained,
                    onclick: move |_| { updating.set(true); owner.preview_now(app); }, "Review" } } }
        },
        _ => rsx! {
            SkRow { title: "Kanto server", icon: "download", meta: version.clone().map(|v| format!("Version {v}")).unwrap_or_default(),
                end: rsx! { Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| check_now(),
                    if pending { "Checking…" } else { "Check for updates" } } } }
        },
    };
    rsx! {
        SkSection { title: "Update server",
            SkCard {
                {row}
                if retained {
                    SkRow { title: "The last update wasn't confirmed", icon: "info", meta: "It won't run again by itself",
                        end: rsx! { Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| owner.reconcile(app), "Check" } } }
                }
            }
            if intent_error.is_some() && !confirming {
                Button { r#type: "button", class: "sk-btn", disabled: pending || !active,
                    onclick: move |_| owner.read_retained_intent(), "Check pending update" }
            }
            if let Some(status) = status { p { role: "status", class: "sk-note", style: "margin-top:8px", "{status}" } }
        }
        if confirming {
            if let Some(candidate) = candidate {
                crate::features::dialogs::SettingsDialog { title: format!("Update server to {}", candidate.version),
                    subtitle: "Server restarts; the Kanto app reconnects", sheet: true, blocked: pending,
                    on_close: move |_| updating.set(false),
                    footer: rsx! {
                        span { class: "grow" }
                        Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| updating.set(false), "Cancel" }
                        Button { r#type: "button", class: "sk-btn primary", disabled: !apply_allowed, onclick: move |_| owner.apply(app), "Update server" }
                    },
                    div { class: "sk-form",
                        SkCard { SkRow { title: "Version", end: rsx! { span { class: "sk-note", "{candidate.version}" } } } }
                        if intent_error.is_some() {
                            Button { r#type: "button", class: "sk-btn", disabled: pending,
                                onclick: move |_| owner.read_retained_intent(), "Check pending update" }
                        }
                        if let Some(reason) = preview.and_then(|p| p.blocked_reason) { p { role: "status", class: "sk-alert", "{reason}" } }
                    }
                }
            }
        }
    }
}
