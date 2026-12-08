//! Selected-runtime paired-client inspection/revocation using the existing owner.

use crate::{
    features::{
        draft::Edit,
        run_view::{self, Source},
    },
    models::AppState,
    platform::frame,
    primitives::controls::{Button, Input},
};
use dioxus::{core::Task, prelude::*};
use kanto_client::machines::MachinesConnection;
use kanto_contracts::machines::{PairedDevice, PAIRING_OFFER_LIFETIME_SECONDS};
use std::time::Duration;

#[derive(Clone)]
struct Snapshot {
    source: Source,
    rows: Vec<PairedDevice>,
}

#[derive(Clone)]
pub(crate) struct PairingTicket {
    pub(crate) source: Source,
    pub(crate) ticket: String,
    pub(crate) copy_until_ms: f64,
}

fn refresh(
    app: Signal<AppState>,
    mut snapshot: Signal<Option<Snapshot>>,
    mut busy: Signal<bool>,
    mut generation: Signal<Edit>,
    requested: bool,
) {
    if *busy.peek() {
        return;
    }
    let source = run_view::capture(app);
    let ticket = Edit::default();
    generation.set(ticket.clone());
    busy.set(true);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            let result = source
                .connection
                .endpoint
                .as_ref()
                .map_err(Clone::clone)?
                .paired_devices()
                .await;
            source.revalidate_runtime().await?;
            result
        }
        .await;
        if !generation.try_peek().is_ok_and(|g| *g == ticket) {
            return;
        }
        if let Ok(mut flag) = busy.try_write() {
            *flag = false;
        }
        if !source.runtime_current() {
            if requested {
                crate::features::notice::show(
                    app,
                    "The machine or session changed. Refresh to continue.",
                );
            }
            return;
        }
        match result {
            Ok(rows) => snapshot.set(Some(Snapshot { source, rows })),
            Err(_) if requested => {
                crate::features::notice::show(app, "Couldn't refresh paired devices.")
            }
            Err(_) => {}
        }
    });
}

/// The paired-device list's signals, shared by the phone and wide pages.
#[derive(Clone, Copy)]
struct Owner {
    snapshot: Signal<Option<Snapshot>>,
    busy: Signal<bool>,
    generation: Signal<Edit>,
}

pub(crate) fn use_pairing_expiry(pairing: Signal<Option<PairingTicket>>) -> bool {
    let mut clock = use_signal(frame::now);
    let mut timer = use_signal(|| None::<Task>);
    use_effect(move || {
        if let Some(previous) = *timer.peek() {
            previous.cancel();
        }
        let end = pairing.read().as_ref().map(|offer| offer.copy_until_ms);
        timer.set(end.map(|end| {
            spawn(async move {
                loop {
                    let now = frame::now();
                    let remaining_ms = end - now;
                    if remaining_ms <= 0.0 {
                        clock.set(now);
                        break;
                    }
                    futures_timer::Delay::new(Duration::from_millis(remaining_ms.ceil() as u64))
                        .await;
                }
            })
        }));
    });
    let now = clock().max(frame::now());
    pairing
        .read()
        .as_ref()
        .is_some_and(|offer| now >= offer.copy_until_ms)
}

/// Asks the selected machine for a one-time pairing ticket.
pub(crate) fn pair(
    app: Signal<AppState>,
    mut pairing: Signal<Option<PairingTicket>>,
    mut pairing_busy: Signal<bool>,
) {
    if *pairing_busy.peek() {
        return;
    }
    let source = run_view::capture(app);
    pairing_busy.set(true);
    spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            let endpoint = source.endpoint()?;
            // The daemon enforces its own expiry. Start the local countdown
            // before sending so network delay can't extend it.
            let copy_until_ms = frame::now() + PAIRING_OFFER_LIFETIME_SECONDS as f64 * 1_000.0;
            let offer = endpoint.create_pairing_offer().await?;
            source.revalidate_runtime().await?;
            Ok::<_, kanto_client::connection::ClientError>((offer.ticket, copy_until_ms))
        }
        .await;
        pairing_busy.set(false);
        if !source.runtime_current() {
            return;
        }
        match result {
            Ok((ticket, copy_until_ms)) => pairing.set(Some(PairingTicket {
                source,
                ticket,
                copy_until_ms,
            })),
            Err(_) => crate::features::notice::show(app, "Couldn't create a pairing ticket."),
        }
    });
}

