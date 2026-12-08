//! Data & updates on the wide layout, after storage and backup: the version with
//! its update, diagnostics, and the open-source licences.
use super::{
    super::kit::{SkCard, SkRow, SkSection},
    use_update_notices, BUNDLED,
};
use crate::{
    features::update_metadata::Updates,
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_contracts::update_metadata::*;

#[component]
pub(super) fn DesktopAbout(app: Signal<AppState>, active: bool) -> Element {
    let owner = try_consume_context::<Updates>();
    let mut licences_open = use_signal(|| false);
    let installed = owner.filter(|o| o.current()).and_then(|o| (o.licences)());
    let count = BUNDLED.len() + installed.as_ref().map_or(0, |l| l.notices.len());
    let meta = if installed.as_ref().is_some_and(|l| !l.complete) {
        "List may be incomplete".to_owned()
    } else {
        format!("{count} packages")
    };
    rsx! {
        div { class: "sk-page",
            if let Some(owner) = owner {
                Version { app, owner, active }
            } else {
                SkSection { title: "Version",
                    SkCard { SkRow { title: "Kanto", end: rsx! { span { class: "sk-value", {env!("CARGO_PKG_VERSION")} } } } }
                }
            }
            crate::features::diagnostics::DiagnosticsSettingsPanel { app, active, compact: false }
            SkSection { title: "Open source",
                SkCard { SkRow { title: "Licenses", meta, onclick: move |_| licences_open.set(true) } }
            }
        }
        if active && licences_open() {
            crate::features::dialogs::SettingsDialog { title: "Licenses", desktop: true, large: true, on_close: move |_| licences_open.set(false),
                Div { class: "sk-form licences",
                    for (label, text) in BUNDLED {
                        Licence { key: "{label}", label: label.to_owned(), text: text.to_owned() }
                    }
                    if let Some(installed) = installed {
                        for notice in installed.notices {
                            Licence { key: "{notice.package}", label: format!("{} {}, {}", notice.package, notice.version, notice.expression), text: notice.notice }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn Licence(label: String, text: String) -> Element {
    rsx! {
        details {
            summary { class: "sk-note", "{label}" }
            pre { class: "sk-code licence-text", "{text}" }
            div { style: "margin-top:6px; margin-bottom:12px",
                crate::components::shared::copy_button::CopyButton { content: text.clone(), label: "Copy", copied_label: "Copied", show_label: true, class: "sk-btn" }
            }
        }
    }
}

#[component]
fn Version(app: Signal<AppState>, owner: Updates, active: bool) -> Element {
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
    let app_version = (owner.frontend)()
        .map(|b| b.version)
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    let machine = app
        .read()
        .configuration
        .as_ref()
        .and_then(|c| c.machine_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "this machine".into());
    let status = match &outcome {
        Some(UpdateOutcome::Accepted { .. }) => Some("Updating…".to_owned()),
        Some(UpdateOutcome::Applied { installed, .. }) => {
            Some(format!("Updated to {}.", installed.version))
        }
        Some(UpdateOutcome::Blocked { reason, .. }) => Some(reason.clone()),
        Some(UpdateOutcome::Unknown { .. }) => {
            Some("Couldn't confirm the update. Check its status.".to_owned())
        }
        None if asked() && matches!(check, Some(UpdateCheck::Current { .. })) => {
            Some("You're up to date".to_owned())
        }
        None => None,
    };
    let apply_allowed =
        preview.as_ref().is_some_and(|p| p.can_apply) && !pending && !retained && (owner.ready)();
    let intent_error = (owner.intent_error)();
    let confirming = active && updating() && outcome.is_none() && candidate.is_some();
    let server = rsx! {
        if let (Some(metadata), Some(candidate)) = (metadata.as_ref(), candidate.as_ref()) {
            span { class: "sk-value", "{metadata.daemon.version} → {candidate.version}" }
            Button { r#type: "button", class: "sk-btn primary", disabled: pending || retained,
                onclick: move |_| { updating.set(true); owner.preview_now(app); }, "Update" }
        } else if let Some(metadata) = metadata.as_ref() {
            span { class: "sk-value", "{metadata.daemon.version}" }
        } else {
            span { class: "sk-value", "—" }
        }
    };
    rsx! {
        SkSection { title: "Version",
            actions: rsx! {
                if can_check {
                    Button { r#type: "button", class: "sk-btn", disabled: pending,
                        onclick: move |_| { asked.set(true); owner.check_now(app); },
                        if pending { "Checking…" } else { "Check for updates" } }
                }
            },
            SkCard {
                SkRow { title: "Kanto", end: rsx! { span { class: "sk-value", "{app_version}" } } }
                SkRow { title: format!("Server on {machine}"), end: server }
                if let Some(UpdateSupport::Manual { reason }) = metadata.as_ref().map(|m| m.update_support.clone()) {
                    SkRow { title: "Updates", meta: if reason.is_empty() { "Managed by whoever installed Kanto".to_owned() } else { reason } }
                }
                if let Some(UpdateCheck::Unavailable { reason }) = check.clone() {
                    SkRow { title: "No update for this install", meta: reason }
                }
                if retained {
                    SkRow { title: "The last update wasn't confirmed",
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
                crate::features::dialogs::SettingsDialog { title: format!("Update server to {}", candidate.version), desktop: true, blocked: pending,
                    on_close: move |_| updating.set(false),
                    footer: rsx! {
                        span { class: "grow" }
                        Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| updating.set(false), "Cancel" }
                        Button { r#type: "button", class: "sk-btn primary", disabled: !apply_allowed, onclick: move |_| owner.apply(app), "Update server" }
                    },
                    div { class: "sk-form",
                        div { class: "sk-inline", span { "Server restarts. The app reconnects." } }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::{catalog::DesktopPage, Navigation};

    #[test]
    fn diagnostics_open_on_the_data_page_with_version_and_font_licences() {
        assert_eq!(DesktopPage::parse("diagnostics"), Some(DesktopPage::Data));
        assert_eq!(Navigation::new("diagnostics", true).page, DesktopPage::Data);
        for font in ["Inter", "JetBrains Mono"] {
            assert!(
                BUNDLED
                    .iter()
                    .any(|(label, text)| label.starts_with(font)
                        && text.contains("Open Font License"))
            );
        }
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! { super::super::AboutUpdatesPanel { app, active: false, compact: false } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for text in [
            "Version",
            "Kanto",
            "Help",
            "Copy diagnostics",
            "Open source",
            "Licenses",
            "5 packages",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(!html.contains("<select"), "{html}");
    }
}
