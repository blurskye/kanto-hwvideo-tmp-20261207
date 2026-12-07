//! Settings › Browser › Ad blocking: the level for every site, and the Filters page
//! with the lists, your own rules and the sites the address box's shield set apart.
//! Every change saves at once and drives AgentFox's engine; a refused one says why in
//! a toast. The only words under a field are the add-list address problem.
use crate::{
    features::{
        browser::adblock,
        session::current_endpoint,
        settings::kit::{
            BusyLabel, DetailPage, PhoneDetailPage, SkAddRow, SkCard, SkField, SkIcon, SkRow,
            SkSaved, SkSection, SkSeg, SkSwitch,
        },
    },
    models::AppState,
    primitives::controls::{Button, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::browser::{
    built_in_list, filter_list_error, BrowserAdblock, BrowserAdblockChange, BrowserBlocking,
};
use std::time::Duration;

/// "3 lists on".
pub(super) fn lists_meta(settings: &BrowserAdblock) -> String {
    match settings.lists_on() {
        1 => "1 list on".to_owned(),
        count => format!("{count} lists on"),
    }
}

/// Shows the saved tick for a moment. The page may have closed meanwhile.
fn flash(mut saved: Signal<bool>) {
    if let Ok(mut shown) = saved.try_write() {
        *shown = true;
    }
    dioxus::core::spawn_forever(async move {
        futures_timer::Delay::new(Duration::from_millis(1600)).await;
        if let Ok(mut shown) = saved.try_write() {
            *shown = false;
        }
    });
}

/// Sends one change; the tick shows when it lands.
fn use_send(app: Signal<AppState>, saved: Signal<bool>) -> Callback<BrowserAdblockChange> {
    let endpoint = current_endpoint().ok();
    use_callback(move |change: BrowserAdblockChange| {
        let Some(endpoint) = endpoint.clone() else {
            crate::features::notice::show(app, "Couldn't save ad blocking.");
            return;
        };
        adblock::change(app, endpoint, change, move |ok| {
            if ok {
                flash(saved);
            }
        });
    })
}

/// The Ad blocking group on the Browser page.
#[component]
pub(super) fn AdblockSection(app: Signal<AppState>, on_filters: EventHandler<()>) -> Element {
    let saved = use_signal(|| false);
    let send = use_send(app, saved);
    let settings = adblock::settings();
    let level = settings.as_ref().map(|settings| settings.level);
    let selected = level.and_then(|level| {
        BrowserBlocking::ALL
            .iter()
            .position(|choice| *choice == level)
    });
    let meta = settings.as_ref().map(lists_meta).unwrap_or_default();
    let ready = settings.is_some();
    rsx! {
        SkSection { title: "Ad blocking", actions: rsx! { SkSaved { on: saved() } },
            SkCard {
                SkRow { title: "Block ads and trackers", icon: "shield",
                    end: rsx! {
                        SkSeg { label: "Block ads and trackers", labels: BrowserBlocking::ALL.map(BrowserBlocking::label).to_vec(),
                            selected, disabled: !ready,
                            on_change: move |index: usize| {
                                if let Some(level) = BrowserBlocking::ALL.get(index).copied() {
                                    send.call(BrowserAdblockChange::Level { level });
                                }
                            } }
                    } }
                SkRow { title: "Filters", icon: "filter", meta, disabled: !ready, onclick: move |_| on_filters.call(()) }
            }
        }
    }
}

/// Filters: the lists, your rules and the sites set apart.
#[component]
pub(super) fn FiltersPage(
    app: Signal<AppState>,
    compact: bool,
    on_close: EventHandler<()>,
) -> Element {
    let saved = use_signal(|| false);
    let send = use_send(app, saved);
    let mut adding = use_signal(|| false);
    let mut url = use_signal(String::new);
    let mut problem = use_signal(|| None::<&'static str>);
    let mut saving = use_signal(|| false);
    // Your rules as typed; they save when the field loses the keyboard.
    let mut typed_rules = use_signal(|| None::<String>);
    let endpoint = current_endpoint().ok();
    let Some(settings) = adblock::settings() else {
        return rsx! {};
    };
    let mut cancel = move || {
        if saving() {
            return;
        }
        adding.set(false);
        url.set(String::new());
        problem.set(None);
    };
    // The runtime downloads a list before it takes it, so the form waits; a refused
    // list keeps the form open and says why in a toast.
    let add = {
        let lists = settings.lists.clone();
        move || {
            if *saving.peek() {
                return;
            }
            let address = url.peek().trim().to_owned();
            let error = filter_list_error(&address, &lists);
            problem.set(error);
            if error.is_some() {
                return;
            }
            let Some(endpoint) = endpoint.clone() else {
                crate::features::notice::show(app, "Couldn't save ad blocking.");
                return;
            };
            saving.set(true);
            adblock::change(
                app,
                endpoint,
                BrowserAdblockChange::AddList { url: address },
                move |ok| {
                    if let Ok(mut busy) = saving.try_write() {
                        *busy = false;
                    }
                    if ok {
                        if let Ok(mut open) = adding.try_write() {
                            *open = false;
                        }
                        if let Ok(mut typed) = url.try_write() {
                            typed.clear();
                        }
                        flash(saved);
                    }
                },
            );
        }
    };
    let save_rules = {
        let current = settings.rules.clone();
        move || {
            let Some(rules) = typed_rules.take() else {
                return;
            };
            if rules != current {
                send.call(BrowserAdblockChange::Rules { rules });
            }
        }
    };
    let rules_shown = typed_rules().unwrap_or_else(|| settings.rules.clone());
    let mut sites: Vec<(String, bool)> = settings
        .sites
        .iter()
        .map(|(site, on)| (site.clone(), *on))
        .collect();
    sites.sort();
    let lead = rsx! { span { class: "sk-hero-icon", SkIcon { name: "filter", size: 20 } } };
    let body = rsx! {
        SkSection { title: "Lists",
            SkCard {
                for list in settings.lists.iter().cloned() {
                    SkRow { key: "{list.id}", title: list.name.clone(),
                        meta: built_in_list(&list.id).map_or(list.url.clone(), |built_in| built_in.blocks.to_owned()),
                        end: rsx! {
                            if built_in_list(&list.id).is_none() {
                                Button { r#type: "button", class: "sk-icon-btn", aria_label: "Remove {list.name}", title: "Remove",
                                    onclick: { let id = list.id.clone(); move |_| send.call(BrowserAdblockChange::RemoveList { id: id.clone() }) },
                                    SkIcon { name: "x", size: 14 } }
                            }
                            SkSwitch { label: list.name.clone(), value: list.on,
                                on_change: { let id = list.id.clone(); move |on: bool| send.call(BrowserAdblockChange::List { id: id.clone(), on }) } }
                        } }
                }
                if !adding() {
                    SkAddRow { label: "Add list", on_click: move |_| adding.set(true) }
                }
            }
            if adding() {
                div { class: "sk-form sk-adblock-add",
                    SkField { label: "List address", error: problem().map(str::to_owned), error_id: "adblock-list-problem",
                        Input { class: "sk-input mono", placeholder: "https://example.com/list.txt", autofocus: true,
                            spellcheck: "false", autocomplete: "off", value: url(), disabled: saving(),
                            aria_invalid: problem().is_some().to_string(),
                            aria_describedby: if problem().is_some() { "adblock-list-problem" } else { "" },
                            oninput: move |event: FormEvent| {
                                url.set(event.value());
                                problem.set(None);
                            },
                            onkeydown: {
                                let mut add = add.clone();
                                move |event: KeyboardEvent| {
                                    if event.key() == Key::Enter {
                                        event.prevent_default();
                                        add();
                                    } else if event.key() == Key::Escape {
                                        event.prevent_default();
                                        event.stop_propagation();
                                        cancel();
                                    }
                                }
                            } }
                    }
                    div { class: "sk-adblock-actions",
                        Button { r#type: "button", class: "sk-btn", disabled: saving(), onclick: move |_| cancel(), "Cancel" }
                        Button { r#type: "button", class: "sk-btn primary sk-busy-control", aria_busy: saving(),
                            onclick: { let mut add = add.clone(); move |_| add() },
                            BusyLabel { label: "Add list", busy: saving() } }
                    }
                }
            }
        }
        SkSection { title: "Your rules",
            SkField { label: "One rule per line",
                Textarea { class: "sk-input mono sk-adblock-rules", rows: "6", spellcheck: "false", placeholder: "||ads.example.com^",
                    value: rules_shown,
                    oninput: move |event: FormEvent| typed_rules.set(Some(event.value())),
                    onblur: { let mut save_rules = save_rules.clone(); move |_| save_rules() } }
            }
        }
        SkSection { title: "Sites",
            SkCard {
                if sites.is_empty() {
                    p { class: "sk-empty-line", "Change a site with the shield in its address box" }
                }
                for (site, on) in sites {
                    SkRow { key: "{site}", title: site.clone(), icon: "globe", meta: if on { "Blocking on" } else { "Blocking off" },
                        end: rsx! {
                            Button { r#type: "button", class: "sk-icon-btn", aria_label: "Forget {site}", title: "Back to the setting above",
                                onclick: { let site = site.clone(); move |_| send.call(BrowserAdblockChange::ForgetSite { site: site.clone() }) },
                                SkIcon { name: "x", size: 14 } }
                        } }
                }
            }
        }
    };
    let close = EventHandler::new({
        let mut save_rules = save_rules.clone();
        move |()| {
            save_rules();
            on_close.call(());
        }
    });
    if compact {
        rsx! {
            PhoneDetailPage { title: "Filters", on_back: close, subtitle: "What the ad blocker hides", lead, saved: saved(), {body} }
        }
    } else {
        rsx! {
            DetailPage { title: "Filters", on_close: close, subtitle: "What the ad blocker hides", lead, saved: saved(), {body} }
        }
    }
}