/// Revokes one device, if the list still shows it enabled, then reads the list again.
fn revoke(
    app: Signal<AppState>,
    device: &PairedDevice,
    owner: Owner,
    mut pending: Signal<Option<PairedDevice>>,
) {
    let Owner {
        mut snapshot,
        mut busy,
        mut generation,
    } = owner;
    if *busy.peek() {
        return;
    }
    let Some(saved) = snapshot
        .peek()
        .clone()
        .filter(|s| s.source.runtime_current())
    else {
        return;
    };
    if !saved
        .rows
        .iter()
        .any(|row| row.id == device.id && row.enabled && row.endpoint_id == device.endpoint_id)
    {
        return;
    }
    let source = saved.source.clone();
    let id = device.id.clone();
    let ticket = Edit::default();
    generation.set(ticket.clone());
    busy.set(true);
    pending.set(None);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            let result = source
                .connection
                .endpoint
                .as_ref()
                .map_err(Clone::clone)?
                .revoke_device(id)
                .await;
            source.revalidate_runtime().await?;
            result
        }
        .await;
        if !generation.try_peek().is_ok_and(|g| *g == ticket) {
            return;
        }
        if let Ok(mut flag) = busy.try_write() {
            *flag = false;
        }
        if !source.runtime_current() {
            return;
        }
        snapshot.set(None);
        match result {
            Ok(true) => {
                refresh(app, snapshot, busy, generation, false);
            }
            Ok(false) => crate::features::notice::show(app, "Could not revoke access. Refresh to see whether this device is already revoked or unavailable."),
            Err(_) => crate::features::notice::show(app, "Couldn't confirm the removal. Refresh to check."),
        }
    });
}

