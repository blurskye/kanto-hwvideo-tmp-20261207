//! The runtime pill and its two panels, as the mock's RuntimePicker. The pill
//! has two halves: the agent opens the Agent panel; the model and effort open
//! the Model panel (providers on the left, search and the models, the effort
//! levels on the right, the speeds along the bottom). A settings row (a
//! schedule's Runs with) uses the same pill with `field`: it opens below when
//! there is room.
use super::{layout, restore_mounted_focus, RuntimePickerOption};
use crate::components::desktop::navigation::picker_key;
use crate::components::shared::icons::LineIcon;
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings::kit::SkIcon;
use crate::features::settings_controls::parse_model_picker_value;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Input};
use dioxus::html::geometry::PixelsVector2D;
use dioxus::prelude::*;
use std::collections::BTreeMap;
use std::rc::Rc;

const FAVORITES: &str = "";
const POOLS: &str = "__pools__";
const STAR: &str = "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z";
const ZAP: &str = "M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimePanel {
    Agent,
    Model,
}

/// The open panel and how it was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RuntimeOpen {
    pub panel: RuntimePanel,
    /// Opened for its effort column (the Effort shortcut).
    pub effort: bool,
    /// Opened by a shortcut: done or Escape goes back to typing, not to the pill.
    pub direct: bool,
}

impl RuntimeOpen {
    pub(crate) fn panel(panel: RuntimePanel) -> Self {
        Self {
            panel,
            effort: false,
            direct: false,
        }
    }

    /// A shortcut's panel: Agent, Model (Speed lives in it) or Model at its
    /// effort column. Project and Worktree have their own pickers.
    pub(crate) fn request(kind: RuntimePickerKind, has_agent: bool) -> Option<Self> {
        let (panel, effort) = match kind {
            RuntimePickerKind::Agent if has_agent => (RuntimePanel::Agent, false),
            RuntimePickerKind::Agent | RuntimePickerKind::Model | RuntimePickerKind::Speed => {
                (RuntimePanel::Model, false)
            }
            RuntimePickerKind::Variant => (RuntimePanel::Model, true),
            RuntimePickerKind::Project | RuntimePickerKind::Worktree => return None,
        };
        Some(Self {
            panel,
            effort,
            direct: true,
        })
    }
}

