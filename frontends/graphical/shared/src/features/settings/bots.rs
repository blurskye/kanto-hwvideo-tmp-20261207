//! Settings › Bots: the bot defaults, then the list, each bot by its face. On
//! the wide layout each bot opens as its own page (`Bots / Kanto`), and a
//! connection opens under it (`Bots / Kanto / Telegram`); the phone opens the
//! same page over everything.
pub(crate) mod grants;
mod page;

use super::kit::{
    use_detail, DetailPage, PhoneDetailPage, SkAddRow, SkCard, SkPage, SkRow, SkSection, SkSeg,
    SkSwitch,
};
use crate::components::shared::avatar::BotAvatar;
use crate::features::bots::{self, NEW_BOT};
use crate::models::AppState;
use crate::primitives::controls::Button;
use dioxus::prelude::*;

pub(crate) use page::{engine_label, made_projects, problem, started_chat_meta, BotPage, Link};

const STYLE: &str = include_str!("../../../assets/settings-bots.css");

#[component]
pub(crate) fn BotsPanel(
    app: Signal<AppState>,
    active: bool,
    compact: bool,
    /// The phone's open bot, from its route.
    #[props(default)]
    phone_item: Option<String>,
) -> Element {
    let detail = use_detail();
    let navigator = use_navigator();
    let open = move |id: String| {
        if compact {
            super::open_phone_item(navigator, "bots", id);
        } else {
            detail.open(id);
        }
    };
    let connection = try_consume_context::<crate::features::session::Connection>();
    let retry = bots::use_bots(app, connection, active);
    let latest = crate::features::bots::latest::use_latest(app);
    let in_place = super::general_preferences::bots_in_place();
    let state = app.read();
    let mut items = state.bots.items.clone();
    let read_failed = state.bots.read_failed;
    let loading = state.bots.loading;
    let empty = state.bots.loaded && items.is_empty();
    drop(state);
    let latest = latest();
    // The sidebar's order, so both lists read the same.
    if !in_place {
        items.sort_by_key(|bot| {
            let at = latest
                .threads
                .get(&bot.id)
                .and_then(|thread| thread.updated_at);
            (at.is_none(), std::cmp::Reverse(at.unwrap_or(0)))
        });
    }
    let item = if compact { phone_item } else { detail.item() };
    rsx! {
        style { dangerous_inner_html: STYLE }
        style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
        SkPage { label: "Bots",
            SkSection { title: "Bot defaults",
                SkCard {
                    SkRow { title: "Keep bots in place",
                        end: rsx! { SkSwitch { label: "Keep bots in place", value: in_place,
                            on_change: move |on: bool| super::general_preferences::set_bots_in_place(on) } } }
                }
            }
            SkSection { title: "Bots",
                div { class: "sk-card",
                    for bot in items.iter() {
                        SkRow { key: "{bot.id}", title: bot.name.clone(), meta: summary(bot, latest.threads.get(&bot.id)),
                            leading: rsx! { span { class: "sk-row-icon sk-bot-face", BotAvatar { id: bot.id.clone(), size: 20, row: true, badge: false } } },
                            onclick: { let id = bot.id.clone(); move |_| open(id.clone()) } }
                    }
                    if read_failed {
                        RosterError { loading, retry }
                    } else if loading && items.is_empty() {
                        crate::components::shared::sidebar::browse::LoadingRows {}
                    } else if empty {
                        p { class: "sk-empty-line", "No bots yet" }
                    }
                    SkAddRow { label: "Add bot", on_click: move |_| open(NEW_BOT.to_owned()) }
                }
            }
        }
        if let Some(item) = item.filter(|_| active) {
            BotPageRoute { key: "{item}", app, item, retry, compact,
                on_close: move |_| if compact { super::close_phone_item(navigator, "bots") } else { detail.close() },
                on_link: move |link: Link| link.open(app, dioxus::router::navigator()) }
        }
    }
}

#[component]
fn RosterError(loading: bool, retry: EventHandler<()>) -> Element {
    rsx! {
        p { role: "alert", class: "sk-alert", "Couldn't load bots." }
        Button { r#type: "button", class: "sk-btn", disabled: loading,
            onclick: move |_| retry.call(()), "Retry" }
    }
}

/// The list's second line: what it last said, else where it runs.
fn summary(
    bot: &kanto_contracts::bots::Bot,
    thread: Option<&crate::features::bots::latest::Thread>,
) -> String {
    match thread {
        Some(thread) if !thread.preview.is_empty() => thread.preview.clone(),
        _ => engine_label(bot.engine.kind()).to_owned(),
    }
}

/// Takes the bot's draft once it is in the roster, and goes back to the list
/// when the draft is saved or the bot is gone.
#[component]
fn BotPageRoute(
    app: Signal<AppState>,
    item: String,
    retry: EventHandler<()>,
    compact: bool,
    on_close: EventHandler<()>,
    on_link: EventHandler<Link>,
) -> Element {
    let id = (item != NEW_BOT).then(|| item.clone());
    let mut owned = use_signal(|| false);
    let wanted = id.clone();
    use_effect(move || {
        if owned() {
            return;
        }
        let ready = {
            let state = app.read();
            !state.bots.saving
                && !state.bots.reloading
                && wanted
                    .as_deref()
                    .is_none_or(|id| state.bots.by_id(id).is_some())
        };
        if ready && bots::open_page(app, wanted.as_deref()) {
            owned.set(true);
        }
    });
    // A save clears `page_open`; so does nothing else while this page holds it.
    use_effect(move || {
        if owned() && !app.read().bots.page_open {
            on_close.call(());
        }
    });
    use_drop(move || {
        if *owned.peek() {
            bots::close_page(app);
        }
    });
    let connections = crate::features::connectors::desktop::use_connections(app);
    if !owned() {
        let state = app.read();
        let failed = state.bots.read_failed;
        let loading = state.bots.loading;
        let missing = id.is_some() && state.bots.loaded && !state.bots.saving;
        let title = id
            .as_deref()
            .and_then(|id| state.bots.by_id(id))
            .map_or_else(|| "New bot".to_owned(), |bot| bot.name.clone());
        let body = rsx! {
            if failed { RosterError { loading, retry } }
            else if missing { div { class: "sk-empty", role: "status", "This bot no longer exists." } }
        };
        if compact {
            return rsx! { PhoneDetailPage { title, hero: false, on_back: on_close, {body} } };
        }
        return rsx! { DetailPage { title, {body} } };
    }
    let epoch = app.read().bots.draft_epoch;
    rsx! {
        BotPage { key: "{epoch}", app, connections, compact, on_close, on_link }
        crate::features::connectors::desktop::ConnectionPage { app, connections }
    }
}
