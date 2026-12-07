//! The phone's chat header, after the mock: the menu, the chat's title with
//! who is talking under it, and the tools toggle. A bot's chat leads with its
//! face and opens its page; a group shows its faces and opens who is in it.
use crate::primitives::controls::{Button, Div, Header};
use dioxus::prelude::*;

use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
use crate::components::shared::avatar::{BotAvatar, BotCluster};
use crate::components::shared::icons::IconMenu;
use crate::features::attention::{sidebar_status, Live};
use crate::features::workspace::dashboard::Glyph;
use crate::models::AppState;
use kanto_frontend_shared::presentation::row_status::RowStatus;

/// What the header shows for the open chat.
#[derive(Clone, PartialEq)]
struct Heading {
    title: String,
    /// The bots in the chat, in order; none for a plain chat.
    bots: Vec<(String, String)>,
    /// A plain chat's project.
    project: Option<String>,
    working: bool,
}

fn heading(state: &AppState, live: Option<Live>) -> Heading {
    let selected = state.chat.selected_chat;
    let chat = state.projects.chats.iter().find(|c| c.id == selected);
    let listed = crate::features::conversations::navigation::title(state);
    let mut ids = state
        .projects
        .chat_activity
        .get(&selected)
        .map(|activity| activity.bot_ids.clone())
        .unwrap_or_default();
    if selected == 0 && ids.is_empty() {
        ids.extend(state.bots.pending_chat_bot.clone());
    }
    let bots: Vec<(String, String)> = ids
        .into_iter()
        .map(|id| {
            let name = state
                .bots
                .by_id(&id)
                .map_or_else(|| "A removed bot".to_owned(), |bot| bot.name.clone());
            (id, name)
        })
        .collect();
    let title = listed
        .or_else(|| (bots.len() == 1).then(|| bots[0].1.clone()))
        .unwrap_or_else(|| "New chat".into());
    let project = chat
        .and_then(|c| c.project_id)
        .and_then(|id| state.projects.items.iter().find(|p| p.id == id))
        .map(|p| p.title.clone())
        .filter(|name| !name.is_empty() && bots.is_empty());
    let working =
        selected > 0 && sidebar_status(state, live, None, selected, None) == RowStatus::Working;
    Heading {
        title,
        bots,
        project,
        working,
    }
}

