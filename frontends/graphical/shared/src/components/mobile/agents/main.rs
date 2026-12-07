use crate::features::settings_controls::SettingsBackButton;
use crate::primitives::controls::{Button, Div, Input, Section, Textarea};
use dioxus::prelude::*;

use crate::components::shared::modals::NoSubagentsDialog;
use crate::features::agents::state::is_last_subagent;
use crate::features::agents::state::AgentConfig;
use crate::features::provider_catalog::state::thinking_options_for_model;
use crate::models::AppState;
use kanto_contracts::providers::ThinkingVariant;

#[derive(Clone, PartialEq, Eq)]
enum AgentPage {
    List,
    Detail(String),
}

#[component]
pub(crate) fn MobileAgentDrawer(
    open: bool,
    mut app: Signal<AppState>,
    on_close: EventHandler<()>,
) -> Element {
    let mut page = use_signal(|| AgentPage::List);
    // A detail page steps back to the list, then the drawer closes.
    let mut confirm_disable_subagent = use_signal(|| Option::<String>::None);
    let subagent_role_button = use_signal(|| Option::<MountedEvent>::None);
    let mut last_detail = use_signal(|| Option::<String>::None);
    use_effect(move || {
        if let AgentPage::Detail(id) = page() {
            last_detail.set(Some(id));
        }
    });
    let snapshot = app.read();
    let class_name = format!("{}{}", "mobile-agent-page mobile-editor fixed inset-0 [z-index:3390] overflow-hidden [background:var(--bg-main)] [color:var(--text-primary)] invisible pointer-events-none [transform:translate3d(100%,_0,_0)] [transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1),_visibility_0s_linear_0.35s] [&.open]:visible [&.open]:pointer-events-auto [&.open]:[transform:translate3d(0,_0,_0)] [&.open]:[transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1)]", if open { " open" } else { "" });
    let current_page = page();
    let escape_page = current_page.clone();
    let detail_agent = match current_page.clone() {
        AgentPage::Detail(id) => snapshot
            .agents
            .items
            .iter()
            .find(|agent| agent.id == id)
            .cloned()
            .or_else(|| snapshot.agents.items.first().cloned()),
        AgentPage::List => snapshot
            .agents
            .items
            .iter()
            .find(|agent| Some(&agent.id) == last_detail.read().as_ref())
            .cloned(),
    };

    let mut create_agent = move || {
        if app.peek().configuration_pending {
            return;
        }
        let next_number = app.read().agents.items.len() + 1;
        let id = format!("agent-{next_number}");
        let provider = app.read().effective_provider();
        let model = app.read().effective_model();
        let agent = AgentConfig {
            tools: None,
            id: id.clone(),
            name: format!("Agent {next_number}"),
            is_main_agent: true,
            is_subagent: false,
            description: String::new(),
            icon: "agent".to_owned(),
            provider,
            model,
            model_selection: None,
            default_thinking_variant: ThinkingVariant::Default.label().into(),
            prompt: String::new(),
            tail: None,
        };
        app.write().agents.items.push(agent.clone());
        persist_agent(app, agent);
        page.set(AgentPage::Detail(id));
    };

    rsx! {
        Section {
            id: "mobile-agent-drawer",
            class: class_name,
            role: "dialog",
            aria_label: "Agents",
            oncompositionstart: move |_| crate::features::configuration::composition(app,true),
            oncompositionend: move |_| crate::features::configuration::composition(app,false),
            aria_modal: if open { "true" } else { "false" },
            tabindex: "-1",
            inert: if open { None } else { Some("true") },
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default();
                event.stop_propagation();
                if confirm_disable_subagent().is_some() {
                    confirm_disable_subagent.set(None);
                    restore_focus(subagent_role_button());
                } else if matches!(&escape_page, AgentPage::Detail(_)) {
                    page.set(AgentPage::List);
                    focus_agent_list();
                } else {
                    on_close.call(());
                }
            },
            if open { AgentBack { page, confirm_disable_subagent, subagent_role_button, on_close } }
            Div { class: "mobile-agent-view-stack relative w-full h-full overflow-hidden",
                Div {
                    class: if current_page == AgentPage::List { "mobile-agent-view absolute inset-0 flex min-w-0 flex-col overflow-hidden pointer-events-none [transform:translate3d(100%,_0,_0)] [transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1),_opacity_0.2s_ease] [&.active]:pointer-events-auto [&.active]:[transform:translate3d(0,_0,_0)] [&.behind]:opacity-0 [&.behind]:[transform:translate3d(-20%,_0,_0)] list-view active" } else { "mobile-agent-view absolute inset-0 flex min-w-0 flex-col overflow-hidden pointer-events-none [transform:translate3d(100%,_0,_0)] [transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1),_opacity_0.2s_ease] [&.active]:pointer-events-auto [&.active]:[transform:translate3d(0,_0,_0)] [&.behind]:opacity-0 [&.behind]:[transform:translate3d(-20%,_0,_0)] list-view behind" },
                    aria_hidden: current_page != AgentPage::List,
                    inert: if current_page == AgentPage::List { None } else { Some("true") },
                    MobileAgentList {
                        app,
                        agents: snapshot.agents.items.clone(),
                        selected_id: snapshot.effective_agent_id(),
                        on_open: move |id: String| page.set(AgentPage::Detail(id)),
                        on_activate: move |id: String| { app.with_mut(|state| state.select_chat_agent(&id)); },
                        on_create: move |_| create_agent(),
                        on_close: move |_| on_close.call(()),
                    }
                }

                Div {
                    class: if matches!(&current_page, AgentPage::Detail(_)) { "mobile-agent-view absolute inset-0 flex min-w-0 flex-col overflow-hidden pointer-events-none [transform:translate3d(100%,_0,_0)] [transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1),_opacity_0.2s_ease] [&.active]:pointer-events-auto [&.active]:[transform:translate3d(0,_0,_0)] [&.behind]:opacity-0 [&.behind]:[transform:translate3d(-20%,_0,_0)] detail-view active" } else { "mobile-agent-view absolute inset-0 flex min-w-0 flex-col overflow-hidden pointer-events-none [transform:translate3d(100%,_0,_0)] [transition:transform_0.35s_cubic-bezier(0.32,_0.72,_0,_1),_opacity_0.2s_ease] [&.active]:pointer-events-auto [&.active]:[transform:translate3d(0,_0,_0)] [&.behind]:opacity-0 [&.behind]:[transform:translate3d(-20%,_0,_0)] detail-view" },
                    aria_hidden: !matches!(&current_page, AgentPage::Detail(_)),
                    inert: if matches!(&current_page, AgentPage::Detail(_)) { None } else { Some("true") },
                    if let Some(agent) = detail_agent {
                        AgentDetailPage {
                            agent: agent.clone(),
                            is_active: snapshot.effective_agent_id() == agent.id,
                            app,
                            confirm_disable_subagent,
                            subagent_role_button,
                            on_back: move |_| {
                                page.set(AgentPage::List);
                                focus_agent_list();
                            },
                        }
                    }
                }
            }
            if let Some(agent_id) = confirm_disable_subagent() {
                NoSubagentsDialog {
                    on_cancel: move |_| {
                        confirm_disable_subagent.set(None);
                        restore_focus(subagent_role_button());
                    },
                    on_confirm: move |_| {
                        update_agent(&mut app, &agent_id, |agent| agent.is_subagent = false);
                        confirm_disable_subagent.set(None);
                        restore_focus(subagent_role_button());
                    },
                }
            }
        }
    }
}