/// Paired devices on the Machines page, read on open and after revocation.
/// Wide: a row's menu revokes after a confirm. Phone: a row opens a sheet whose
/// one red button is the confirm step.
#[component]
pub(super) fn PairedDevices(
    app: Signal<AppState>,
    active: bool,
    #[props(default)] compact: bool,
) -> Element {
    use super::kit::{MenuItem, MoreMenu, SkAddRow, SkIcon, SkRow};
    let snapshot = use_signal(|| None::<Snapshot>);
    let busy = use_signal(|| false);
    let generation = use_signal(Edit::default);
    let mut attempted = use_signal(|| false);
    let mut pending = use_signal(|| None::<PairedDevice>);
    let mut pairing = use_signal(|| None::<PairingTicket>);
    let pairing_busy = use_signal(|| false);
    let expired = use_pairing_expiry(pairing);
    let owner = Owner {
        snapshot,
        busy,
        generation,
    };
    use_effect(use_reactive!(|active| {
        if !active {
            attempted.set(false);
        } else if !*attempted.peek() {
            attempted.set(true);
            refresh(app, snapshot, busy, generation, false);
        }
    }));
    let current = snapshot().filter(|s| s.source.runtime_current());
    let pending_current = pending().filter(|device| {
        active
            && current.as_ref().is_some_and(|s| {
                s.rows.iter().any(|row| {
                    row.id == device.id && row.enabled && row.endpoint_id == device.endpoint_id
                })
            })
    });
    let add = move |_| {
        if active {
            pair(app, pairing, pairing_busy);
        }
    };
    rsx! {
        section { aria_label: "Paired clients",
            div { class: "sk-section-head",
                h2 { "Paired devices" }
                if !compact {
                    Button { r#type: "button", class: "sk-icon-btn", aria_label: "Refresh", title: "Refresh", disabled: busy(),
                        onclick: move |_| if active { refresh(app, snapshot, busy, generation, true); },
                        SkIcon { name: "refresh", size: 15 } }
                }
            }
            div { class: "sk-card",
                if let Some(snapshot) = current {
                    for device in snapshot.rows.iter().cloned() {
                        if !device.enabled {
                            SkRow { key: "{device.id}", title: device.name.clone(), icon: "laptop",
                                end: rsx! { span { class: "sk-chip", "Revoked" } } }
                        } else if compact {
                            SkRow { key: "{device.id}", title: device.name.clone(), icon: "laptop",
                                onclick: { let device = device.clone(); move |_| if active { pending.set(Some(device.clone())); } } }
                        } else {
                            SkRow { key: "{device.id}", title: device.name.clone(), icon: "laptop",
                                end: rsx! {
                                    MoreMenu { label: format!("More for {}", device.name), disabled: busy(),
                                        items: vec![MenuItem::new("revoke", "Revoke access").icon("trash").danger()],
                                        on_pick: { let device = device.clone(); move |_| if active { crate::primitives::focus::current().remember(); pending.set(Some(device.clone())); } } }
                                } }
                        }
                    }
                    if snapshot.rows.is_empty() { p { class: "sk-empty-line", "No paired devices yet" } }
                }
                SkAddRow { label: if pairing_busy() { "Creating…" } else { "Add device" }, disabled: !active || pairing_busy() || busy(), on_click: add }
            }
        }
        if let Some(offer) = pairing().filter(|offer| active && offer.source.runtime_current()) {
            crate::features::dialogs::SettingsDialog { title: if compact { "Add a device" } else { "Add device" }, desktop: !compact, sheet: compact,
                on_close: move |_| pairing.set(None),
                footer: (compact && !expired).then(|| rsx! {
                    span { class: "grow" }
                    crate::components::shared::copy_button::CopyButton { content: offer.ticket.clone(), copy_until_ms: offer.copy_until_ms, label: "Copy code", copied_label: "Copied", show_label: true, class: "sk-btn" }
                }),
                div { class: "sk-form",
                    if expired {
                        p { role: "status", class: "sk-note", "This pairing code expired." }
                        div { class: "sk-toolbar",
                            Button { r#type: "button", class: "sk-btn", onclick: move |_| {
                                pairing.set(None);
                                pair(app, pairing, pairing_busy);
                            }, "Create a new code" }
                        }
                    } else if compact {
                        code { class: "sk-code sk-pair-code", aria_label: "Pairing code", "{offer.ticket}" }
                    } else {
                        div { class: "sk-field",
                            span { "Pairing code" }
                            span { class: "sk-field-hint", "Paste it on the new device" }
                            div { class: "sk-field-pair",
                                Input { class: "sk-input mono", readonly: true, aria_label: "Pairing code", value: offer.ticket.clone() }
                                crate::components::shared::copy_button::CopyButton { content: offer.ticket.clone(), copy_until_ms: offer.copy_until_ms, label: "Copy", copied_label: "Copied", show_label: true, class: "sk-btn" }
                            }
                        }
                    }
                }
            }
        }
        if compact {
            if let Some(device) = pending_current {
                crate::features::dialogs::SettingsDialog { title: device.name.clone(), sheet: true, on_close: move |_| pending.set(None),
                    footer: rsx! {
                        Button { r#type: "button", class: "sk-btn danger grow", disabled: busy(),
                            onclick: move |_| if active { revoke(app, &device, owner, pending); }, "Revoke access" }
                    },
                    p { class: "sk-note", "It has to pair again to reconnect. Its chats stay." }
                }
            }
        } else {
            crate::primitives::motion::Presented { open: pending_current.is_some(),
                if let Some(device) = pending_current {
                    crate::features::dialogs::ConfirmSettingsActionDialog {
                        title: format!("Revoke {}?", device.name),
                        description: "It has to pair again to reconnect. Its chats stay.".to_owned(),
                        action: "Revoke".to_owned(),
                        on_cancel: move |_| { pending.set(None); crate::primitives::focus::current().restore(); },
                        on_confirm: move |_| if active { revoke(app, &device, owner, pending); },
                    }
                }
            }
        }
    }
}
