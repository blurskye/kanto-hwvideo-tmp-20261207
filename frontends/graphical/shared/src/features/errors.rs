//! One dialog style for failed actions; one session warning per mounted app.
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::browser::BrowserError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Close,
    Retry,
    Reload,
    SignIn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Error {
    pub title: String,
    pub message: String,
    pub details: Option<String>,
    pub action: Action,
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self {
            title: "Couldn't use the browser".into(),
            message,
            details: None,
            action: Action::Close,
        }
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl Error {
    pub(crate) fn client(error: &ClientError) -> Self {
        let (title, action) = match error {
            ClientError::StaleContext => ("Reload Kanto", Action::Reload),
            ClientError::Unauthorized => ("Sign in to continue", Action::SignIn),
            ClientError::Offline => ("Couldn't connect", Action::Retry),
            _ => ("Couldn't use the browser", Action::Retry),
        };
        Self {
            title: title.into(),
            message: match error {
                ClientError::StaleContext => "Reload to continue.",
                ClientError::Offline => "Couldn't reach Kanto.",
                _ => client_message(error, "Couldn't finish the browser action."),
            }
            .into(),
            details: None,
            action,
        }
    }

    pub(crate) fn browser(error: &BrowserError) -> Self {
        let (title, action) = match error {
            BrowserError::Unavailable { .. } => ("Couldn't open the browser", Action::Retry),
            BrowserError::UnknownOutcome { .. } => ("Check the browser", Action::Close),
            BrowserError::Failed { .. } => ("Couldn't load the page", Action::Retry),
            BrowserError::Unauthorized => return Self::client(&ClientError::Unauthorized),
            _ => ("Couldn't use the browser", Action::Close),
        };
        Self {
            title: title.into(),
            message: "Couldn't finish the browser action.".into(),
            details: None,
            action,
        }
    }
}

/// Only typed failures go through this mapping; local guidance stays with its caller.
pub(crate) fn client_message(error: &ClientError, failure: &'static str) -> &'static str {
    match error {
        ClientError::Unauthorized => "Sign in to continue",
        _ => failure,
    }
}

#[derive(Clone, Debug, Default)]
struct SessionErrors {
    shown: bool,
    current: Option<Error>,
}
impl SessionErrors {
    fn report(&mut self, error: &ClientError) -> bool {
        if !matches!(error, ClientError::Unauthorized | ClientError::StaleContext) {
            return false;
        }
        let error = Error::client(error);
        if self.shown {
            return self.current.as_ref() == Some(&error);
        }
        self.shown = true;
        self.current = Some(error);
        true
    }
}

pub(crate) fn provide() {
    use_context_provider(|| Signal::new(SessionErrors::default()));
}

/// Returns true when the root dialog owns this error instead of the feature.
pub(crate) fn session(error: &ClientError) -> bool {
    if !matches!(error, ClientError::Unauthorized | ClientError::StaleContext) {
        return false;
    }
    let Some(mut errors) = try_consume_context::<Signal<SessionErrors>>() else {
        return false;
    };
    let owned = errors.write().report(error);
    owned
}

#[component]
pub(crate) fn InlineError(message: String) -> Element {
    rsx! { "{message}" }
}

#[component]
pub(crate) fn Host() -> Element {
    let mut errors = use_context::<Signal<SessionErrors>>();
    let error = errors.read().current.clone();
    rsx! {
        if let Some(error) = error {
            ErrorDialog { error, on_close: move |_| errors.write().current = None, on_retry: move |_| {} }
        }
    }
}

#[component]
pub(crate) fn ErrorDialog(
    error: Error,
    on_close: EventHandler<()>,
    on_retry: EventHandler<()>,
) -> Element {
    let action = error.action;
    rsx! {
        super::dialogs::SettingsDialog { title: error.title, on_close,
            p { class: "m-0 text-sm leading-6 text-kanto-secondary", "{error.message}" }
            Div { class: "mt-5 flex justify-end gap-2",
                Button { class: "kanto-button", autofocus: true, onclick: move |_| on_close.call(()), "Close" }
                if action == Action::Retry || (cfg!(target_arch = "wasm32") && action != Action::Close) {
                    Button { class: "kanto-button", onclick: move |_| match action {
                        Action::Retry => { on_close.call(()); on_retry.call(()); }
                        Action::Reload | Action::SignIn => {
                            #[cfg(target_arch = "wasm32")]
                            if let Some(window) = web_sys::window() {
                                if action == Action::Reload { let _ = window.location().reload(); }
                                else { let _ = window.location().set_href("/"); }
                            }
                        },
                        Action::Close => on_close.call(()),
                    },
                        match action { Action::Retry => "Try again", Action::Reload => "Reload", Action::SignIn => "Sign in", Action::Close => "Close" }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_errors_show_once_with_the_right_action() {
        let mut errors = SessionErrors::default();
        assert!(!errors.report(&ClientError::Offline));
        assert!(errors.current.is_none());
        assert!(!errors.shown);
        assert!(errors.report(&ClientError::StaleContext));
        assert!(errors.report(&ClientError::StaleContext));
        assert_eq!(errors.current.as_ref().unwrap().action, Action::Reload);
        assert!(!errors.report(&ClientError::Unauthorized));
        assert_eq!(errors.current.as_ref().unwrap().action, Action::Reload);
        errors.current = None;
        assert!(!errors.report(&ClientError::StaleContext));
        assert!(!errors.report(&ClientError::Unauthorized));
        assert!(errors.current.is_none());
        let mut errors = SessionErrors::default();
        assert!(errors.report(&ClientError::Unauthorized));
        assert_eq!(errors.current.unwrap().action, Action::SignIn);
    }
    #[test]
    fn action_dialogs_hide_transport_and_browser_details() {
        fn view() -> Element {
            crate::primitives::focus::provide();
            rsx! {
                ErrorDialog {
                    error: Error::client(&ClientError::Rejected(500)),
                    on_close: move |_| {}, on_retry: move |_| {},
                }
                ErrorDialog {
                    error: Error::browser(&BrowserError::Failed { detail: "PRIVATE_SENTINEL 500".into() }),
                    on_close: move |_| {}, on_retry: move |_| {},
                }
            }
        }
        let mut dom = VirtualDom::new(view);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("Couldn&#39;t finish the browser action."),
            "{html}"
        );
        assert!(!html.contains("reach Kanto"));
        assert_eq!(
            Error::client(&ClientError::Offline).message,
            "Couldn't reach Kanto."
        );
        assert!(!html.contains("PRIVATE_SENTINEL") && !html.contains("Rejected(500)"));
        assert!(!html.contains("<details") && !html.contains("Copy details"));
        let error = Error::browser(&BrowserError::Unavailable {
            detail: "PRIVATE_SENTINEL".into(),
        });
        assert_eq!(error.title, "Couldn't open the browser");
        assert_eq!(error.action, Action::Retry);
        assert!(error.details.is_none());
    }

    #[test]
    fn inline_errors_preserve_local_guidance() {
        fn view() -> Element {
            rsx! { InlineError { message: "Finish typing before leaving this chat." } }
        }
        let mut dom = VirtualDom::new(view);
        dom.rebuild_in_place();
        assert!(dioxus::ssr::render(&dom).contains("Finish typing before leaving this chat."));
    }

    #[test]
    fn local_dialog_messages_are_preserved() {
        let message = "Finish typing before leaving this chat.";
        assert_eq!(Error::from(message).message, message);
    }
}