#[component]
fn AgentBack(
    mut page: Signal<AgentPage>,
    mut confirm_disable_subagent: Signal<Option<String>>,
    subagent_role_button: Signal<Option<MountedEvent>>,
    on_close: EventHandler<()>,
) -> Element {
    crate::features::back::use_back_handler(move || {
        if confirm_disable_subagent().is_some() {
            confirm_disable_subagent.set(None);
            restore_focus(subagent_role_button());
        } else if matches!(page(), AgentPage::Detail(_)) {
            page.set(AgentPage::List);
            focus_agent_list();
        } else {
            on_close.call(());
        }
        true
    });
    rsx! {}
}

#[component]
fn MobileAgentList(
    app: Signal<AppState>,
    agents: Vec<AgentConfig>,
    selected_id: String,
    on_open: EventHandler<String>,
    on_activate: EventHandler<String>,
    on_create: EventHandler<()>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        SettingsBackButton { id: Some("mobile-agents-list-focus"), label: "Back to settings", on_back: on_close, title: Some("Agents") }
        Div { class: "mobile-agent-list-scroll native-settings-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 pb-6",
            Div { class: "mb-4", crate::features::configuration::ConfigurationActions { app, agents: true } }
            Div { class: "mobile-agent-list-intro [margin-bottom:20px] [padding:0_4px] [&_p]:[margin:0] [&_p]:[color:var(--text-tertiary)] [&_p]:[font-size:13px] [&_p]:[line-height:1.5]",
                p { "Main agents handle chats. Subagents handle delegated work." }
            }

            Div { class: "mobile-agent-list-group flex flex-col",
                for agent in agents.iter().cloned() {
                    AgentListCard {
                        agent: agent.clone(),
                        active: selected_id == agent.id,
                        available: app.read().published_agents().iter().any(|profile| profile.id == agent.id && profile.is_main_agent),
                        on_open: move |id: String| on_open.call(id),
                        on_activate: move |id: String| on_activate.call(id),
                    }
                }
            }
        }
        Div { class: "shrink-0 px-4 pb-4 pt-2",
            Button { class: "kanto-button min-h-11 w-full bg-kanto-primary text-kanto-inverse", disabled: app.read().configuration_pending,
                onclick: move |_| on_create.call(()), "Create agent" }
        }
    }
}