#[component]
pub(crate) fn RuntimeControl(
    mut open: Signal<Option<RuntimeOpen>>,
    agent: String,
    agents: Vec<RuntimePickerOption>,
    agent_selected: String,
    on_agent: EventHandler<String>,
    /// The model's display name.
    model: String,
    /// Who serves the model; the pill shows it while a panel is open. Empty for a pool.
    #[props(default)]
    provider: String,
    models: Vec<RuntimePickerOption>,
    model_selected: String,
    on_model: EventHandler<String>,
    #[props(default)] effort: String,
    #[props(default)] efforts: Vec<RuntimePickerOption>,
    #[props(default)] effort_selected: String,
    #[props(default)] on_effort: EventHandler<String>,
    #[props(default)] speeds: Vec<RuntimePickerOption>,
    #[props(default)] speed_selected: String,
    #[props(default)] on_speed: EventHandler<String>,
    /// The Pools group's list, when the picker offers pools.
    #[props(default)]
    pools: Option<Element>,
    #[props(default)] pool_selected: bool,
    /// Favorites need the signed-in owner; without it the strip has no Favorites.
    #[props(default)]
    app: Option<Signal<AppState>>,
    #[props(default)] disabled: bool,
    #[props(default)] field: bool,
    #[props(default)] aria_label: String,
) -> Element {
    let mut query = use_signal(String::new);
    // None: the selected row (or the first) until the keyboard or pointer moves.
    let mut highlight = use_signal(|| None::<usize>);
    // None: the selected model's group until a strip item is picked.
    let mut group = use_signal(|| None::<String>);
    let mut composing = use_signal(|| false);
    let mut agent_button = use_signal(|| None::<MountedEvent>);
    let mut model_button = use_signal(|| None::<MountedEvent>);
    let mut root = use_signal(|| None::<MountedEvent>);
    let mut list_node = use_signal(|| None::<MountedEvent>);
    let mut row_nodes = use_signal(BTreeMap::<String, MountedEvent>::new);
    let mut effort_nodes = use_signal(BTreeMap::<String, MountedEvent>::new);
    let mut reveal = use_signal(|| None::<String>);
    // Closed, open, without the agent, and that with the model name cut short.
    let mut probes = use_signal(|| std::array::from_fn::<Option<MountedEvent>, 4, _>(|_| None));
    let mut measured = use_signal(|| None::<(f64, f64)>);
    let mut resized = use_signal(|| 0_u64);
    let mut placement = use_signal(|| None::<layout::MenuPlacement>);
    let mut seen = use_signal(|| None::<RuntimeOpen>);
    let geometry = try_use_context::<layout::ComposerLayout>();
    let viewport = try_use_context::<crate::platform::viewport::Viewport>();
    let appearance = try_use_context::<crate::features::appearance::Appearance>();
    let (favorites, toggle_favorite) = use_favorites(app);
    let favorites_on = app.is_some();
    let mac = crate::platform::input::shortcut_platform()
        == kanto_frontend_shared::commands::shortcuts::ShortcutPlatform::MacOs;

    let current = open();
    let panel = current.map(|open| open.panel);
    let active = current.is_some();
    let model_panel = panel == Some(RuntimePanel::Model);

    // The strip: Favorites, Pools, then each provider in list order.
    let mut providers = Vec::<(String, String)>::new();
    for option in &models {
        if let Some(id) = &option.provider_id {
            if !providers.iter().any(|(known, _)| known == id) {
                providers.push((id.clone(), provider_name(&option.detail)));
            }
        }
    }
    let groups = favorites_on
        .then(|| FAVORITES.to_owned())
        .into_iter()
        .chain(pools.is_some().then(|| POOLS.to_owned()))
        .chain(providers.iter().map(|(id, _)| id.clone()))
        .collect::<Vec<_>>();
    let selected_group = if pool_selected && pools.is_some() {
        POOLS.to_owned()
    } else {
        parse_model_picker_value(&model_selected)
            .map(|(provider, _)| provider)
            .filter(|provider| groups.contains(provider))
            .or_else(|| groups.first().cloned())
            .unwrap_or_default()
    };
    let current_group = group().unwrap_or_else(|| selected_group.clone());
    let group_label = |name: &str| match name {
        FAVORITES => "Favorites".to_owned(),
        POOLS => "Pools".to_owned(),
        id => providers
            .iter()
            .find(|(known, _)| known == id)
            .map_or_else(|| id.to_owned(), |(_, label)| label.clone()),
    };

    // A panel opening starts from its selection: no query, the selected row in view.
    let opened_value = match panel {
        Some(RuntimePanel::Agent) => agent_selected.clone(),
        _ => model_selected.clone(),
    };
    use_effect(use_reactive!(|(current, opened_value)| {
        if *seen.peek() == current {
            return;
        }
        seen.set(current);
        query.set(String::new());
        highlight.set(None);
        group.set(None);
        composing.set(false);
        reveal.set(current.map(|_| opened_value.clone()));
        if let Some(opened) = current.filter(|opened| !opened.effort) {
            crate::primitives::focus::request(match opened.panel {
                RuntimePanel::Agent => "Search agents",
                RuntimePanel::Model => "Search models",
            });
        }
    }));

    let needle = query().trim().to_lowercase();
    let favorite_values = favorites.read().clone();
    let items = Rc::new(match panel {
        None => Vec::new(),
        Some(RuntimePanel::Agent) => agents
            .iter()
            .filter(|option| matches_query(option, &needle, false))
            .cloned()
            .collect::<Vec<_>>(),
        Some(RuntimePanel::Model) if needle.is_empty() && current_group == POOLS => Vec::new(),
        Some(RuntimePanel::Model) => models
            .iter()
            .filter(|option| {
                if !needle.is_empty() {
                    matches_query(option, &needle, true)
                } else if favorites_on && current_group == FAVORITES {
                    favorite_values.contains(&option.value)
                } else {
                    option.provider_id.as_deref() == Some(current_group.as_str())
                }
            })
            .cloned()
            .collect::<Vec<_>>(),
    });
    let visible_values = items
        .iter()
        .map(|option| option.value.clone())
        .collect::<Vec<_>>();
    use_effect(use_reactive!(|visible_values| {
        row_nodes
            .write()
            .retain(|value, _| visible_values.contains(value));
    }));
    let selected_value = match panel {
        Some(RuntimePanel::Agent) => agent_selected.clone(),
        _ => model_selected.clone(),
    };
    let highlighted = highlight()
        .unwrap_or_else(|| {
            items
                .iter()
                .position(|option| option.value == selected_value)
                .unwrap_or(0)
        })
        .min(items.len().saturating_sub(1));
    // A model name listed twice (two providers in Favorites) says which provider each one is.
    let twice = items
        .iter()
        .enumerate()
        .filter(|(at, option)| items[..*at].iter().any(|other| other.label == option.label))
        .map(|(_, option)| option.label.clone())
        .collect::<Vec<_>>();
    // While searching, the models are headed by their provider.
    let heads = items
        .iter()
        .enumerate()
        .map(|(at, option)| {
            (model_panel
                && !needle.is_empty()
                && (at == 0 || items[at - 1].provider_id != option.provider_id))
                .then(|| provider_name(&option.detail))
                .filter(|head| !head.is_empty())
        })
        .collect::<Vec<_>>();

    // Keeps the highlighted row in view by scrolling only the list; scrolling
    // the row into view would also pan the chat behind the panel.
    use_effect(move || {
        let Some(target) = reveal() else { return };
        let Some(row) = row_nodes.read().get(&target).cloned() else {
            return;
        };
        let Some(list) = list_node.read().clone() else {
            return;
        };
        reveal.set(None);
        let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
        spawn(async move {
            let (Ok(row), Ok(frame), Ok(offset)) = (
                row.get_client_rect().await,
                list.get_client_rect().await,
                list.get_scroll_offset().await,
            ) else {
                return;
            };
            if let Some(delta) = reveal_delta(
                (row.origin.y, row.origin.y + row.size.height),
                (frame.origin.y, frame.origin.y + frame.size.height),
                scale,
            ) {
                let _ = list
                    .scroll(
                        PixelsVector2D::new(offset.x, offset.y + delta),
                        ScrollBehavior::Instant,
                    )
                    .await;
            }
        });
    });

    // Measures the same typography and spacing as the visible pill, then places the panel.
    let labels = (
        agent.clone(),
        model.clone(),
        provider.clone(),
        effort.clone(),
    );
    let _measurement = use_resource(use_reactive!(|(labels, active, field)| {
        let _ = (
            &labels,
            resized(),
            geometry.map(|layout| (layout.revision)()),
        );
        let nodes = probes();
        let surface = geometry.and_then(|layout| (layout.surface)());
        let anchor = root();
        let window = viewport.map(|v| (v.0)()).unwrap_or((1200.0, 800.0));
        let scale = appearance.map(|state| (state.scale)()).unwrap_or(1.0);
        async move {
            let [Some(closed), Some(expanded), Some(short), Some(min)] = nodes else {
                return;
            };
            let (Ok(closed), Ok(expanded), Ok(short), Ok(min)) = (
                closed.get_client_rect().await,
                expanded.get_client_rect().await,
                short.get_client_rect().await,
                min.get_client_rect().await,
            ) else {
                return;
            };
            if let Some(widths) = logical_widths(closed.size.width, expanded.size.width, scale) {
                if *measured.peek() != Some(widths) {
                    measured.set(Some(widths));
                }
                if let Some(geometry) = geometry {
                    // The closed pill only: an open panel never squeezes the agent away.
                    geometry.measure(Some(layout::Slot::Runtime), widths.0);
                    if let Some((short, min)) =
                        logical_widths(short.size.width, min.size.width, scale)
                    {
                        geometry.measure_runtime_short(short, min);
                    }
                }
            }
            if !active {
                return;
            }
            let Some(anchor) = anchor else { return };
            let Ok(anchor) = anchor.get_client_rect().await else {
                return;
            };
            let anchor = layout::Bounds {
                left: anchor.origin.x / scale,
                right: (anchor.origin.x + anchor.size.width) / scale,
                top: anchor.origin.y / scale,
                bottom: (anchor.origin.y + anchor.size.height) / scale,
            };
            let next = if field {
                layout::field_placement(anchor, window)
            } else {
                let Some(surface) = surface else { return };
                let Ok(surface) = surface.get_client_rect().await else {
                    return;
                };
                layout::runtime_placement(
                    anchor,
                    layout::Bounds {
                        left: (surface.origin.x / scale).max(0.0),
                        right: ((surface.origin.x + surface.size.width) / scale).min(window.0),
                        top: 0.0,
                        bottom: window.1,
                    },
                )
            };
            if *placement.peek() != Some(next) {
                placement.set(Some(next));
            }
        }
    }));

    let close = use_callback(move |restore: bool| {
        let Some(was) = *open.peek() else { return };
        open.set(None);
        if restore {
            if was.direct && !field {
                crate::primitives::focus::request("Message Kanto Bot");
            } else {
                restore_mounted_focus(match was.panel {
                    RuntimePanel::Agent => agent_button.peek().clone(),
                    RuntimePanel::Model => model_button.peek().clone(),
                });
            }
        }
    });
    let show = use_callback(move |next: RuntimePanel| {
        if disabled {
            return;
        }
        if open.peek().is_some_and(|open| open.panel == next) {
            close.call(true);
        } else {
            open.set(Some(RuntimeOpen::panel(next)));
        }
    });
    let choose = use_callback(move |value: String| {
        // Copy the panel out first: the handlers and close() write `open`.
        let now = *open.peek();
        match now.map(|open| open.panel) {
            Some(RuntimePanel::Agent) => on_agent.call(value),
            Some(RuntimePanel::Model) => on_model.call(value),
            None => return,
        }
        close.call(true);
    });
    let pick_group = use_callback(move |name: String| {
        group.set(Some(name));
        query.set(String::new());
        highlight.set(Some(0));
        crate::primitives::focus::request("Search models");
    });
    let effort_target = efforts
        .iter()
        .find(|option| option.value == effort_selected)
        .or_else(|| efforts.first())
        .map(|option| option.value.clone());
    let focus_target = effort_target.clone();
    let focus_effort = use_callback(move |()| {
        let node = focus_target
            .as_ref()
            .and_then(|value| effort_nodes.peek().get(value).cloned());
        restore_mounted_focus(node);
    });

    let search_label = if model_panel {
        "Search models"
    } else {
        "Search agents"
    };
    let list_id = if field {
        "runtime-field-options"
    } else {
        "runtime-options"
    };
    let key_prefix = if mac { "⌘" } else { "Ctrl+" };
    let title = {
        let name = if provider.is_empty() {
            model.clone()
        } else {
            format!("{provider}/{model}")
        };
        if effort.is_empty() {
            name
        } else {
            format!("{name} · {effort}")
        }
    };
    let width = measured()
        // Only the model panel widens the pill (its provider slides in).
        .map(|(closed, open)| format!("width:{}px;", if model_panel { open } else { closed }))
        .unwrap_or_default();
    let room = placement()
        .map(|p| {
            format!(
                "--runtime-room:{}px;--runtime-inset:{}px;--runtime-height:{}px;",
                p.room, p.inset, p.height
            )
        })
        .unwrap_or_default();
    let down = field && placement().is_some_and(|p| p.down);
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion((a.system)()));
    let has_efforts = !efforts.is_empty();
    let groups = Rc::new(groups);
    let root_groups = groups.clone();
    let search_groups = groups.clone();
    let root_selected = selected_group.clone();
    let search_selected = selected_group;
    let key_items = items.clone();
    let search_items = items.clone();
    let effort_values = Rc::new(
        efforts
            .iter()
            .map(|option| option.value.clone())
            .collect::<Vec<_>>(),
    );
    let empty = if model_panel && favorites_on && current_group == FAVORITES && needle.is_empty() {
        format!("No favorites yet. Press {key_prefix}D on a model to add it.")
    } else {
        "No results found.".to_owned()
    };
    let show_pools = model_panel && current_group == POOLS && needle.is_empty();

    rsx! {
        Div {
            class: match (field, down) { (true, true) => "runtime-control in-settings down", (true, false) => "runtime-control in-settings", _ => "runtime-control" },
            role: "group",
            aria_label: if field { aria_label.clone() } else { "Conversation model configuration".to_owned() },
            "data-reduced": reduced.to_string(),
            style: "{width}{room}",
            onmounted: move |node| root.set(Some(node)),
            onkeydown: move |event: KeyboardEvent| {
                if event.is_composing() || composing() || !event.default_action_enabled() { return; }
                let Some(now) = *open.peek() else { return };
                let key = picker_key(event.key(), event.modifiers());
                if event.is_auto_repeating() && matches!(key, Key::Escape | Key::Enter) {
                    event.prevent_default();
                    event.stop_propagation();
                    return;
                }
                let command = event.modifiers().contains(if mac { Modifiers::META } else { Modifiers::CONTROL });
                match &key {
                    Key::Character(text) if command && text.len() == 1 && text.chars().all(|c| ('1'..='9').contains(&c)) => {
                        let index = text.parse::<usize>().unwrap_or(1) - 1;
                        if let Some(row) = key_items.get(index) { choose.call(row.value.clone()); }
                    }
                    Key::Character(text) if command && favorites_on && now.panel == RuntimePanel::Model && text.eq_ignore_ascii_case("d") => {
                        if let Some(row) = key_items.get(highlighted) { toggle_favorite.call(row.value.clone()); }
                    }
                    Key::ArrowLeft | Key::ArrowRight if now.panel == RuntimePanel::Model
                        && group.peek().clone().unwrap_or_else(|| root_selected.clone()) == POOLS => {
                        let step = if key == Key::ArrowLeft { -1 } else { 1 };
                        let Some(next) = next_group(&root_groups, POOLS, step, false) else { return };
                        pick_group.call(next);
                    }
                    Key::Escape => close.call(true),
                    _ => return,
                }
                event.prevent_default();
                event.stop_propagation();
            },
            if active {
                Button { class: "runtime-dismiss", r#type: "button", tabindex: "-1", aria_hidden: "true", aria_label: "Close",
                    onclick: move |_| close.call(false),
                }
            }
            div { class: match (active, disabled) { (true, _) if model_panel => "runtime-trigger runtime-split expanded reveal", (true, _) => "runtime-trigger runtime-split expanded", (false, true) => "runtime-trigger runtime-split disabled", _ => "runtime-trigger runtime-split" },
                Button { class: "runtime-seg runtime-agent", r#type: "button", disabled,
                    aria_label: "Agent: {agent}", aria_haspopup: "dialog", aria_expanded: (panel == Some(RuntimePanel::Agent)).to_string(), title: "Agent",
                    onmounted: move |node| agent_button.set(Some(node)),
                    onclick: move |_| show.call(RuntimePanel::Agent),
                    onkeydown: move |event: KeyboardEvent| if !active && matches!(event.key(), Key::ArrowUp | Key::ArrowDown) {
                        event.prevent_default();
                        show.call(RuntimePanel::Agent);
                    },
                    "{agent}"
                }
                span { class: "runtime-separator", aria_hidden: "true", "|" }
                Button { class: "runtime-seg runtime-model-seg", r#type: "button", disabled,
                    aria_label: "Model: {title}", aria_haspopup: "dialog", aria_expanded: model_panel.to_string(), title: title.clone(),
                    onmounted: move |node| model_button.set(Some(node)),
                    onclick: move |_| show.call(RuntimePanel::Model),
                    onkeydown: move |event: KeyboardEvent| if !active && matches!(event.key(), Key::ArrowUp | Key::ArrowDown) {
                        event.prevent_default();
                        show.call(RuntimePanel::Model);
                    },
                    ModelText { provider: provider.clone(), model: model.clone(), effort: effort.clone(), reveal: model_panel }
                }
            }
            for (index, with_agent, label) in [(0, true, model.clone()), (1, true, model.clone()), (2, false, model.clone()), (3, false, cut_short(&model))] {
                Div { class: if index == 1 { "runtime-trigger runtime-size-probe expanded reveal" } else { "runtime-trigger runtime-size-probe" },
                    aria_hidden: "true", inert: "true",
                    onmounted: move |node| probes.write()[index] = Some(node),
                    onresize: move |_| resized += 1,
                    if with_agent {
                        span { class: "runtime-agent", "{agent}" }
                        span { class: "runtime-separator", aria_hidden: "true", "|" }
                    }
                    ModelText { provider: provider.clone(), model: label, effort: effort.clone(), reveal: index == 1 }
                }
            }
            if let Some(now) = current {
                Div {
                    class: if model_panel && has_efforts { "runtime-menu runtime-panel with-side" } else { "runtime-menu runtime-panel" },
                    role: "dialog", tabindex: "-1",
                    aria_label: match (now.panel, field) { (RuntimePanel::Agent, _) => "Agent".to_owned(), (RuntimePanel::Model, true) if !aria_label.is_empty() => aria_label.clone(), _ => "Model and effort".to_owned() },
                    div { class: "runtime-panel-body",
                        if model_panel {
                            div { class: "runtime-strip", role: "group", aria_label: "Providers",
                                for (index, name) in groups.iter().enumerate() {
                                    Fragment { key: "{name}",
                                        Button { class: "runtime-strip-item", r#type: "button", tabindex: "-1",
                                            aria_label: group_label(name.as_str()), title: group_label(name.as_str()),
                                            aria_pressed: (*name == current_group && needle.is_empty()).to_string(),
                                            onclick: { let name = name.clone(); move |_| pick_group.call(name.clone()) },
                                            if name == FAVORITES {
                                                LineIcon { size: 16, path { d: STAR } }
                                            } else if name == POOLS {
                                                SkIcon { name: "layers", size: 16 }
                                            } else if let Some(known) = kanto_contracts::providers::inventory::find_provider(name) {
                                                crate::features::provider_settings::ProviderLogo { logo_svg: known.logo_svg }
                                            } else {
                                                span { "{group_label(name.as_str()).chars().next().unwrap_or('?')}" }
                                            }
                                        }
                                        if index == 0 { span { class: "runtime-strip-line", aria_hidden: "true" } }
                                    }
                                }
                            }
                        }
                        if show_pools {
                            div { class: "runtime-panel-main runtime-pools",
                                {pools.clone().unwrap_or_else(VNode::empty)}
                            }
                        } else {
                            div { class: "runtime-panel-main",
                                div { class: "runtime-panel-search",
                                    SkIcon { name: "search", size: 14 }
                                    Input { r#type: "search", role: "combobox", aria_autocomplete: "list", aria_expanded: "true",
                                        aria_controls: list_id, aria_label: search_label,
                                        aria_activedescendant: if items.is_empty() { None } else { Some(format!("{list_id}-{highlighted}")) },
                                        placeholder: if model_panel { "Search models…" } else { "Search agents…" },
                                        autocomplete: "off", spellcheck: "false", autofocus: !now.effort,
                                        value: "{query}",
                                        oncompositionstart: move |_| composing.set(true),
                                        oncompositionend: move |_| composing.set(false),
                                        oninput: move |event: FormEvent| {
                                            query.set(event.value());
                                            highlight.set(Some(0));
                                        },
                                        onkeydown: move |event: KeyboardEvent| {
                                            if event.is_composing() || composing() { return; }
                                            let key = picker_key(event.key(), event.modifiers());
                                            let empty = query.peek().is_empty();
                                            let at = group.peek().clone().unwrap_or_else(|| search_selected.clone());
                                            match key {
                                                Key::Tab if model_panel => {
                                                    let step = if event.modifiers().contains(Modifiers::SHIFT) { -1 } else { 1 };
                                                    if let Some(next) = next_group(&search_groups, &at, step, true) { pick_group.call(next); }
                                                }
                                                Key::ArrowRight if model_panel && empty => {
                                                    if has_efforts {
                                                        focus_effort.call(());
                                                    } else if let Some(next) = next_group(&search_groups, &at, 1, false) {
                                                        pick_group.call(next);
                                                    }
                                                }
                                                Key::ArrowLeft if model_panel && empty => {
                                                    let Some(next) = next_group(&search_groups, &at, -1, false) else { return };
                                                    pick_group.call(next);
                                                }
                                                Key::ArrowDown | Key::ArrowUp => {
                                                    if let Some(next) = bounded(highlighted, if key == Key::ArrowDown { 1 } else { -1 }, search_items.len()) {
                                                        highlight.set(Some(next));
                                                        reveal.set(Some(search_items[next].value.clone()));
                                                    }
                                                }
                                                Key::Enter => {
                                                    if !event.is_auto_repeating() {
                                                        if let Some(row) = search_items.get(highlighted) { choose.call(row.value.clone()); }
                                                    }
                                                }
                                                _ => return,
                                            }
                                            event.prevent_default();
                                            event.stop_propagation();
                                        },
                                    }
                                    if !query().is_empty() {
                                        Button { class: "runtime-panel-search-clear", r#type: "button", tabindex: "-1", aria_label: "Clear search",
                                            onclick: move |_| {
                                                query.set(String::new());
                                                highlight.set(Some(0));
                                                crate::primitives::focus::request(search_label);
                                            },
                                            SkIcon { name: "x", size: 13 }
                                        }
                                    }
                                }
                                if model_panel && needle.is_empty() {
                                    h3 { class: "runtime-group-name", "{group_label(current_group.as_str())}" }
                                }
                                div { class: "runtime-options", id: list_id, role: "listbox", aria_label: if model_panel { "Models" } else { "Agents" },
                                    onmounted: move |node| list_node.set(Some(node)),
                                    for (index, row) in items.iter().enumerate() {
                                        Fragment { key: "{row.value}",
                                            if let Some(head) = &heads[index] {
                                                p { class: "runtime-group-name runtime-group-inline", aria_hidden: "true", "{head}" }
                                            }
                                            Button { id: "{list_id}-{index}", class: if index == highlighted { "runtime-option highlighted" } else { "runtime-option" },
                                                r#type: "button", role: "option", tabindex: "-1",
                                                aria_selected: (row.value == selected_value).to_string(),
                                                title: row_title(row),
                                                onmounted: { let value = row.value.clone(); move |node: MountedEvent| { row_nodes.write().insert(value.clone(), node); } },
                                                onmouseenter: move |_| highlight.set(Some(index)),
                                                onclick: { let value = row.value.clone(); move |event: MouseEvent| {
                                                    event.stop_propagation();
                                                    choose.call(value.clone());
                                                } },
                                                span { "{row.label}" }
                                                if model_panel && twice.contains(&row.label) {
                                                    small { class: "runtime-option-from", "{provider_name(&row.detail)}" }
                                                }
                                                if index < 9 {
                                                    kbd { class: "runtime-option-key", "{key_prefix}{index + 1}" }
                                                }
                                                span { class: "runtime-option-check",
                                                    if row.value == selected_value { SkIcon { name: "check", size: 13 } }
                                                }
                                            }
                                        }
                                    }
                                    if items.is_empty() {
                                        p { class: "runtime-empty", "{empty}" }
                                    }
                                }
                            }
                        }
                        if model_panel && has_efforts {
                            div { class: "runtime-side", role: "group", aria_label: "Effort",
                                div { class: "runtime-side-head", span { "Effort" } small { "{model}" } }
                                div { class: "runtime-side-options", role: "listbox", aria_label: "Effort levels",
                                    for (index, option) in efforts.iter().enumerate() {
                                        Button { key: "{option.value}", class: "runtime-option", r#type: "button", role: "option", tabindex: "-1",
                                            aria_selected: (option.value == effort_selected).to_string(),
                                            title: option.detail.clone(),
                                            onmounted: {
                                                let value = option.value.clone();
                                                let target = effort_target.clone();
                                                move |node: MountedEvent| {
                                                    if open.peek().is_some_and(|open| open.effort) && target.as_ref() == Some(&value) {
                                                        restore_mounted_focus(Some(node.clone()));
                                                    }
                                                    effort_nodes.write().insert(value.clone(), node);
                                                }
                                            },
                                            onkeydown: {
                                                let values = effort_values.clone();
                                                move |event: KeyboardEvent| {
                                                    let key = picker_key(event.key(), event.modifiers());
                                                    match key {
                                                        Key::ArrowDown | Key::ArrowUp => {
                                                            let next = bounded(index, if key == Key::ArrowDown { 1 } else { -1 }, values.len());
                                                            restore_mounted_focus(next.and_then(|next| effort_nodes.peek().get(&values[next]).cloned()));
                                                        }
                                                        Key::ArrowLeft => crate::primitives::focus::request("Search models"),
                                                        _ => return,
                                                    }
                                                    event.prevent_default();
                                                    event.stop_propagation();
                                                }
                                            },
                                            onclick: { let value = option.value.clone(); move |event: MouseEvent| {
                                                event.stop_propagation();
                                                on_effort.call(value.clone());
                                                close.call(true);
                                            } },
                                            span { "{option.label}" }
                                            span { class: "runtime-option-check",
                                                if option.value == effort_selected { SkIcon { name: "check", size: 13 } }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if model_panel && !speeds.is_empty() {
                        div { class: "runtime-panel-foot", role: "group", aria_label: "Speed",
                            for option in speeds.iter() {
                                Button { key: "{option.value}", class: "runtime-speed", r#type: "button",
                                    aria_pressed: (option.value == speed_selected).to_string(),
                                    title: option.notice.clone().unwrap_or_default(),
                                    onclick: { let value = option.value.clone(); move |_| on_speed.call(value.clone()) },
                                    if option.label != "Standard" { LineIcon { size: 12, stroke: 2.0, path { d: ZAP } } }
                                    "{option.label}"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The model part of the pill: "Provider/" slides in before the name while a panel is open.
#[component]
fn ModelText(provider: String, model: String, effort: String, reveal: bool) -> Element {
    rsx! {
        span { class: "runtime-model",
            span { class: "runtime-provider", aria_hidden: (!reveal).to_string(),
                span { if !provider.is_empty() { "{provider}/" } }
            }
            "{model}"
        }
        if !effort.is_empty() {
            span { class: "runtime-separator", aria_hidden: "true", "|" }
            span { class: "runtime-effort", "{effort}" }
        }
        SkIcon { name: "chevron", size: 12 }
    }
}

/// Favorite models, saved per owner; Ctrl+D on a highlighted model toggles one.
fn use_favorites(app: Option<Signal<AppState>>) -> (Signal<Vec<String>>, Callback<String>) {
    let mut favorites = use_signal(Vec::<String>::new);
    let mut ready = use_signal(|| false);
    let mut saving = use_signal(|| false);
    let notices = crate::features::notice::use_notices();
    let scope = app.map(|app| {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.chat.selected_chat,
            state.chat.attachment_epoch,
            state.projects.selected_id.clone(),
        )
    });
    let _read = use_resource(use_reactive!(|scope| {
        let _ = &scope;
        let source = app.map(crate::features::run_view::capture);
        async move {
            let Some(source) = source else { return };
            let mut delay = std::time::Duration::from_millis(250);
            while source.current() {
                use crate::platform::preferences::{self, Preference};
                let result = match preferences::load(Preference::FavoriteModels).await {
                    Ok(Some(raw)) => {
                        serde_json::from_str::<Vec<String>>(&raw).map_err(|_| String::new())
                    }
                    Ok(None) => Ok(Vec::new()),
                    Err(error) => Err(error),
                };
                if !source.current() {
                    return;
                }
                if apply_favorites_read(&mut favorites.write(), result) {
                    ready.set(true);
                    return;
                }
                futures_timer::Delay::new(delay).await;
                delay = (delay * 2).min(std::time::Duration::from_secs(5));
            }
        }
    }));
    let toggle = use_callback(move |value: String| {
        if !ready() || saving() {
            return;
        }
        let next = toggled_favorite(&favorites.peek(), &value);
        saving.set(true);
        spawn(async move {
            use crate::platform::preferences::{self, Preference};
            let result = match serde_json::to_string(&next) {
                Ok(raw) => preferences::save(Preference::FavoriteModels, raw).await,
                Err(error) => Err(error.to_string()),
            };
            match result {
                Ok(()) => favorites.set(next),
                Err(_) => notices.show("Couldn't save your favorites."),
            }
            saving.set(false);
        });
    });
    (favorites, toggle)
}

fn matches_query(option: &RuntimePickerOption, needle: &str, with_value: bool) -> bool {
    needle.is_empty()
        || option.label.to_lowercase().contains(needle)
        || option.detail.to_lowercase().contains(needle)
        || (with_value && option.value.to_lowercase().contains(needle))
}

/// The provider part of a model row's detail ("Provider · …").
fn provider_name(detail: &str) -> String {
    detail.split(" · ").next().unwrap_or_default().to_owned()
}

/// A row's tooltip: its detail, then any notice about choosing it.
fn row_title(option: &RuntimePickerOption) -> String {
    match &option.notice {
        Some(notice) if option.detail.is_empty() => notice.clone(),
        Some(notice) => format!("{}\n{notice}", option.detail),
        None => option.detail.clone(),
    }
}

/// The next strip group; `wrap` goes round from the last to the first (Tab).
fn next_group(groups: &[String], current: &str, step: isize, wrap: bool) -> Option<String> {
    let len = groups.len() as isize;
    if len == 0 {
        return None;
    }
    let at = groups
        .iter()
        .position(|group| group == current)
        .map_or(-1, |at| at as isize);
    let next = at + step;
    if !wrap && !(0..len).contains(&next) {
        return None;
    }
    groups.get(next.rem_euclid(len) as usize).cloned()
}

/// One step through a list, stopping at its ends.
pub(super) fn bounded(at: usize, step: isize, len: usize) -> Option<usize> {
    (len > 0).then(|| (at as isize + step).clamp(0, len as isize - 1) as usize)
}

/// How far the list scrolls (logical pixels) to show a row; None when it shows.
pub(super) fn reveal_delta(row: (f64, f64), list: (f64, f64), scale: f64) -> Option<f64> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    if row.0 < list.0 {
        Some((row.0 - list.0) / scale)
    } else if row.1 > list.1 {
        Some((row.1 - list.1) / scale)
    } else {
        None
    }
}

/// A tight toolbar lets the model name shrink to about six letters.
fn cut_short(model: &str) -> String {
    if model.chars().count() <= 7 {
        return model.to_owned();
    }
    model.chars().take(6).chain(['…']).collect()
}

fn logical_widths(closed: f64, expanded: f64, scale: f64) -> Option<(f64, f64)> {
    Some((
        layout::logical_length(closed, scale)?.ceil(),
        layout::logical_length(expanded, scale)?.ceil(),
    ))
}

/// A model with no reported name still reads as a name: "claude-haiku-5-5"
/// becomes "Claude Haiku 5.5", never the bare id.
pub(crate) fn readable_model_label(id: &str) -> String {
    let name = id.rsplit('/').next().unwrap_or(id);
    let mut words = Vec::<String>::new();
    let mut numeric = false;
    for part in name.split(['-', '_', ' ']).filter(|part| !part.is_empty()) {
        let short_number = part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit());
        if short_number && numeric {
            if let Some(last) = words.last_mut() {
                last.push('.');
                last.push_str(part);
                continue;
            }
        }
        numeric = short_number;
        words.push(if part.eq_ignore_ascii_case("gpt") {
            "GPT".to_owned()
        } else {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        });
    }
    words.join(" ")
}

fn apply_favorites_read(favorites: &mut Vec<String>, result: Result<Vec<String>, String>) -> bool {
    if let Ok(value) = result {
        *favorites = value;
        true
    } else {
        false
    }
}

fn toggled_favorite(favorites: &[String], value: &str) -> Vec<String> {
    let mut next = favorites.to_vec();
    if next.iter().any(|favorite| favorite == value) {
        next.retain(|favorite| favorite != value);
    } else {
        next.push(value.to_owned());
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings_controls::model_picker_value;

    #[test]
    fn measured_widths_preserve_small_labels_and_normalize_zoom_without_padding() {
        assert_eq!(logical_widths(101.2, 126.2, 1.0), Some((102.0, 127.0)));
        assert_eq!(logical_widths(202.4, 252.4, 2.0), Some((102.0, 127.0)));
        assert_eq!(logical_widths(0.0, 126.2, 1.0), None);
        assert_eq!(logical_widths(101.2, 126.2, 0.0), None);
        assert_eq!(logical_widths(f64::NAN, 126.2, 1.0), None);
    }

    #[test]
    fn strip_arrows_stop_at_the_edges_and_tab_wraps() {
        let groups = ["", "__pools__", "a", "b"].map(str::to_owned);
        assert_eq!(next_group(&groups, "", -1, false), None);
        assert_eq!(next_group(&groups, "b", 1, false), None);
        assert_eq!(next_group(&groups, "", 1, false), Some("__pools__".into()));
        assert_eq!(
            next_group(&groups, "a", -1, false),
            Some("__pools__".into())
        );
        assert_eq!(next_group(&groups, "b", 1, true), Some("".into()));
        assert_eq!(next_group(&groups, "", -1, true), Some("b".into()));
        assert_eq!(next_group(&[], "", 1, true), None);
    }

    #[test]
    fn rows_step_within_the_list_and_scroll_only_by_what_is_hidden() {
        assert_eq!(bounded(0, -1, 3), Some(0));
        assert_eq!(bounded(2, 1, 3), Some(2));
        assert_eq!(bounded(1, 1, 3), Some(2));
        assert_eq!(bounded(0, 1, 0), None);
        assert_eq!(reveal_delta((110.0, 138.0), (100.0, 400.0), 1.0), None);
        assert_eq!(
            reveal_delta((80.0, 108.0), (100.0, 400.0), 1.0),
            Some(-20.0)
        );
        assert_eq!(reveal_delta((390.0, 418.0), (100.0, 400.0), 2.0), Some(9.0));
    }

    #[test]
    fn shortcuts_open_the_panel_that_holds_their_choice() {
        let agent = RuntimeOpen::request(RuntimePickerKind::Agent, true).unwrap();
        assert_eq!(
            (agent.panel, agent.effort, agent.direct),
            (RuntimePanel::Agent, false, true)
        );
        let effort = RuntimeOpen::request(RuntimePickerKind::Variant, true).unwrap();
        assert_eq!((effort.panel, effort.effort), (RuntimePanel::Model, true));
        assert_eq!(
            RuntimeOpen::request(RuntimePickerKind::Agent, false).map(|open| open.panel),
            Some(RuntimePanel::Model)
        );
        assert_eq!(
            RuntimeOpen::request(RuntimePickerKind::Speed, true).map(|open| open.panel),
            Some(RuntimePanel::Model)
        );
        assert_eq!(RuntimeOpen::request(RuntimePickerKind::Project, true), None);
    }

    #[test]
    fn a_model_without_a_name_reads_as_one() {
        assert_eq!(readable_model_label("claude-haiku-5-5"), "Claude Haiku 5.5");
        assert_eq!(readable_model_label("gpt-6.1-sol"), "GPT 6.1 Sol");
        assert_eq!(
            readable_model_label("openrouter/deepseek-v4.1-flash"),
            "Deepseek V4.1 Flash"
        );
        assert_eq!(
            readable_model_label("claude-3-5-sonnet-20241022"),
            "Claude 3.5 Sonnet 20241022"
        );
        assert_eq!(readable_model_label(""), "");
    }

    #[test]
    fn failed_favorites_read_keeps_saved_choices() {
        let mut favorites = vec!["saved".into()];
        assert!(!apply_favorites_read(
            &mut favorites,
            Err("private detail".into())
        ));
        assert_eq!(favorites, vec!["saved"]);
        assert!(apply_favorites_read(
            &mut favorites,
            Ok(vec!["next".into()])
        ));
        assert_eq!(favorites, vec!["next"]);
    }

    #[test]
    fn favorites_keep_provider_identity_and_toggle_without_duplicates() {
        let first = model_picker_value("a", "same-model");
        let second = model_picker_value("b", "same-model");
        let favorites = toggled_favorite(&[], &first);
        let favorites = toggled_favorite(&favorites, &second);
        assert_eq!(favorites, vec![first.clone(), second.clone()]);
        assert_eq!(toggled_favorite(&favorites, &first), vec![second]);
    }

    fn option(
        value: &str,
        provider: Option<&str>,
        label: &str,
        detail: &str,
    ) -> RuntimePickerOption {
        RuntimePickerOption {
            value: value.into(),
            provider_id: provider.map(str::to_owned),
            label: label.into(),
            detail: detail.into(),
            notice: None,
            group: None,
        }
    }

    #[derive(Clone, PartialEq)]
    struct Fixture {
        open: Option<RuntimeOpen>,
        efforts: bool,
        speeds: bool,
    }

    fn render(fixture: Fixture) -> String {
        fn root(fixture: Fixture) -> Element {
            let open = use_signal(|| fixture.open);
            let models = (0..12)
                .map(|index| {
                    option(
                        &model_picker_value("openai", &format!("m{index}")),
                        Some("openai"),
                        &format!("Model {index}"),
                        "OpenAI · 200K context",
                    )
                })
                .collect::<Vec<_>>();
            let efforts = if fixture.efforts {
                vec![
                    option("Low", None, "Low", ""),
                    option("High", None, "High", "Agent default"),
                ]
            } else {
                Vec::new()
            };
            let speeds = if fixture.speeds {
                vec![
                    option("Normal", None, "Standard", ""),
                    option("Fast", None, "Fast", ""),
                ]
            } else {
                Vec::new()
            };
            let effort = if fixture.efforts { "High" } else { "" };
            rsx! { RuntimeControl {
                open,
                agent: "Sisyphus",
                agents: vec![option("a1", None, "Sisyphus", "Agent"), option("a2", None, "Juno", "Agent")],
                agent_selected: "a1",
                on_agent: |_| {},
                model: "Model 1",
                provider: "OpenAI",
                models,
                model_selected: model_picker_value("openai", "m1"),
                on_model: |_| {},
                effort,
                efforts,
                effort_selected: "High",
                speeds,
                speed_selected: "Normal",
            } }
        }
        let mut dom = VirtualDom::new_with_props(root, fixture);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn the_pill_is_two_halves_with_the_provider_hidden_until_a_panel_opens() {
        let html = render(Fixture {
            open: None,
            efforts: true,
            speeds: false,
        });
        assert!(html.contains("aria-label=\"Agent: Sisyphus\""), "{html}");
        assert!(
            html.contains("aria-label=\"Model: OpenAI/Model 1 · High\""),
            "{html}"
        );
        assert!(html.contains("runtime-trigger runtime-split"));
        assert!(!html.contains("runtime-category"));
        assert!(!html.contains("role=\"dialog\""));
        let pill = html.split("runtime-size-probe").next().unwrap();
        assert!(
            pill.contains("class=\"runtime-provider\" aria-hidden=\"true\""),
            "{pill}"
        );
        assert!(pill.contains("OpenAI/"), "{pill}");
        assert!(
            pill.contains("class=\"runtime-effort\">High</span>"),
            "{pill}"
        );
        // The probes: closed, open (provider shown), no agent, and the name cut short.
        assert_eq!(html.matches("runtime-size-probe").count(), 4);
        assert_eq!(html.matches("runtime-size-probe expanded").count(), 1);
    }

    #[test]
    fn the_model_panel_has_the_strip_search_efforts_and_speeds() {
        let html = render(Fixture {
            open: Some(RuntimeOpen::panel(RuntimePanel::Model)),
            efforts: true,
            speeds: true,
        });
        assert!(html.contains("runtime-trigger runtime-split expanded"));
        assert!(
            html.contains("class=\"runtime-provider\" aria-hidden=\"false\""),
            "{html}"
        );
        assert!(html.contains("runtime-menu runtime-panel with-side"));
        assert!(html.contains("aria-label=\"Model and effort\""));
        assert!(html.contains("aria-label=\"Providers\""));
        assert!(html.contains("placeholder=\"Search models…\""));
        assert!(html.contains("role=\"combobox\""));
        assert!(html.contains(">OpenAI</h3>"), "{html}");
        assert_eq!(html.matches("role=\"option\"").count(), 12 + 2);
        assert!(html.contains("Ctrl+1") || html.contains("⌘1"));
        assert!(html.contains("Ctrl+9") || html.contains("⌘9"));
        assert!(!html.contains("Ctrl+10") && !html.contains("⌘10"));
        assert!(html.contains("role=\"group\" aria-label=\"Effort\""));
        assert!(html.contains("aria-label=\"Effort levels\""));
        assert!(html.contains("role=\"group\" aria-label=\"Speed\""));
        let (standard, fast) = html.split_once("Standard</button>").unwrap();
        assert!(!standard.rsplit("<button").next().unwrap().contains("<svg"));
        assert!(fast.contains("<svg") && fast.contains("Fast</button>"));
        assert!(!html.contains("runtime-category"));
    }

    #[test]
    fn without_efforts_the_model_panel_stays_360_wide_and_the_agent_panel_searches() {
        let model = render(Fixture {
            open: Some(RuntimeOpen::panel(RuntimePanel::Model)),
            efforts: false,
            speeds: false,
        });
        assert!(model.contains("class=\"runtime-menu runtime-panel\""));
        assert!(!model.contains("aria-label=\"Effort\""));
        assert!(!model.contains("aria-label=\"Speed\""));
        let agent = render(Fixture {
            open: Some(RuntimeOpen::panel(RuntimePanel::Agent)),
            efforts: true,
            speeds: true,
        });
        assert!(agent.contains("aria-label=\"Agent\""));
        assert!(agent.contains("placeholder=\"Search agents…\""));
        assert!(!agent.contains("aria-label=\"Providers\""));
        assert!(!agent.contains("aria-label=\"Speed\""));
        assert_eq!(agent.matches("role=\"option\"").count(), 2);
        assert_eq!(
            agent.matches("aria-selected=\"true\"").count(),
            1,
            "{agent}"
        );
    }
}
