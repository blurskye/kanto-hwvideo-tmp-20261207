//! Starts the default browser profile as soon as a desktop app is signed in, so the first
//! page a person opens does not wait for the browser to start.
use super::operations::{self, Identity, Sessions, Ticket};
use crate::{features::workspace::Scope, models::AppState};
use dioxus::prelude::*;
use kanto_contracts::browser::BrowserSessionAction;
use std::rc::Rc;

#[component]
pub(crate) fn WarmBrowser(app: Signal<AppState>) -> Element {
    let endpoint = crate::features::session::current_endpoint();
    let sessions = use_hook(|| Rc::new(Sessions::default()));
    let identity = use_memo(move || Identity::capture(&app.read()));
    // Runs once per sign-in. Opening a running session only returns it, and a panel that
    // opens meanwhile waits for this start instead of starting a second browser.
    use_effect(move || {
        let identity = identity();
        let Some(scope) = Scope::capture(&app.peek()) else {
            return;
        };
        let Ok(client) = sessions.client(&endpoint, &scope, &identity) else {
            return;
        };
        spawn(async move {
            if scope.current(&app.peek()) && Identity::capture(&app.peek()) == identity {
                let ticket = Ticket {
                    client,
                    generation: 0,
                };
                let _ =
                    operations::session(&ticket, String::new(), BrowserSessionAction::Open).await;
            }
        });
    });
    VNode::empty()
}