#[component]
fn AgentListCard(
    agent: AgentConfig,
    active: bool,
    available: bool,
    on_open: EventHandler<String>,
    on_activate: EventHandler<String>,
) -> Element {
    let class_name = "mobile-agent-card flex items-center gap-2 border-b border-kanto-border";
    let open_id = agent.id.clone();
    let activate_id = agent.id.clone();

    rsx! {
        Div { class: class_name,
            Button { class: "mobile-agent-card-main flex min-h-11 min-w-0 flex-1 items-center gap-3 border-0 bg-transparent px-2 py-2 text-left text-kanto-primary hover:bg-kanto-hover", onclick: move |_| on_open.call(open_id.clone()),
                Div { class: "flex min-w-0 flex-1 flex-col gap-1",
                    Div { class: "mobile-agent-card-name-row flex flex-wrap items-center gap-2",
                        span { class: "min-w-0 flex-1 truncate text-[14px] font-medium text-kanto-primary", "{agent.name}" }
                        span { class: "text-xs text-kanto-muted", if agent.is_main_agent && agent.is_subagent { "Main · Subagent" } else if agent.is_main_agent { "Main" } else if agent.is_subagent { "Subagent" } else { "Disabled" } }
                        if active { span { class: "text-xs text-kanto-primary", "Active" } }
                    }
                    span { class: "truncate text-xs text-kanto-muted", "{agent.description}" }
                    if agent.is_subagent { Div { class: "mobile-agent-card-meta flex flex-wrap [gap:8px] [margin-top:2px]",
                        span { class: "inline-flex min-w-0 items-center gap-1 text-xs text-kanto-muted [&_svg]:size-3",
                            svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                                circle { cx: "12", cy: "12", r: "3" }
                                path { d: "M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42" }
                            }
                            "{agent.model}"
                        }
                        span { class: "inline-flex items-center gap-1 text-xs text-kanto-muted [&_svg]:size-3",
                            svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                                path { d: "M9.663 17h4.673M12 3v1m6.364 1.636l-.707.707M21 12h-1M4 12H3m3.343-5.657l-.707-.707m2.828 9.9a5 5 0 117.072 0l-.548.547A3.374 3.374 0 0014 18.469V19a2 2 0 11-4 0v-.531c0-.895-.356-1.754-.988-2.386l-.548-.547z" }
                            }
                            "{agent.default_thinking_variant}"
                        }
                    } }
                }
                svg { class: "mobile-agent-card-chevron [width:18px] [height:18px] shrink-0 [color:var(--text-tertiary)] [opacity:0.5]", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                    path { d: "M9 5l7 7-7 7" }
                }
            }
            if !active && available {
                Div { class: "shrink-0",
                    Button {
                        class: "kanto-button bg-transparent text-kanto-secondary hover:bg-kanto-hover", aria_label: "Use {agent.name}",
                        onclick: move |_| on_activate.call(activate_id.clone()),
                        "Use"
                    }
                }
            }
        }
    }
}

