//! The owner's ad blocking settings, shared by the shield in the address box and
//! Settings › Browser so a change in one shows in the other at once. A change applies
//! at once and saves; a refused one says why in a toast and the saved settings return.
//! A list being added waits for the runtime, which downloads it first.
use crate::{
    features::{notice, session::Endpoint},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::browser_sessions::BrowserSessionConnection;
use kanto_contracts::browser::{
    BrowserAdblock, BrowserAdblockChange, BrowserPageShields, BrowserPageShieldsRequest,
    ChangeBrowserAdblock,
};

#[derive(Default)]
struct Store {
    settings: Option<BrowserAdblock>,
    /// Changes on their way. Their local effect stays until the last one lands.
    waiting: u32,
}

static STORE: GlobalSignal<Store> = Signal::global(Store::default);

/// The settings as last read or changed; reading them in a component follows them.
pub(crate) fn settings() -> Option<BrowserAdblock> {
    STORE.read().settings.clone()
}

/// Takes settings read or saved, unless a newer change is still on its way.
fn take(settings: BrowserAdblock) {
    let mut store = STORE.write();
    let newer = store
        .settings
        .as_ref()
        .is_none_or(|current| settings.revision >= current.revision);
    if store.waiting == 0 && newer {
        store.settings = Some(settings);
    }
}

/// Reads the settings into the store. A read that fails keeps what is shown.
pub(crate) async fn load(endpoint: &Endpoint) {
    if let Ok(Ok(settings)) = endpoint.browser_adblock().await {
        take(settings);
    }
}

/// What the ad blocker stopped on one tab's page, when it can be read.
pub(crate) async fn page_blocked(
    endpoint: &Endpoint,
    request: BrowserPageShieldsRequest,
) -> Option<u64> {
    match endpoint.browser_page_shields(request).await {
        Ok(Ok(BrowserPageShields { blocked })) => Some(blocked),
        _ => None,
    }
}

/// Applies one change at once and saves it; `done` hears whether it saved. The
/// save outlives the page that asked for it.
pub(crate) fn change(
    app: Signal<AppState>,
    endpoint: Endpoint,
    change: BrowserAdblockChange,
    done: impl FnOnce(bool) + 'static,
) {
    let adding = matches!(change, BrowserAdblockChange::AddList { .. });
    let mut refused = false;
    {
        let mut store = STORE.write();
        if !adding {
            if let Some(settings) = &mut store.settings {
                refused = settings.apply(&change).is_err();
            }
        }
        if !refused {
            store.waiting += 1;
        }
    }
    if refused {
        done(false);
        return;
    }
    dioxus::core::spawn_forever(async move {
        let result = endpoint
            .change_browser_adblock(ChangeBrowserAdblock { change })
            .await;
        {
            let mut store = STORE.write();
            store.waiting = store.waiting.saturating_sub(1);
        }
        match result {
            Ok(Ok(saved)) => {
                if saved.rules_rejected {
                    notice::show(app, "Some of your rules aren't valid.");
                }
                take(saved.settings);
                done(true);
            }
            failed => {
                let message = match failed {
                    Ok(Err(error)) => error.to_string(),
                    _ => "Couldn't save ad blocking.".to_owned(),
                };
                notice::show(app, message);
                // Drop the local effect: the saved settings win.
                {
                    let mut store = STORE.write();
                    if store.waiting == 0 {
                        if let Some(settings) = &mut store.settings {
                            settings.revision = 0;
                        }
                    }
                }
                load(&endpoint).await;
                done(false);
            }
        }
    });
}

/// The plain two-tone shield: the accent with its right half 22% darker. Off, it is
/// grey at half strength (the button's `off` class).
#[component]
pub(crate) fn ShieldMark(#[props(default = 16)] size: u32) -> Element {
    rsx! {
        svg { class: "adblock-shield", width: "{size}", height: "{size}", view_box: "0 0 64 64", "aria-hidden": "true",
            path { fill: "currentColor", d: "M32 3.5 55.5 11.5V30c0 15-9.6 24.6-23.5 30.5C18.1 54.6 8.5 45 8.5 30V11.5Z" }
            path { fill: "#000", fill_opacity: "0.22", d: "M32 3.5 55.5 11.5V30c0 15-9.6 24.6-23.5 30.5Z" }
        }
    }
}

/// The shield at the end of the address box, like Brave's Shields: one switch for
/// this site and what it blocked on the page. Escape or a click outside closes it.
#[component]
pub(crate) fn Shield(
    app: Signal<AppState>,
    site: String,
    profile: String,
    session: u64,
    tab: u32,
) -> Element {
    let mut open = use_signal(|| false);
    let mut blocked = use_signal(|| None::<u64>);
    let endpoint = crate::features::session::current_endpoint().ok();
    use_hook({
        let endpoint = endpoint.clone();
        move || {
            if let Some(endpoint) = endpoint {
                spawn(async move { load(&endpoint).await });
            }
        }
    });
    let on = settings().is_none_or(|settings| settings.blocks_on(&site));
    let label = if on {
        format!("Ad blocking on for {site}")
    } else {
        format!("Ad blocking off for {site}")
    };
    let toggle = {
        let endpoint = endpoint.clone();
        let profile = profile.clone();
        move |_| {
            let next = !open();
            open.set(next);
            blocked.set(None);
            let Some(endpoint) = endpoint.clone().filter(|_| next) else {
                return;
            };
            let request = BrowserPageShieldsRequest {
                profile: profile.clone(),
                session,
                tab,
            };
            spawn(async move {
                load(&endpoint).await;
                // A count that can't be read stays a dash; the switch still works.
                if let Some(count) = page_blocked(&endpoint, request).await {
                    blocked.set(Some(count));
                }
            });
        }
    };
    let set = {
        let site = site.clone();
        move |value: bool| {
            if let Some(endpoint) = endpoint.clone() {
                change(
                    app,
                    endpoint,
                    BrowserAdblockChange::Site {
                        site: site.clone(),
                        on: value,
                    },
                    |_| {},
                );
            }
        }
    };
    let count = blocked().map_or_else(|| "–".to_owned(), |count| count.to_string());
    rsx! {
        span { class: "kanto-shield",
            button { class: if on { "kanto-shield-button" } else { "kanto-shield-button off" }, r#type: "button",
                aria_label: "{label}", title: "{label}", aria_haspopup: "dialog", aria_expanded: open().to_string(),
                // Keep the address field's focus, as the mock's button does.
                onpointerdown: move |event: PointerEvent| event.prevent_default(),
                onclick: toggle,
                ShieldMark {}
            }
            if open() {
                div { class: "kanto-shield-catch", aria_hidden: "true", onpointerdown: move |_| open.set(false) }
                div { class: "kanto-shield-panel", role: "dialog", aria_label: "Ad blocking", tabindex: "-1",
                    onmounted: move |event: MountedEvent| { spawn(async move { let _ = event.data().set_focus(true).await; }); },
                    onkeydown: move |event: KeyboardEvent| {
                        if event.key() == Key::Escape {
                            event.prevent_default();
                            event.stop_propagation();
                            open.set(false);
                        }
                    },
                    div { class: "kanto-shield-site", "{site}" }
                    div { class: "kanto-shield-row",
                        span { "Block ads and trackers" }
                        crate::features::settings::kit::SkSwitch { label: "Block ads and trackers", value: on, on_change: set }
                    }
                    if on {
                        div { class: "kanto-shield-count", strong { "{count}" } " blocked on this page" }
                    }
                }
            }
        }
    }
}