#[component]
pub(crate) fn MobileTopBar(app: Signal<AppState>, on_toggle_sidebar: EventHandler<()>) -> Element {
    let click_gate = try_consume_context::<super::shell::ClickGate>();
    let workspace_gate = click_gate.clone();
    let mut members = use_signal(|| false);
    let live = try_consume_context::<Live>();
    let Heading {
        title,
        bots,
        project,
        working,
    } = heading(&app.read(), live);
    let group = bots.len() > 1;
    let names = bots
        .iter()
        .map(|(_, name)| name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let shown = bots.clone();
    let center = match bots.first().cloned() {
        Some((id, name)) if !group => {
            let under = (title != name).then(|| name.clone());
            rsx! {
                Button { r#type: "button", class: "chat-heading-open", "data-avatar-host": "",
                    aria_label: "Open {name}'s page",
                    onclick: {
                        let id = id.clone();
                        move |_| {
                            let bot = app.peek().bots.by_id(&id).cloned();
                            if let Some(bot) = bot { crate::features::bots::open_edit(app, &bot); }
                        }
                    },
                    BotAvatar { id: id.clone(), size: 20, working }
                    Div { id: "chat-heading", class: "chat-heading", role: "heading", aria_level: "1",
                        strong { class: "chat-heading-title", "{title}" }
                        if let Some(under) = under { small { class: "chat-heading-bot", "{under}" } }
                    }
                }
            }
        }
        Some(_) => rsx! {
            Button { r#type: "button", class: "chat-heading-open", "data-avatar-host": "",
                aria_label: "Who is in {title}", aria_haspopup: "dialog", onclick: move |_| members.set(true),
                BotCluster { ids: bots.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(), size: 26, working }
                Div { id: "chat-heading", class: "chat-heading", role: "heading", aria_level: "1",
                    strong { class: "chat-heading-title", "{title}" }
                    small { class: "chat-heading-bot", "{names}" }
                }
            }
        },
        None => rsx! {
            Div { id: "chat-heading", class: "chat-heading", role: "heading", aria_level: "1",
                strong { class: "chat-heading-title", "{title}" }
                if let Some(project) = project { small { class: "chat-heading-bot", "{project}" } }
            }
        },
    };

    rsx! {
        style { dangerous_inner_html: include_str!("phone.css") }
        Header { class: "mobile-top-bar relative z-50 flex min-h-[calc(56px+env(safe-area-inset-top,0px))] items-center gap-2 border-b border-kanto-border bg-kanto-canvas px-2.5 pb-2 pt-[calc(8px+env(safe-area-inset-top,0px))]",
            Button {
                id: "mobile-navigation-trigger",
                class: "mobile-top-action shrink-0 grid size-11 place-items-center rounded-[14px] border-0 bg-transparent text-kanto-primary outline-none transition-[background-color,transform] duration-150 hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent active:scale-95 active:bg-kanto-hover",
                aria_label: "Open navigation",
                onclick: move |_| {
                    if click_gate.as_ref().is_none_or(|gate| gate.allowed()) { on_toggle_sidebar.call(()); }
                },
                IconMenu {}
            }
            Div { class: "mobile-top-center", {center} }
            Div { class: "flex shrink-0 items-center justify-end gap-1",
                crate::features::workspace::Toggle { app, phone: true, on_toggle: move |_| {
                    if workspace_gate.as_ref().is_none_or(|gate| gate.allowed()) { crate::features::workspace::toggle(app); }
                } }
            }
        }
        if members() && group {
            Members { app, title: title.clone(), bots: shown, on_close: move |_| members.set(false) }
        }
    }
}

/// Who is in a group chat; a row opens that bot's page.
#[component]
fn Members(
    app: Signal<AppState>,
    title: String,
    bots: Vec<(String, String)>,
    on_close: EventHandler<()>,
) -> Element {
    let gate = use_sheet_gate();
    rsx! {
        Sheet { label: "Who is in {title}", gate, on_close,
            h2 { "{title}" }
            for (id, name) in bots {
                Button { key: "{id}", class: "chat-actions-option", r#type: "button",
                    onclick: {
                        let id = id.clone();
                        move |_| {
                            if gate.swallowed() { return; }
                            on_close.call(());
                            let bot = app.peek().bots.by_id(&id).cloned();
                            if let Some(bot) = bot { crate::features::bots::open_edit(app, &bot); }
                        }
                    },
                    BotAvatar { id: id.clone(), size: 28 }
                    span { class: "grow", "{name}" }
                    Glyph { name: "right", size: 16 }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversations::{browse::ChatActivity, state::SidebarChat};
    use crate::features::projects::state::SidebarItem;
    use crate::features::provider_catalog::state::RuntimePickerView;

    fn bot(id: &str, name: &str) -> kanto_contracts::bots::Bot {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": name, "icon": "", "instructions": "",
            "agent_id": "a", "provider": "p", "model": "m",
            "thinking_variant": "Default", "created_at": 1,
        }))
        .unwrap()
    }

    /// A state with chat 4 open, titled `title`, in project 2 ("Research lab"), with `bots` in it.
    fn state(title: &str, bots: &[&str]) -> AppState {
        let mut state = AppState::default();
        state.bots.items = vec![bot("scout", "Scout"), bot("ada", "Ada")];
        state.projects.items = vec![SidebarItem {
            id: 2,
            directory_id: None,
            title: "Research lab".into(),
            location: None,
            made_by: None,
        }];
        state.projects.chats = vec![SidebarChat {
            id: 4,
            title: title.into(),
            project_id: Some(2),
        }];
        state.projects.chat_activity.insert(
            4,
            ChatActivity {
                bot_ids: bots.iter().map(|b| (*b).to_owned()).collect(),
                ..Default::default()
            },
        );
        state.chat.selected_chat = 4;
        state
    }

    fn render(state: AppState) -> String {
        fn fixture(state: AppState) -> Element {
            let app = use_signal(|| state);
            rsx! { MobileTopBar { app, on_toggle_sidebar: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(fixture, state);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn the_header_is_the_menu_the_title_and_the_tools_toggle_with_no_new_chat() {
        let html = render(AppState::default());
        let menu = html.find("aria-label=\"Open navigation\"").unwrap();
        let title = html.find("id=\"chat-heading\"").unwrap();
        let tools = html.find("aria-label=\"Open tools\"").unwrap();
        assert!(menu < title && title < tools);
        assert!(html.contains("New chat</strong>"), "{html}");
        assert!(!html.contains("aria-label=\"New chat\""));
        assert_eq!(html.matches("class=\"kanto-workspace-toggle\"").count(), 1);
        assert!(
            html.contains(&format!("<style>{}</style>", include_str!("phone.css"))),
            "phone selectors must reach the browser as CSS, not escaped HTML text"
        );
    }

    #[test]
    fn a_project_chat_says_its_project_under_the_title() {
        let html = render(state("Read the paper", &[]));
        assert!(html.contains("Read the paper</strong>"));
        assert!(
            html.contains("<small class=\"chat-heading-bot\">Research lab</small>"),
            "{html}"
        );
        assert!(!html.contains("class=\"chat-heading-open\""));
    }

    #[test]
    fn a_bots_chat_leads_with_its_face_and_opens_its_page() {
        let html = render(state("Weekly digest", &["scout"]));
        assert!(html.contains("aria-label=\"Open Scout"), "{html}");
        assert!(html.contains("bot-avatar"), "{html}");
        assert!(html.contains("<small class=\"chat-heading-bot\">Scout</small>"));
        // A project chat a bot runs names the bot, not the project.
        assert!(!html.contains("Research lab"));
        // Its own chat, titled with its name, says the name once.
        let html = render(state("Scout", &["scout"]));
        assert!(!html.contains("class=\"chat-heading-bot\""), "{html}");
    }

    #[test]
    fn a_group_shows_its_faces_and_who_is_in_it() {
        let html = render(state("Planning", &["scout", "ada"]));
        assert!(html.contains("aria-label=\"Who is in Planning\""), "{html}");
        assert!(html.contains("bot-cluster"));
        assert!(html.contains("<small class=\"chat-heading-bot\">Scout, Ada</small>"));
    }

    #[test]
    fn the_members_sheet_lists_each_bot_to_open() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! { Members { app, title: "Planning", bots: vec![("scout".into(), "Scout".into()), ("ada".into(), "Ada".into())], on_close: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("aria-label=\"Who is in Planning\""));
        assert!(html.contains("<h2>Planning</h2>"));
        let scout = html.find(">Scout</span>").unwrap();
        let ada = html.find(">Ada</span>").unwrap();
        assert!(scout < ada);
        assert!(!html.contains("Cancel"));
    }

    #[test]
    fn project_request_opens_the_shared_directory_picker() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.runtime.picker = Some(RuntimePickerView::Project);
                state
            });
            rsx! {
                MobileTopBar { app, on_toggle_sidebar: |_| {} }
                crate::features::projects::ProjectPicker { app }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        dom.render_immediate_to_vec();
        let html = dioxus::ssr::pre_render(&dom);
        // SSR has no viewport, so this picker renders its wide search and trigger.
        assert!(html.contains("placeholder=\"Search projects\""));
        assert!(html.contains("aria-label=\"Search projects\""));
        assert!(html.contains("No project"));
        assert!(!html.contains("mobile-project-sheet"));
        assert!(!html.contains("Project context"));
    }
}