#[component]
fn AgentDetailPage(
    agent: AgentConfig,
    is_active: bool,
    mut app: Signal<AppState>,
    mut confirm_disable_subagent: Signal<Option<String>>,
    mut subagent_role_button: Signal<Option<MountedEvent>>,
    on_back: EventHandler<()>,
) -> Element {
    let agent_id = agent.id.clone();
    let activate_id = agent_id.clone();
    let name_id = agent_id.clone();
    let main_role_id = agent_id.clone();
    let subagent_role_id = agent_id.clone();
    let description_id = agent_id.clone();
    let prompt_id = agent_id.clone();
    let model_agent_id = agent_id.clone();
    let provider_models = use_memo(move || {
        app.read()
            .model_catalogs()
            .into_iter()
            .flat_map(|(provider_id, models)| {
                models.into_iter().map(move |model| {
                    crate::components::shared::dropdown::DropdownOption {
                        value: crate::features::settings_controls::model_picker_value(
                            &provider_id,
                            &model.id,
                        ),
                        label: format!(
                            "{} · {}",
                            model.label,
                            kanto_contracts::providers::inventory::find_provider(&provider_id)
                                .map(|spec| spec.label)
                                .unwrap_or(&provider_id)
                        ),
                    }
                })
            })
            .collect::<Vec<_>>()
    });
    let provider_models = provider_models.read();
    let thinking_options = thinking_options_for_model(&app.read(), &agent.provider, &agent.model);
    let saved_effort = &agent.default_thinking_variant;
    let supported_label = agent.thinking_variant().label() == saved_effort;
    let available = app
        .read()
        .published_agents()
        .iter()
        .any(|profile| profile.id == agent.id && profile.is_main_agent);
    let description = if agent.description.trim().is_empty() {
        "No description yet".to_owned()
    } else {
        agent.description.clone()
    };

    rsx! {
        SettingsBackButton { label: "Back to agents", on_back, title: Some("Edit agent") }
        Div { class: "mobile-agent-detail-scroll native-settings-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 pb-10",
            Div { class: "mb-4", crate::features::configuration::ConfigurationActions { app, agents: true } }
            fieldset { class: "m-0 min-w-0 border-0 p-0", disabled: app.read().configuration_pending,
            Section { class: "mobile-agent-summary mb-4 flex flex-wrap items-center gap-3 border-b border-kanto-border pb-3",
                Div { class: "min-w-0 flex-1 [&_h2]:m-0 [&_h2]:text-base [&_h2]:font-medium [&_p]:m-0 [&_p]:text-xs [&_p]:text-kanto-muted",
                    h2 { "{agent.name}" }
                    p { "{description}" }
                }
                if available && !is_active {
                    Button {
                        class: "kanto-button bg-kanto-primary text-kanto-inverse",
                        onclick: move |_| { app.with_mut(|state| state.select_chat_agent(&activate_id)); },
                        "Set as Active"
                    }
                } else if available {
                    span { class: "text-xs text-kanto-muted", "Active" }
                }
            }

            // Identity Section
            Section { class: "mobile-agent-section [margin-bottom:24px]",
                h3 { class: "mobile-agent-section-title flex items-center [gap:8px] [margin:0_0_12px_4px] [color:var(--text-secondary)] [font-size:13px] [font-weight:600] [letter-spacing:0.02em] [text-transform:uppercase] [&_svg]:[width:16px] [&_svg]:[height:16px] [&_svg]:[opacity:0.6]",
                    svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                        path { d: "M16 7a4 4 0 11-8 0 4 4 0 018 0zM12 14a7 7 0 00-7 7h14a7 7 0 00-7-7z" }
                    }
                    "Identity"
                }
                Div { class: "mobile-agent-section-body",
                    label { class: "mobile-agent-input-group flex flex-col [gap:8px] [margin-bottom:16px] [&:last-child]:[margin-bottom:0]",
                        span { class: "mobile-agent-input-label [color:var(--text-secondary)] [font-size:13px] [font-weight:600]", "Name" }
                        Input {
                            class: "kanto-field",
                            value: "{agent.name}",
                            placeholder: "Agent name",
                            oninput: move |event: FormEvent| update_agent(&mut app, &name_id, |agent| agent.name = event.value()),
                        }
                    }
                    Div { class: "mobile-agent-input-group flex flex-col [gap:8px] [margin-bottom:16px]",
                        span { class: "mobile-agent-input-label [color:var(--text-secondary)] [font-size:13px] [font-weight:600]", "Where this agent can be used" }
                        p { class: "m-0 text-xs text-kanto-muted", "An agent can be a main agent, a subagent, or both." }
                        Div { class: "grid gap-2",
                            Button {
                                class: "agent-role",
                                aria_pressed: agent.is_main_agent,
                                onclick: move |_| {
                                    let enabled = !agent.is_main_agent;
                                    update_agent(&mut app, &main_role_id, move |draft| {
                                        draft.is_main_agent = enabled;
                                    });
                                },
                                strong { class: "min-w-0 flex-1 text-sm font-medium", "Main agent" }
                                span { class: "text-xs text-kanto-muted", if agent.is_main_agent { "Enabled" } else { "Disabled" } }
                            }
                            Button {
                                class: "agent-role",
                                aria_pressed: agent.is_subagent,
                                onmounted: move |event: MountedEvent| subagent_role_button.set(Some(event)),
                                onclick: move |_| {
                                    let enabled = !agent.is_subagent;
                                    let disabling_last = !enabled
                                        && is_last_subagent(&app.read().agents.items, &subagent_role_id);
                                    if disabling_last {
                                        confirm_disable_subagent.set(Some(subagent_role_id.clone()));
                                    } else {
                                        update_agent(&mut app, &subagent_role_id, move |draft| {
                                            draft.is_subagent = enabled;
                                        });
                                    }
                                },
                                strong { class: "min-w-0 flex-1 text-sm font-medium", "Subagent" }
                                span { class: "text-xs text-kanto-muted", if agent.is_subagent { "Enabled" } else { "Disabled" } }
                            }
                        }
                    }
                    if agent.is_subagent && !app.read().preferences.subagents_enabled {
                        p { class: "mb-4 text-xs text-kanto-muted", role: "status", "Subagents are turned off on this machine." }
                    }
                    if agent.is_subagent {
                        label { class: "mobile-agent-input-group flex flex-col [gap:8px] [margin-bottom:16px] [&:last-child]:[margin-bottom:0]",
                            span { class: "mobile-agent-input-label [color:var(--text-secondary)] [font-size:13px] [font-weight:600]", "When to use" }
                            Textarea {
                                class: "kanto-field",
                                value: "{agent.description}",
                                placeholder: "Explain to main agent when to pick this subagent",
                                oninput: move |event: FormEvent| update_agent(&mut app, &description_id, |agent| agent.description = event.value()),
                            }
                        }
                    }
                }
            }

            // Delegated runtime
            if agent.is_subagent {
            Section { class: "mobile-agent-section [margin-bottom:24px]",
                h3 { class: "mobile-agent-section-title flex items-center [gap:8px] [margin:0_0_12px_4px] [color:var(--text-secondary)] [font-size:13px] [font-weight:600] [letter-spacing:0.02em] [text-transform:uppercase] [&_svg]:[width:16px] [&_svg]:[height:16px] [&_svg]:[opacity:0.6]",
                    svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                        path { d: "M9.75 17L9 20l-1 1h8l-1-1-.75-3M3 13h18M5 17h14a2 2 0 002-2V5a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z" }
                    }
                    "Runtime"
                }
                Div { class: "mobile-agent-section-body",
                    p { class: "mb-3 text-xs text-kanto-muted", "Model used for delegated work. Direct chats use the model selected in the chat." }
                    crate::components::shared::dropdown::Dropdown {
                        aria_label: "Subagent model".to_owned(), searchable: true,
                        value: crate::features::settings_controls::model_picker_value(&agent.provider, &agent.model),
                        options: provider_models.clone(),
                        on_change: move |value: String| {
                            if let Some((provider, model)) = crate::features::settings_controls::parse_model_picker_value(&value) {
                                update_agent(&mut app, &model_agent_id, |agent| { agent.provider = provider; agent.model = model; });
                            }
                        },
                    }
                }
            }
            }

            // Only delegated runs use this profile's model/reasoning pin.
            if agent.is_subagent {
            Section { class: "mobile-agent-section [margin-bottom:24px]",
                h3 { class: "mobile-agent-section-title flex items-center [gap:8px] [margin:0_0_12px_4px] [color:var(--text-secondary)] [font-size:13px] [font-weight:600] [letter-spacing:0.02em] [text-transform:uppercase] [&_svg]:[width:16px] [&_svg]:[height:16px] [&_svg]:[opacity:0.6]",
                    svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                        path { d: "M9.663 17h4.673M12 3v1m6.364 1.636l-.707.707M21 12h-1M4 12H3m3.343-5.657l-.707-.707m2.828 9.9a5 5 0 117.072 0l-.548.547A3.374 3.374 0 0014 18.469V19a2 2 0 11-4 0v-.531c0-.895-.356-1.754-.988-2.386l-.548-.547z" }
                    }
                    "Thinking"
                }
                Div { class: "mobile-agent-section-body",
                    Div { class: "mobile-agent-chip-grid flex flex-wrap [gap:8px]",
                        if !supported_label {
                            span { class: "text-xs text-kanto-muted", "Unsupported: {saved_effort}" }
                            if thinking_options.is_empty() {
                                ThinkingChoice { app, agent_id: agent_id.clone(),
                                    label: "Default".to_owned(), variant: ThinkingVariant::Default, selected: false }
                            }
                        }
                        for option in thinking_options {
                            ThinkingChoice {
                                app,
                                agent_id: agent_id.clone(),
                                label: option.label,
                                variant: option.variant,
                                selected: saved_effort == option.variant.label(),
                            }
                        }
                    }
                }
            }

            }

            // Prompt Section
            Section { class: "mobile-agent-section [margin-bottom:24px]",
                h3 { class: "mobile-agent-section-title flex items-center [gap:8px] [margin:0_0_12px_4px] [color:var(--text-secondary)] [font-size:13px] [font-weight:600] [letter-spacing:0.02em] [text-transform:uppercase] [&_svg]:[width:16px] [&_svg]:[height:16px] [&_svg]:[opacity:0.6]",
                    svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2",
                        path { d: "M8 10h.01M12 10h.01M16 10h.01M9 16H5a2 2 0 01-2-2V6a2 2 0 012-2h14a2 2 0 012 2v8a2 2 0 01-2 2h-5l-5 5v-5z" }
                    }
                    "System Prompt"
                }
                Div { class: "mobile-agent-section-body",
                    Textarea {
                        class: "kanto-field agent-prompt",
                        value: "{agent.prompt}",
                        placeholder: "System prompt for this agent…",
                        oninput: move |event: FormEvent| update_agent(&mut app, &prompt_id, |agent| agent.prompt = event.value()),
                    }
                    crate::features::agent_context::AgentTailSettings { app, agent_id: agent.id.clone() }
                }
            }
            }
        }
    }
}

