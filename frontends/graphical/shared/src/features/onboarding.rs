//! Before the first sign-in: the machine's setup code and its first account.
use crate::components::shared::icons::KantoMark;
use crate::primitives::controls::{Button, Div, Header, Input, Section};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::identity::InitializeRuntimeRequest;

#[component]
pub(crate) fn FirstRunOnboarding(
    #[props(default)] on_complete: EventHandler<()>,
    #[props(default)] identity_actions: Option<Element>,
    #[props(default)] identity_blocked: bool,
) -> Element {
    let mut step = use_signal(|| SetupStep::Initialization);
    let mut initialization_token = use_signal(String::new);
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut repeated_password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let phone = !crate::routes::use_wide_layout();

    let password_matches = !password().is_empty() && password() == repeated_password();
    let can_create_admin =
        username().trim().len() >= 2 && password().len() >= 10 && password_matches;
    let (title, line) = match step() {
        SetupStep::Initialization => (
            "Enter your setup code",
            "Find it in the file initialization-token in the Kanto data folder. The startup log shows the full path.",
        ),
        SetupStep::Administrator => ("Create your account", "This first account is the admin."),
    };
    // Before anyone signs in: the machine's setup code, then its first account.
    // The rest of setup runs after sign-in (features::setup).
    rsx! {
        style { dangerous_inner_html: crate::features::setup::STYLE }
        Div { class: if phone { "sc phone" } else { "sc" }, role: "main", aria_label: "Setup",
            Header { class: "sc-top",
                span { class: "sc-brand", span { class: "grid size-[22px] place-items-center [&_svg]:size-[22px]", KantoMark {} } span { "Kanto" } }
            }
            Div { class: "sc-main",
                Section { class: "sc-col",
                    if let Some(actions) = identity_actions { {actions} }
                    Div { class: "sc-head", h1 { "{title}" } p { class: "sc-line", "{line}" } }
                    match step() {
                        SetupStep::Initialization => rsx! {
                            label { class: "sc-path",
                                span { class: "sc-label", "Setup code" }
                                Input {
                                    class: "sc-input",
                                    autofocus: true,
                                    autocomplete: "off",
                                    r#type: "password",
                                    value: "{initialization_token}",
                                    onmounted: move |event: MountedEvent| crate::platform::input::restore_value(event, initialization_token),
                                    placeholder: "kanto…",
                                    oninput: move |event: FormEvent| { error.set(None); initialization_token.set(event.value()); },
                                }
                            }
                        },
                        SetupStep::Administrator => rsx! {
                            Div { class: "sc-stack",
                                label { class: "sc-path",
                                    span { class: "sc-label", "Username" }
                                    Input { class: "sc-input", autocomplete: "username", value: "{username}", onmounted: move |event: MountedEvent| crate::platform::input::restore_value(event, username), oninput: move |event: FormEvent| username.set(event.value()) }
                                }
                                label { class: "sc-path",
                                    span { class: "sc-label", "Password" }
                                    Input { class: "sc-input", r#type: "password", autocomplete: "new-password", value: "{password}", onmounted: move |event: MountedEvent| crate::platform::input::restore_value(event, password), oninput: move |event: FormEvent| password.set(event.value()) }
                                    small { class: "sc-label", "At least 10 characters" }
                                }
                                label { class: "sc-path",
                                    span { class: "sc-label", "Repeat password" }
                                    Input { class: "sc-input", r#type: "password", autocomplete: "new-password", value: "{repeated_password}", onmounted: move |event: MountedEvent| crate::platform::input::restore_value(event, repeated_password), oninput: move |event: FormEvent| repeated_password.set(event.value()) }
                                    if !repeated_password().is_empty() && !password_matches {
                                        small { class: "sc-label", "Passwords don’t match" }
                                    }
                                }
                            }
                        },
                    }
                }
            }
            footer { class: "sc-foot",
                Div { class: "sc-foot-in",
                    if step() == SetupStep::Administrator {
                        Button { r#type: "button", class: "sc-text-button sc-back", disabled: busy(), onclick: move |_| { error.set(None); step.set(SetupStep::Initialization); }, "Back" }
                    }
                    span { class: "sc-grow" }
                    if !identity_blocked {
                        if let Some(message) = error() { SetupFeedback { message } }
                    }
                    match step() {
                        SetupStep::Initialization => rsx! {
                            Button {
                                r#type: "button",
                                class: "sc-primary",
                                disabled: initialization_token().trim().is_empty(),
                                onclick: move |_| { error.set(None); step.set(SetupStep::Administrator); },
                                "Continue"
                            }
                        },
                        SetupStep::Administrator => rsx! {
                            Button {
                                r#type: "button",
                                class: "sc-primary",
                                disabled: busy() || identity_blocked || !can_create_admin,
                                onclick: move |_| {
                                    busy.set(true);
                                    error.set(None);
                                    let request = InitializeRuntimeRequest {
                                        initialization_token: initialization_token(), username: username(), password: password(),
                                    };
                                    #[cfg(target_arch = "wasm32")]
                                    let operation = crate::features::browser_identity::initialize(request);
                                    #[cfg(not(target_arch = "wasm32"))]
                                    let operation = async move {
                                        let connection = crate::features::session::current_endpoint()?;
                                        use kanto_client::identity::CookieIdentityConnection;
                                        connection.initialize(request).await.map(|_| ())
                                    };
                                    spawn(async move {
                                        let done = finish_setup(operation.await, error, [password, repeated_password, initialization_token], step);
                                        busy.set(false);
                                        if done {
                                            on_complete.call(());
                                        }
                                    });
                                },
                                if busy() { "Creating…" } else { "Create account" }
                            }
                        },
                    }
                }
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupStep {
    Initialization,
    Administrator,
}

pub(crate) fn setup_error(_: impl std::fmt::Display) -> String {
    "Couldn’t set up. Check your details and try again.".into()
}

/// True when the account was made; a failure keeps what was typed.
fn finish_setup(
    result: Result<(), ClientError>,
    mut error: Signal<Option<String>>,
    secrets: [Signal<String>; 3],
    mut step: Signal<SetupStep>,
) -> bool {
    match result {
        Ok(()) => {
            for mut secret in secrets {
                secret.set(String::new());
            }
            error.set(None);
            true
        }
        Err(ClientError::Unauthorized | ClientError::Rejected(401)) => {
            step.set(SetupStep::Initialization);
            error.set(Some("That setup code didn’t work.".into()));
            false
        }
        Err(failure) => {
            error.set(Some(setup_error(failure)));
            false
        }
    }
}

#[component]
fn SetupFeedback(message: String) -> Element {
    rsx! { p { class: "sc-fail", role: "alert", "{message}" } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_failure_renders_safely_without_clearing_entered_fields() {
        fn form() -> Element {
            let username = use_signal(|| "alice".to_owned());
            let password = use_signal(|| "keep this password".to_owned());
            let repeat = use_signal(|| "keep this password".to_owned());
            let token = use_signal(|| "keep this code".to_owned());
            let step = use_signal(|| SetupStep::Administrator);
            let error = use_signal(|| None::<String>);
            use_hook(move || {
                finish_setup(
                    Err(ClientError::Refused {
                        status: 422,
                        message: "private server sentinel".into(),
                    }),
                    error,
                    [password, repeat, token],
                    step,
                )
            });
            assert_eq!(repeat(), password());
            assert_eq!(token(), "keep this code");
            assert!(step() == SetupStep::Administrator);
            assert_eq!(
                error().as_deref(),
                Some("Couldn’t set up. Check your details and try again.")
            );
            rsx! {
                Input { value: username() }
                Input { r#type: "password", value: password() }
                SetupFeedback { message: error().unwrap() }
            }
        }
        let mut dom = VirtualDom::new(form);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("set up. Check your details and try again."),
            "{html}"
        );
        assert!(!html.contains("private server sentinel"));
        assert!(html.contains("alice") && html.contains("keep this password"));
        assert_eq!(html.matches("role=\"alert\"").count(), 1);
    }
}
