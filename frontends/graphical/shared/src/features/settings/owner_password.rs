//! Owner password for browser sign-in from another machine. This computer signs
//! in without one; the password only matters to a browser elsewhere.
use crate::{
    features::run_view::{self, Source},
    models::AppState,
    primitives::controls::{Button, Input},
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, identity::IdentityConnection};
use kanto_frontend_shared::presentation::owner_password::{
    check_new_password, save_failure_message, SaveFailure, UNREADABLE,
};

/// Finish one status read before allowing another read or a save.
fn read_status(
    source: Source,
    mut has_password: Signal<Option<(Source, bool)>>,
    mut unreadable: Signal<bool>,
    mut attempted: Signal<bool>,
    mut reading: Signal<bool>,
    open: Option<Signal<bool>>,
) {
    if *reading.peek() {
        return;
    }
    reading.set(true);
    attempted.set(true);
    source.clone().spawn(async move {
        let status = source
            .verified_runtime_status()
            .await
            .map(|status| status.has_password);
        let Ok(mut pending) = reading.try_write() else {
            return;
        };
        *pending = false;
        drop(pending);
        match status {
            Ok(value) => {
                if let Ok(mut flag) = has_password.try_write() {
                    *flag = Some((source.clone(), value));
                }
                if let Ok(mut flag) = unreadable.try_write() {
                    *flag = false;
                }
                if let Some(mut editing) = open {
                    if let Ok(mut flag) = editing.try_write() {
                        *flag = true;
                    }
                }
            }
            Err(_) => {
                if let Ok(mut flag) = has_password.try_write() {
                    *flag = None;
                }
                if let Ok(mut flag) = unreadable.try_write() {
                    *flag = true;
                }
                if let Ok(mut flag) = attempted.try_write() {
                    *flag = false;
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn save(
    source: Source,
    current: Option<String>,
    next: String,
    mut busy: Signal<bool>,
    mut editing: Signal<bool>,
    mut has_password: Signal<Option<(Source, bool)>>,
    unreadable: Signal<bool>,
    attempted: Signal<bool>,
    reading: Signal<bool>,
    mut current_field: Signal<String>,
    mut next_field: Signal<String>,
    mut repeat_field: Signal<String>,
) {
    source.clone().spawn(async move {
        let result: Result<(), ClientError> = async {
            source.revalidate_runtime().await?;
            let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
            let result = endpoint.set_password(next, current).await;
            source.revalidate_runtime().await?;
            result
        }
        .await;
        if let Ok(mut flag) = busy.try_write() {
            *flag = false;
        }
        match result {
            Ok(()) => {
                if let Ok(mut flag) = has_password.try_write() {
                    *flag = Some((source.clone(), true));
                }
                if let Ok(mut flag) = editing.try_write() {
                    *flag = false;
                }
                for field in [&mut current_field, &mut next_field, &mut repeat_field] {
                    if let Ok(mut value) = field.try_write() {
                        value.clear();
                    }
                }
            }
            Err(error) => {
                // A refused save may mean another client changed the password: read the
                // status again, so the form asks for the current password when it must.
                read_status(
                    source.clone(),
                    has_password,
                    unreadable,
                    attempted,
                    reading,
                    None,
                );
                // The server answers 401 for a wrong current password, which the
                // client reports as Unauthorized, and 429 when guessing is limited.
                let failure = match error {
                    ClientError::Unauthorized => SaveFailure::WrongCurrent,
                    ClientError::Rejected(429) => SaveFailure::TooManyAttempts,
                    ClientError::Forbidden => SaveFailure::NotOwner,
                    _ => SaveFailure::Other,
                };
                crate::features::notice::show(source.app, save_failure_message(failure));
            }
        }
    });
}

/// The owner password as one row on the Machines page; the fields open in a
/// dialog, or a sheet on the phone where the row itself opens it (Set / Not set).
#[component]
pub(super) fn OwnerPassword(
    app: Signal<AppState>,
    active: bool,
    #[props(default)] compact: bool,
) -> Element {
    use super::kit::SkRow;
    let has_password = use_signal(|| None::<(Source, bool)>);
    let unreadable = use_signal(|| false);
    let mut open_requested = use_signal(|| false);
    let mut editing = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let reading = use_signal(|| false);
    let mut current = use_signal(String::new);
    let mut next = use_signal(String::new);
    let mut repeat = use_signal(String::new);
    let attempted = use_signal(|| false);
    use_effect(use_reactive!(|active| {
        if active && !*attempted.peek() {
            read_status(
                run_view::capture(app),
                has_password,
                unreadable,
                attempted,
                reading,
                None,
            );
        }
    }));
    use_effect(use_reactive!(|active| {
        if !active {
            open_requested.set(false);
        } else if open_requested() && !reading() {
            open_requested.set(false);
            if has_password.peek().is_some() {
                editing.set(true);
            }
        }
    }));
    let set = has_password.read().as_ref().map(|(_, set)| *set);
    let mut open = move || {
        if !active || *busy.peek() || *reading.peek() {
            return;
        }
        open_requested.set(true);
        // Another client may have set a password since this page loaded.
        read_status(
            run_view::capture(app),
            has_password,
            unreadable,
            attempted,
            reading,
            None,
        );
    };
    let mut close = move || {
        if busy() {
            return;
        }
        editing.set(false);
        for mut field in [current, next, repeat] {
            field.set(String::new());
        }
    };
    let meta = "For signing in from a browser on another machine";
    let row = if compact {
        let value = match set {
            Some(true) => "Set",
            Some(false) => "Not set",
            None => "",
        };
        rsx! {
            SkRow { title: "Owner password", icon: "key", meta: meta.to_owned(), value: value.to_owned(), disabled: reading() || busy() || editing(),
                onclick: move |()| open() }
        }
    } else {
        rsx! {
            SkRow { title: "Owner password", meta: meta.to_owned(),
                end: rsx! {
                    Button { r#type: "button", class: "sk-btn", disabled: reading() || busy() || editing(),
                        onclick: move |_| open(),
                        if set == Some(true) { "Change password" } else { "Set password" }
                    }
                }
            }
        }
    };
    rsx! {
        {row}
        if unreadable() && !editing() { p { role: "alert", class: "sk-alert", "{UNREADABLE}" } }
        if active && editing() {
            crate::features::dialogs::SettingsDialog { title: if set == Some(true) { "Change password" } else { "Set password" }, desktop: !compact, sheet: compact, blocked: busy(),
                on_close: move |_| close(),
                footer: rsx! {
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn", disabled: busy(), onclick: move |_| close(), "Cancel" }
                    Button { r#type: "button", class: "sk-btn primary", disabled: busy() || reading(),
                        onclick: move |_| {
                            if *busy.peek() || *reading.peek() { return; }
                            let verified = has_password.peek().clone()
                                .filter(|(source, _)| source.runtime_current());
                            let Some((source, replacing)) = verified else {
                                read_status(run_view::capture(app), has_password, unreadable, attempted, reading, None);
                                return;
                            };
                            let (current_value, next_value, repeat_value) = (current(), next(), repeat());
                            if let Err(text) = check_new_password(&next_value, &repeat_value) {
                                crate::features::notice::show(app, text);
                                return;
                            }
                            busy.set(true);
                            save(source, replacing.then_some(current_value), next_value, busy, editing, has_password, unreadable, attempted, reading, current, next, repeat);
                        },
                        if busy() { "Saving…" } else if set.is_none() { "Retry" } else { "Save" }
                    }
                },
                div { class: "sk-form",
                    if set == Some(true) {
                        label { class: "sk-field", span { "Current password" }
                            Input { class: "sk-input", r#type: "password", autocomplete: "current-password", value: current(), oninput: move |event: FormEvent| current.set(event.value()) }
                        }
                    }
                    label { class: "sk-field", span { "New password" }
                        Input { class: "sk-input", r#type: "password", autocomplete: "new-password", value: next(), oninput: move |event: FormEvent| next.set(event.value()) }
                    }
                    label { class: "sk-field", span { "Repeat new password" }
                        Input { class: "sk-input", r#type: "password", autocomplete: "new-password", value: repeat(), oninput: move |event: FormEvent| repeat.set(event.value()) }
                    }
                    if unreadable() { p { role: "alert", class: "sk-alert", "{UNREADABLE}" } }
                }
            }
        }
    }
}