#[component]
fn ThinkingChoice(
    mut app: Signal<AppState>,
    agent_id: String,
    label: String,
    variant: ThinkingVariant,
    selected: bool,
) -> Element {
    rsx! {
        Button {
            class: format!("{}{}", "mobile-agent-chip min-h-11 [padding:8px_16px] [border:1px_solid_var(--border-subtle)] [border-radius:10px] [background:var(--surface-0)] [color:var(--text-secondary)] [font-size:14px] [font-weight:500] cursor-pointer [transition:all_0.15s_ease] active:[transform:scale(0.95)] [&.selected]:[border-color:var(--accent-primary)] [&.selected]:[background:var(--surface-2)] [&.selected]:[color:var(--text-primary)]", if selected { " selected" } else { "" }),
            aria_pressed: selected,
            onclick: move |_| update_agent(&mut app, &agent_id, move |agent| agent.default_thinking_variant = variant.label().into()),
            if selected { crate::components::shared::icons::LineIcon { size: 14, path { d: "M20 6 9 17l-5-5" } } }
            "{label}"
        }
    }
}

fn update_agent(app: &mut Signal<AppState>, agent_id: &str, update: impl FnOnce(&mut AgentConfig)) {
    crate::features::agents::edit_agent(app, agent_id, update);
}

fn focus_agent_list() {
    crate::primitives::focus::request("mobile-agents-list-focus");
}

fn restore_focus(element: Option<MountedEvent>) {
    let Some(element) = element else {
        return;
    };
    crate::primitives::focus::current().restore_element(element);
}

fn persist_agent(app: Signal<AppState>, _agent: AgentConfig) {
    crate::features::configuration::edited(app);
}
