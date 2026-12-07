//! The Call control and its sheet. The sheet root is a `Div` with dialog semantics, so focus
//! ownership traps Tab inside it, makes the composer behind it inert, moves initial focus to the
//! primary control and restores focus when the sheet closes. Each control calls an action; this
//! module keeps no call state of its own.
use super::{
    actions,
    state::{Call, Consent, Phase, Turn},
    VoiceCall,
};
use crate::{
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::{html::input_data::MouseButton, prelude::*};
use kanto_contracts::conversations::calls::CallEndReason;

/// The call sheet while it is open. A call starts from the composer's send button when nothing is
/// typed, or from the phone drawer's Call. `compact` selects the bottom-sheet layout.
#[component]
pub(crate) fn CallControls(app: Signal<AppState>, compact: bool) -> Element {
    let voice = use_hook(try_consume_context::<VoiceCall>);
    use_effect(move || {
        // Any app change may move the call's chat, machine, project or session.
        let _ = app.read();
        if let Some(voice) = voice {
            actions::settle_if_left(voice);
        }
    });
    let Some(voice) = voice else {
        return rsx! {};
    };
    let (open, phase, error, notice, consent) = {
        let state = voice.state.read();
        (
            state.open,
            state.phase.clone(),
            state.error.clone(),
            state.notice.clone(),
            state.consent.clone(),
        )
    };
    let holding = matches!(voice.state.peek().turn, Turn::Holding { .. });
    let body = phase_body(voice, app, &phase, consent.as_ref());
    let layout = if compact {
        "kanto-call-sheet kanto-call-sheet--compact"
    } else {
        "kanto-call-sheet kanto-call-sheet--wide"
    };
    rsx! {
        style { {include_str!("style.css")} }
        if open {
            Div {
                class: layout,
                role: "dialog",
                aria_modal: "true",
                aria_label: "Call",
                onkeydown: move |event: KeyboardEvent| {
                    // Escape only hides the sheet. A held press is never cut off by it.
                    if event.key() == Key::Escape && !holding {
                        actions::close(voice);
                    }
                },
                onkeyup: move |event: KeyboardEvent| {
                    // Space is released on the sheet, a stable ancestor, so the release is seen
                    // even after focus has moved inside the sheet.
                    if event.key() == Key::Character(" ".into()) {
                        event.prevent_default();
                        actions::release(voice, None);
                    }
                },
                Div { class: "kanto-call-card",
                    header { class: "kanto-call-head",
                        h2 { "Call" }
                        Button {
                            autofocus: no_primary_control(&phase),
                            onclick: move |_| actions::close(voice),
                            "Close"
                        }
                    }
                    {body}
                    if let Some(text) = error {
                        p { class: "kanto-call-error", "role": "alert", "{text}" }
                    }
                    if let Some(text) = notice {
                        p { class: "kanto-call-notice", "role": "status", "{text}" }
                    }
                }
            }
        }
    }
}

/// Phases without a control of their own move initial focus to Close.
fn no_primary_control(phase: &Phase) -> bool {
    matches!(phase, Phase::Checking | Phase::Starting | Phase::Ending)
}

/// The sheet body for one phase. Each control calls an action; none holds state.
fn phase_body(
    voice: VoiceCall,
    app: Signal<AppState>,
    phase: &Phase,
    consent: Option<&Consent>,
) -> Element {
    match phase {
        Phase::Idle => start_body(voice, app, None, consent),
        Phase::Ended(reason) => start_body(voice, app, reason.map(ended_text), consent),
        Phase::Checking => rsx! {
            crate::components::shared::loading::Loading { label: "Checking the call" }
        },
        Phase::Starting => rsx! {
            p { class: "kanto-call-status", "Starting the call…" }
        },
        Phase::Ending => rsx! {
            p { class: "kanto-call-status", "Ending the call…" }
        },
        Phase::Unresolved => rsx! {
            p { class: "kanto-call-status", "The call is not confirmed yet." }
            div { class: "kanto-call-actions",
                Button {
                    autofocus: true,
                    onclick: move |_| actions::check(voice),
                    "Check again"
                }
                Button {
                    onclick: move |_| actions::try_again(voice),
                    "Try again"
                }
                Button {
                    onclick: move |_| actions::end_unconfirmed(voice),
                    "End call"
                }
            }
        },
        Phase::Live => {
            let state = voice.state.peek();
            live_body(voice, state.call.as_ref().unwrap(), &state.turn)
        }
    }
}

/// Start, with the saved consent shown before any request is made.
fn start_body(
    voice: VoiceCall,
    app: Signal<AppState>,
    ended: Option<&'static str>,
    consent: Option<&Consent>,
) -> Element {
    let may_start = consent.is_some_and(Consent::allows_call);
    let facts = match consent {
        Some(consent) => rsx! {
            ul { class: "kanto-call-facts",
                li { "Microphone: {on_off(consent.microphone)}" }
                li { "Provider upload: {on_off(consent.upload)}" }
                li { "Voice: {consent.voice}" }
            }
        },
        None => rsx! {
            crate::components::shared::loading::Loading { label: "Loading saved media settings" }
        },
    };
    rsx! {
        if let Some(text) = ended {
            p { class: "kanto-call-status", "{text}" }
        }
        {facts}
        Button {
            class: "kanto-call-primary",
            autofocus: may_start,
            disabled: !may_start,
            onclick: move |_| actions::start(app, voice),
            "Start call"
        }
    }
}

/// The live call: push to talk, the state of its turn, and the way out.
fn live_body(voice: VoiceCall, call: &Call, turn: &Turn) -> Element {
    let holding = matches!(turn, Turn::Holding { .. });
    let (line, can_hold) = match turn {
        Turn::Quiet => ("Hold to talk.", true),
        Turn::Holding { .. } => ("Listening. Release to send.", true),
        Turn::Sending { .. } => ("Sending…", false),
        Turn::Unconfirmed { .. } => ("This turn is not confirmed.", false),
    };
    let unconfirmed = matches!(turn, Turn::Unconfirmed { .. });
    let view = call.view.as_ref().unwrap();
    let facts = format!("{} · {}", view.model, view.voice);
    let hold_label = if holding {
        "Release to send"
    } else {
        "Hold to talk"
    };
    rsx! {
        p { class: "kanto-call-facts", "{facts}" }
        p { class: "kanto-call-status", "{line}" }
        Button {
            class: "kanto-call-hold",
            id: "kanto-call-hold",
            autofocus: true,
            disabled: !can_hold,
            aria_pressed: holding,
            onpointerdown: move |event: PointerEvent| {
                if event.is_primary() && event.trigger_button() == Some(MouseButton::Primary) {
                    event.prevent_default();
                    actions::press(voice, Some(event.pointer_id()));
                }
            },
            onpointerup: move |event: PointerEvent| {
                if event.trigger_button() == Some(MouseButton::Primary) {
                    actions::release(voice, Some(event.pointer_id()));
                }
            },
            onpointerleave: move |event: PointerEvent| actions::release(voice, Some(event.pointer_id())),
            onpointercancel: move |event: PointerEvent| actions::cancel_pointer(voice, event.pointer_id()),
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Character(" ".into()) {
                    event.prevent_default();
                    if !event.is_auto_repeating() {
                        actions::press(voice, None);
                    }
                }
            },
            onblur: move |_| actions::cancel_hold(voice),
            "{hold_label}"
        }
        if unconfirmed {
            div { class: "kanto-call-actions",
                Button {
                    onclick: move |_| actions::resend(voice),
                    "Retry turn"
                }
                Button {
                    onclick: move |_| actions::discard(voice),
                    "Discard turn"
                }
            }
        }
        div { class: "kanto-call-actions",
            Button {
                class: "kanto-call-end",
                onclick: move |_| actions::hang_up(voice),
                "End call"
            }
        }
        p { class: "kanto-call-note", "Ending the call stops listening and playback. Work already running in this chat keeps going." }
    }
}

fn on_off(allowed: bool) -> &'static str {
    if allowed {
        "on"
    } else {
        "off"
    }
}

fn ended_text(reason: CallEndReason) -> &'static str {
    match reason {
        CallEndReason::HangUp => "You ended the call.",
        CallEndReason::Expired => "The call reached its time limit.",
        CallEndReason::Idle => "The call ended after a long pause.",
        CallEndReason::ProviderClosed => "The voice provider closed the call.",
        CallEndReason::RuntimeRestarted => "Kanto restarted on the computer, so the call ended.",
        CallEndReason::AuthorityRevoked => "Access to this call was revoked.",
        CallEndReason::TransportUnknown => "The connection ended unexpectedly.",
    }
}
