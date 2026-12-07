//! The single mobile composer drawer. One sheet hosts the composer actions
//! (photos, files, saved files) and the runtime controls (agent, model, effort,
//! speed, project) as in-place pages: selecting a row swaps the content and the
//! sheet animates to the new height, and the handle drags the whole sheet away.
use super::choices::DrawerChoices;
use crate::components::mobile::attachments::{IconFiles, IconImage};
use crate::components::mobile::shell::ComposerGesture;
use crate::features::attachments::SavedFilesLibrary;
use crate::features::conversations::composer::{context::AccessOptions, RuntimePickerOption};
use crate::features::provider_catalog::state::thinking_options_for_model;
use crate::features::provider_catalog::state::ProviderAccountStatus;
use crate::features::settings_controls::{model_picker_value, parse_model_picker_value};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_contracts::providers::ThinkingVariant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DrawerPage {
    Actions,
    Access,
    Agent,
    Model,
    Effort,
    Speed,
    Project,
    SavedFiles,
}

type DrawerOwner = (
    Option<kanto_contracts::identity::SessionBinding>,
    usize,
    u64,
    Option<String>,
);
fn drawer_owner(state: &AppState) -> DrawerOwner {
    (
        state.auth.binding.clone(),
        state.chat.selected_chat,
        state.chat.attachment_epoch,
        state.projects.selected_id.clone(),
    )
}

/// Every list returns to the root drawer.
fn parent_page(_page: DrawerPage) -> DrawerPage {
    DrawerPage::Actions
}

/// The pill that mirrors the composer's runtime chip.
const PILL: &str = "inline-flex min-h-9 max-w-[190px] shrink-0 items-center gap-1 rounded-full border-0 bg-kanto-raised px-[11px] text-[13px] font-semibold text-kanto-primary";

// A foreground sheet above the backdrop; opening it never moves the chat.
const SHEET_BASE: &str = "mobile-composer-drawer absolute inset-x-0 bottom-0 z-[3210] overflow-hidden rounded-t-[26px] border border-b-0 border-kanto-border bg-kanto-content outline-none shadow-none [touch-action:pan-y]";
const ROW: &str = "composer-drawer-row flex min-h-12 w-full items-center justify-between gap-3 rounded-[14px] border-0 bg-transparent px-2 text-left outline-none transition-colors duration-150 hover:bg-kanto-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent active:bg-kanto-hover";
pub(super) const OPTION: &str = "flex min-h-12 w-full items-center justify-between gap-3 rounded-[14px] border-0 bg-transparent px-3 text-left text-[15px] font-semibold text-kanto-primary outline-none transition-colors duration-150 hover:bg-kanto-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent active:bg-kanto-hover";
pub(super) const OPTION_SELECTED: &str = "flex min-h-12 w-full items-center justify-between gap-3 rounded-[14px] border-0 bg-kanto-selected px-3 text-left text-[15px] font-semibold text-kanto-primary outline-none";
/// Measurements below this are collapsed/hidden layout boxes, not content.
const MIN_SHEET_HEIGHT: f64 = 48.0;
const ACTION: &str = "composer-drawer-action flex min-h-12 flex-1 items-center justify-center gap-2 rounded-[14px] border-0 bg-kanto-raised text-[14px] font-semibold text-kanto-primary outline-none transition-[background-color,transform] duration-150 hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent active:scale-[.98]";

#[component]
pub(crate) fn ComposerDrawer(
    app: Signal<AppState>,
    open: bool,
    page: Signal<DrawerPage>,
    mut sheet_height: Signal<Option<(DrawerPage, f64)>>,
    mut actions_height: Signal<f64>,
    on_close: EventHandler<()>,
) -> Element {
    let mut app = app;
    let mut page = page;
    let mut owner = use_signal(|| None::<DrawerOwner>);
    use_effect(use_reactive!(|open| {
        let state = app.read();
        let current = drawer_owner(&state);
        if !open {
            owner.set(None);
        } else if state.chat.loading_chat
            || state.ui.active_modal.is_some()
            || owner.peek().as_ref().is_some_and(|old| *old != current)
        {
            on_close.call(());
        } else if owner.peek().is_none() {
            owner.set(Some(current));
        }
    }));
    let model_open = use_memo(use_reactive!(|open| open && page() == DrawerPage::Model));
    crate::features::provider_catalog::use_picker_refresh(model_open, app);
    let mut actions_root = use_signal(|| None::<MountedEvent>);
    let mut actions_content = use_signal(|| None::<MountedEvent>);
    let mut actions_revision = use_signal(|| 0_u64);
    let appearance = try_use_context::<crate::features::appearance::Appearance>();
    let viewport = try_use_context::<crate::platform::viewport::Viewport>();
    let _actions_measurement = use_resource(use_reactive!(|open| {
        let _ = (actions_revision(), viewport.map(|v| (v.0)()));
        let root = actions_root();
        let content = actions_content();
        let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
        async move {
            if !open {
                return;
            }
            let (Some(root), Some(content)) = (root, content) else {
                return;
            };
            let (Ok(root_rect), Ok(content_rect), Ok(scroll)) = (
                root.get_client_rect().await,
                content.get_client_rect().await,
                content.get_scroll_size().await,
            ) else {
                return;
            };
            if let Some(next) = natural_actions_height(
                root_rect.size.height,
                content_rect.size.height,
                scroll.height,
                scale,
            ) {
                if (next - *actions_height.peek()).abs() > 0.5 {
                    actions_height.set(next);
                }
            }
        }
    }));
    let previous_page = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(DrawerPage::Actions)));
    let mut project_view = use_signal(crate::features::draft::Edit::default);
    use_effect(use_reactive!(|open| {
        let current = page();
        let previous = previous_page.replace(current);
        if previous != current || !open {
            project_view.set(crate::features::draft::Edit::default());
        }
        if open && current == DrawerPage::Actions && previous != DrawerPage::Actions {
            let id = if previous == DrawerPage::Access {
                "mobile-composer-drawer".to_owned()
            } else {
                format!("mobile-drawer-{previous:?}")
            };
            crate::primitives::focus::current().request(&id);
        }
    }));
    // The drawer owns Back, not the composer behind it: opening this modal
    // makes that background branch inert, correctly disabling its handlers.
    crate::features::back::use_back_handler(move || {
        if !open {
            return false;
        }
        if page() == DrawerPage::Actions {
            on_close.call(());
        } else {
            page.set(parent_page(page()));
        }
        true
    });
    let gesture = try_consume_context::<ComposerGesture>();
    let scrim_gesture = gesture.clone();
    let click_gate = gesture.clone();
    // Dispose the previous page after the exit, not during it. Reopening cancels
    // this task; the trigger selects Actions before the next entrance.
    let _reset = use_resource(use_reactive!(|open| async move {
        if !open {
            futures_timer::Delay::new(std::time::Duration::from_millis(280)).await;
            page.set(DrawerPage::Actions);
        }
    }));

    let (
        agent_name,
        selected_agent_id,
        agents,
        effective_provider,
        effective_model,
        model_label,
        models,
        thinking_label,
        thinking_options,
        speed,
        project_label,
        project_options,
        context_label,
        cost_label,
    ) = {
        let state = app.read();
        let effective_provider = state.effective_provider();
        let effective_model = state.effective_model();
        let active_model = state
            .catalog_for(&effective_provider)
            .and_then(|models| models.iter().find(|model| model.id == effective_model));
        let agent_name = state.chat_agent_label();
        // A saved pool alias is the real intent; the direct pin behind it is obsolete.
        let model_label = match &state.runtime.model_selection {
            Some(kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. }) => state
                .runtime
                .pool_label
                .clone()
                .unwrap_or_else(|| "Saved pool alias".into()),
            _ => active_model
                .map(|model| model.label.clone())
                .filter(|label| !label.trim().is_empty())
                .unwrap_or_else(|| {
                    if effective_model.trim().is_empty() {
                        "Default".to_owned()
                    } else {
                        effective_model.clone()
                    }
                }),
        };
        let connected = state
            .auth
            .accounts
            .iter()
            .filter(|account| {
                account.status == ProviderAccountStatus::Ready && account.credential_present
            })
            .map(|account| account.provider_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        // The closed/root drawer must not clone every provider model for each
        // keystroke or upload tick. Only the model page needs that projection.
        let models = if page() == DrawerPage::Model {
            state
                .model_catalogs()
                .into_iter()
                .filter(|(provider_id, _)| connected.contains(provider_id.as_str()))
                .flat_map(|(provider_id, models)| {
                    models
                        .into_iter()
                        .map(move |model| (provider_id.clone(), model))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let thinking_options =
            thinking_options_for_model(&state, &effective_provider, &effective_model);
        let speed_variants = active_model
            .map(|model| model.speed_variants.clone())
            .unwrap_or_default();
        let speed = (speed_variants.len() > 1).then(|| {
            let label = state
                .runtime
                .speed_override
                .map(|variant| variant.label().to_owned())
                .unwrap_or_else(|| "Normal".to_owned());
            let speed_notice = active_model
                .and_then(|model| model.capabilities.speed.value())
                .and_then(|speed| speed.notice.clone());
            let options = speed_options(&speed_variants, speed_notice);
            (label, options)
        });
        use kanto_frontend_shared::presentation::usage::{context_usage, ContextWindow};

        let usage = context_usage(
            state.chat.context_usage.as_ref(),
            state.chat.selected_chat as i64,
            &effective_provider,
            &effective_model,
            ContextWindow::CatalogFirst(
                active_model.and_then(|model| model.capabilities.context_window.value().copied()),
            ),
        );
        let context_label = format!(
            "{} / {}",
            usage
                .used
                .map(crate::features::formatting::format_tokens)
                .unwrap_or_else(|| "—".into()),
            usage
                .window
                .map(crate::features::formatting::format_tokens)
                .unwrap_or_else(|| "—".into()),
        );
        let cost_label = crate::features::formatting::format_cost(usage.total_cost());
        (
            agent_name,
            state.effective_agent_id(),
            if page() == DrawerPage::Agent {
                state
                    .published_agents()
                    .iter()
                    .filter(|agent| agent.is_main_agent)
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            },
            effective_provider,
            effective_model,
            model_label,
            models,
            state.effective_thinking().label().to_owned(),
            thinking_options,
            speed,
            crate::features::projects::selected_label(&state),
            if page() == DrawerPage::Project {
                crate::features::projects::options(&state)
            } else {
                Vec::new()
            },
            context_label,
            cost_label,
        )
    };

    let media = try_use_context::<crate::features::media_interaction::ForegroundMedia>();
    let access_store = try_use_context::<crate::features::conversations::composer::access::Store>();
    let access_label = access_store
        .map(|store| store.trigger_label(&app.read()))
        .unwrap_or(Some("Runtime policy"));
    let measured_page = page();
    let head_back = measured_page != DrawerPage::Actions;
    let access_page = measured_page == DrawerPage::Access;
    let minimum = if access_page || measured_page == DrawerPage::Model {
        0.0
    } else {
        actions_height()
    };
    let nested_style = format!(
        "min-height:min({minimum}px,calc(var(--kanto-viewport-height,100dvh)*0.82));{}",
        if measured_page == DrawerPage::SavedFiles {
            "height:calc(var(--kanto-viewport-height,100dvh)*0.82)"
        } else {
            "height:auto"
        }
    );
    let back_or_title = if head_back {
        rsx! {
            Button {
                class: "inline-flex min-h-9 items-center gap-1 rounded-full border-0 bg-transparent px-1 text-[13px] font-semibold text-kanto-secondary active:text-kanto-primary",
                aria_label: "Back to composer actions",
                onclick: move |_| page.set(parent_page(page())),
                svg { width: "18", height: "18", view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "2", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true", path { d: "m12 19-7-7 7-7" } path { d: "M19 12H5" } }
                "Back"
            }
        }
    } else {
        rsx! { span { aria_hidden: "true" } }
    };

    rsx! {
        Button {
            class: "mobile-composer-scrim absolute inset-0 z-[3200] border-0 bg-black/30",
            aria_label: "Close composer controls", aria_hidden: "true", tabindex: "-1",
            onclick: move |_| {
                if click_gate.as_ref().is_none_or(|gate| gate.click_allowed()) { on_close.call(()); }
            },
            onpointerdown: move |event: PointerEvent| {
                if let Some(gesture) = &scrim_gesture { gesture.start.call(event.clone()); }
                event.stop_propagation();
            },
        }
        Div {
            id: "mobile-composer-drawer",
            class: if access_page { format!("{SHEET_BASE} composer-access-sheet") } else { SHEET_BASE.to_owned() },
            role: "dialog",
            aria_label: if access_page { "Access" } else { "Message options" },
            aria_modal: if open { "true" } else { "false" },
            aria_hidden: (!open).to_string(), inert: if open { None } else { Some("true") },
            tabindex: "-1",
            onkeydown: move |event: KeyboardEvent| if !event.is_composing() && event.key() == Key::Escape && event.default_action_enabled() {
                event.prevent_default();
                event.stop_propagation();
                if matches!(page(), DrawerPage::Actions | DrawerPage::Access) {
                    on_close.call(());
                } else {
                    page.set(parent_page(page()));
                }
            },
            // Keep a dedicated Actions box: a queued model/keyboard resize must
            // never be relabelled as the root height after closing or reopening.
            // Visibility (not display:none) preserves its natural measurement.
            Div {
                class: "mobile-composer-actions absolute inset-x-0 top-0 flex max-h-[calc(var(--kanto-viewport-height,_100dvh)*0.82)] flex-col px-4 pb-[calc(20px+env(safe-area-inset-bottom,0px))] pt-1",
                aria_hidden: head_back.to_string(), inert: if head_back { Some("true") } else { None },
                onmounted: move |node| actions_root.set(Some(node)),
                onresize: move |_| actions_revision += 1,
                DrawerHandle {}
                Div { class: "min-h-0 flex-1 overflow-y-auto pb-1 mt-1",
                    onmounted: move |node| actions_content.set(Some(node)),
                    onresize: move |_| actions_revision += 1,
                            Div { class: "flex items-stretch gap-2",
                                crate::features::attachments::FilePicker { app, class: ACTION, photos: true,
                                    onpick: move |_| on_close.call(()),
                                    IconImage {}
                                    span { "Media" }
                                }
                                crate::features::attachments::FilePicker { app, class: ACTION,
                                    onpick: move |_| on_close.call(()),
                                    IconFiles {}
                                    span { "Files" }
                                }
                                Button {
                                    class: ACTION,
                                    id: "mobile-drawer-SavedFiles", aria_label: "Saved files",
                                    onclick: move |_| page.set(DrawerPage::SavedFiles),
                                    IconFiles {}
                                    span { "Saved" }
                                }
                            }
                            Div { class: "mt-3 border-t border-kanto-border pt-1",
                                DrawerPillRow {
                                    label: "Access", value: access_label.unwrap_or_default().to_owned(),
                                    loading: access_label.is_none(),
                                    aria_label: "Choose access scope",
                                    disabled: app.read().chat.loading_chat || app.read().chat.runtime_unread,
                                    onclick: move |_| page.set(DrawerPage::Access),
                                }
                                DrawerPillRow {
                                    label: "Agent",
                                    value: agent_name,
                                    aria_label: "Choose agent",
                                    onclick: move |_| page.set(DrawerPage::Agent),
                                }
                                DrawerPillRow {
                                    label: "Model",
                                    value: model_label,
                                    aria_label: "Choose model",
                                    onclick: move |_| page.set(DrawerPage::Model),
                                }
                                DrawerPillRow {
                                    label: "Effort",
                                    value: thinking_label,
                                    aria_label: "Choose thinking effort", disabled: thinking_options.is_empty(),
                                    onclick: move |_| page.set(DrawerPage::Effort),
                                }
                                if let Some((speed_label, _)) = speed.clone() {
                                    DrawerPillRow {
                                        label: "Speed",
                                        value: speed_label,
                                        aria_label: "Choose speed variant",
                                        onclick: move |_| page.set(DrawerPage::Speed),
                                    }
                                }
                                DrawerPillRow {
                                    label: "Project",
                                    value: project_label,
                                    aria_label: "Choose project",
                                    onclick: move |_| page.set(DrawerPage::Project),
                                }
                            }
                            if let Some(media) = media {
                                Div { class: "phone-dictation-row",
                                    crate::features::media_interaction::DictationMic {
                                        app, media,
                                        class: "phone-dictation-button".to_string(),
                                    }
                                    span { if matches!(media.0.read().phase, crate::features::media_interaction::Phase::Listening { .. }) { "Stop" } else { "Dictate" } }
                                }
                            }
                            Button { class: ROW, id: "mobile-drawer-Call", aria_label: "Start a voice call",
                                onclick: move |_| { on_close.call(()); crate::features::voice_call::start_call(app); },
                                span { "Call" }
                            }
                            Div { class: "mt-2 grid grid-cols-2 gap-2 border-t border-kanto-border px-2 pt-3",
                                Div { class: "grid gap-0.5",
                                    span { class: "text-[10px] font-semibold uppercase tracking-[.06em] text-kanto-muted", "Context" }
                                    span { class: "text-xs tabular-nums text-kanto-primary", "{context_label}" }
                                }
                                Div { class: "grid gap-0.5 text-right",
                                    span { class: "text-[10px] font-semibold uppercase tracking-[.06em] text-kanto-muted", "Cost" }
                                    span { class: "text-xs tabular-nums text-kanto-primary", "{cost_label}" }
                                }
                            }
                            Div { class: "px-2",
                                crate::features::recovered_drafts::RecoveryEntry { app,
                                    on_open: move |_| {
                                        on_close.call(());
                                        crate::features::recovered_drafts::open(app);
                                    },
                                }
                            }
                }
            }
            if head_back {
                Div {
                    key: "{measured_page:?}",
                    class: "mobile-composer-page absolute inset-x-0 top-0 flex max-h-[calc(var(--kanto-viewport-height,_100dvh)*0.82)] flex-col px-4 pb-[calc(20px+env(safe-area-inset-bottom,0px))] pt-1",
                    style: nested_style,
                    onresize: move |event: ResizeEvent| {
                        if *page.peek() != measured_page { return; }
                        if let Ok(size) = event.data().get_border_box_size() {
                            let next = size.height.round();
                            if next.is_finite() && next >= MIN_SHEET_HEIGHT && *sheet_height.peek() != Some((measured_page, next)) {
                                sheet_height.set(Some((measured_page, next)));
                            }
                        }
                    },
                    if access_page {
                        header { class: "composer-access-sheet-head",
                            h2 { "Access" }
                            Button { class: "sk-modal-close", aria_label: "Close", onclick: move |_| on_close.call(()),
                                crate::components::shared::icons::IconClose {}
                            }
                        }
                    } else {
                        DrawerHandle {}
                        Div { class: "mb-1 flex items-center gap-3 pl-1", {back_or_title} }
                    }
                    Div { class: "min-h-0 flex-1 overflow-y-auto pb-1",
                    match measured_page {
                        DrawerPage::Actions => rsx! {},
                        DrawerPage::Access => rsx! { AccessOptions { app } },
                        DrawerPage::Agent => rsx! {
                            DrawerChoices { label: "Agent", selected: selected_agent_id,
                                disabled: crate::features::conversations::run::runtime_save_pending(&app.read()),
                                options: agents.into_iter().map(|agent| RuntimePickerOption { group: None, provider_id: None, value: agent.id, label: agent.name, detail: agent.provider, notice: None }).collect(),
                                on_select: move |id: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    if app.with_mut(|state| state.select_chat_agent(&id)) {
                                        crate::features::conversations::run::persist_runtime(app);
                                    }
                                    page.set(DrawerPage::Actions);
                                },
                            }
                        },
                        DrawerPage::Model => rsx! {
                            DrawerChoices { label: "Model",
                                pool_app: open.then_some(app),
                                on_pool_selected: move |_| page.set(DrawerPage::Actions),
                                disabled: crate::features::conversations::run::runtime_save_pending(&app.read()),
                                selected: if matches!(&app.read().runtime.model_selection, Some(kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. })) {
                                    String::new()
                                } else {
                                    model_picker_value(&effective_provider, &effective_model)
                                },
                                options: models.into_iter().map(|(provider, model)| RuntimePickerOption {
                                    group: None,
                                    provider_id: Some(provider.clone()),
                                    value: model_picker_value(&provider, &model.id), label: model.label,
                                    detail: super::choices::provider_label(&provider).to_owned(), notice: model.selection_notice,
                                }).collect(),
                                on_select: move |value: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    let Some((provider_id, model_id)) = parse_model_picker_value(&value) else { return };
                                    app.with_mut(|state| {
                                        state.auth.select_provider(&provider_id, state.runtime.provider != provider_id);
                                        state.runtime.provider = provider_id.clone();
                                        state.runtime.set_model_override(&provider_id, model_id);
                                    });
                                    crate::features::conversations::run::persist_runtime(app);
                                    page.set(DrawerPage::Actions);
                                },
                            }
                        },
                        DrawerPage::Effort => rsx! {
                            DrawerChoices { label: "Effort", disabled: thinking_options.is_empty() || crate::features::conversations::run::runtime_save_pending(&app.read()),
                                selected: app.read().effective_thinking().label().to_owned(),
                                // Effort lists the model's real levels only; there is no "default" row.
                                options: thinking_options.into_iter().map(|option| RuntimePickerOption { group: None, provider_id: None, value: option.variant.label().into(), label: option.label.into(), detail: String::new(), notice: None }).collect(),
                                on_select: move |value: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    app.write().runtime.set_thinking_override(ThinkingVariant::from_label(&value));
                                    crate::features::conversations::run::persist_runtime(app);
                                    page.set(DrawerPage::Actions);
                                },
                            }
                        },
                        DrawerPage::Speed => rsx! {
                            if let Some((_, options)) = speed.clone() {
                                DrawerChoices { label: "Speed",
                                    selected: app.read().runtime.speed_override.map_or("Normal", |v| v.label()).to_owned(),
                                    options,
                                    on_select: move |value: String| {
                                        app.write().runtime.set_speed_override(kanto_contracts::providers::SpeedVariant::from_label(&value));
                                        page.set(DrawerPage::Actions);
                                    },
                                }
                            }
                        },
                        DrawerPage::Project => rsx! {
                            DrawerChoices { label: "Project", options: project_options,
                                selected: crate::features::projects::selected_value(&app.read()),
                                disabled: crate::features::projects::directory_locked(&app.read()),
                                on_select: move |value| {
                                    if crate::features::projects::directory_locked(&app.peek()) { return; }
                                    let expected = project_view.peek().clone();
                                    crate::features::projects::select_value(app, value, move || {
                                        if page.try_peek().is_ok_and(|p| *p == DrawerPage::Project) && project_view.try_peek().is_ok_and(|view| *view == expected) {
                                            if let Ok(mut value) = owner.try_write() { *value = Some(drawer_owner(&app.peek())); }
                                            page.set(DrawerPage::Actions);
                                        }
                                    });
                                },
                            }
                            if let Some(reason) = crate::features::projects::blocker(&app.read()) { p { class: "px-3 py-2 text-xs text-kanto-secondary", "{reason}" } }
                            Button { class: OPTION, r#type: "button", disabled: crate::features::projects::directory_locked(&app.read()),
                                onclick: move |_| {
                                    on_close.call(());
                                    app.write().ui.active_modal = Some(crate::models::ModalView::OpenDirectory);
                                }, "Open directory…"
                            }
                        },
                        DrawerPage::SavedFiles => rsx! {
                            SavedFilesLibrary { app, on_attach: move |_| on_close.call(()) }
                        },
                    }
                    }
                }
            }
        }
    }
}

#[component]
fn DrawerHandle() -> Element {
    let gesture = try_consume_context::<ComposerGesture>();
    rsx! {
        Div {
            class: "mobile-composer-handle mx-auto flex h-7 w-full shrink-0 items-start justify-center",
            onpointerdown: move |event: PointerEvent| {
                if let Some(gesture) = &gesture { gesture.start.call(event.clone()); }
                event.stop_propagation();
            },
            Div { class: "mt-2 h-1 w-10 rounded-full bg-kanto-switch", aria_hidden: "true" }
        }
    }
}

fn natural_actions_height(
    root_rect: f64,
    content_rect: f64,
    content_scroll: f64,
    scale: f64,
) -> Option<f64> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    // Client rectangles include #main zoom. scrollHeight is already CSS/layout
    // pixels. Add the root's handle/padding/margins to natural scroller content.
    let natural = (root_rect - content_rect) / scale + content_scroll;
    (natural.is_finite() && natural >= MIN_SHEET_HEIGHT).then_some(natural.round())
}

pub(crate) fn page_height(
    page: DrawerPage,
    actions: f64,
    measured: Option<(DrawerPage, f64)>,
) -> f64 {
    measured
        .filter(|(owner, height)| {
            page != DrawerPage::Actions
                && *owner == page
                && height.is_finite()
                && *height >= MIN_SHEET_HEIGHT
        })
        .map_or(actions, |(_, height)| match page {
            DrawerPage::Access | DrawerPage::Model => height,
            _ => height.max(actions),
        })
}

fn speed_options(
    variants: &[kanto_contracts::providers::SpeedVariant],
    notice: Option<String>,
) -> Vec<RuntimePickerOption> {
    let mut options = Vec::new();
    for variant in variants
        .iter()
        .copied()
        .filter(|variant| *variant != kanto_contracts::providers::SpeedVariant::Default)
    {
        options.push(RuntimePickerOption {
            group: None,
            provider_id: None,
            value: variant.label().into(),
            label: variant.label().into(),
            detail: String::new(),
            notice: (variant == kanto_contracts::providers::SpeedVariant::Fast)
                .then(|| notice.clone())
                .flatten(),
        });
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::back::{self, Back};
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn speed_page_preserves_fast_allowance_notice() {
        use kanto_contracts::providers::SpeedVariant;
        let notice = "Fast mode uses more allowance. Acceleration is not guaranteed.";
        let options = speed_options(
            &[
                SpeedVariant::Default,
                SpeedVariant::Normal,
                SpeedVariant::Fast,
            ],
            Some(notice.into()),
        );
        // The model's own tiers only: no "Use model default" row.
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].value, SpeedVariant::Normal.label());
        assert_eq!(options[1].value, SpeedVariant::Fast.label());
        assert_eq!(options[1].notice.as_deref(), Some(notice));
        assert!(options[0].notice.is_none());
    }

    #[derive(Default)]
    struct Probe {
        back: Option<Back>,
        open: Option<Signal<bool>>,
        page: Option<Signal<DrawerPage>>,
        app: Option<Signal<AppState>>,
    }
    impl PartialEq for Probe {
        fn eq(&self, other: &Self) -> bool {
            std::ptr::eq(self, other)
        }
    }

    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        crate::primitives::focus::provide();
        let back = back::provide();
        let mut open = use_signal(|| false);
        let page = use_signal(|| DrawerPage::Actions);
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.chat.input = "keep this draft".into();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "b".repeat(64),
            });
            crate::features::chat_sessions::state::synchronize(&mut state);
            state
        });
        let height = use_signal(|| 0.0);
        let sheet_height = use_signal(|| None);
        let actions_height = use_signal(|| 378.0);
        use_hook(move || {
            *probe.borrow_mut() = Probe {
                back: Some(back),
                open: Some(open),
                page: Some(page),
                app: Some(app),
            }
        });
        rsx! {
            Div {
                Div { inert: if open() { Some("") } else { None },
                    crate::components::responsive::RetainedComposer {
                        app, on_send: |_| -> () { panic!("Back must not send") }, has_messages: true, shell_sheet: true,
                        phone: Some(crate::components::responsive::PhoneComposer { height, open, page }),
                    }
                }
                ComposerDrawer { app, open: open(), page, sheet_height, actions_height, on_close: move |_| open.set(false) }
            }
        }
    }

    #[test]
    fn drawer_owns_back_while_background_composer_is_inert_and_after_reopening() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        dom.rebuild_in_place();
        let p = probe.borrow();
        let back = p.back.unwrap();
        let mut open = p.open.unwrap();
        let mut page = p.page.unwrap();
        let app = p.app.unwrap();
        drop(p);
        assert!(!back::press(&back));
        for _ in 0..2 {
            open.set(true);
            dom.render_immediate_to_vec();
            assert!(
                back::press(&back),
                "open root drawer must consume system Back"
            );
            assert!(!open());
            dom.render_immediate_to_vec();
            assert!(
                !back::press(&back),
                "closed retained drawer must release Back"
            );
            open.set(true);
            page.set(DrawerPage::Agent);
            dom.render_immediate_to_vec();
            assert!(back::press(&back));
            assert!(open());
            assert_eq!(page(), DrawerPage::Actions);
            dom.render_immediate_to_vec();
            assert!(back::press(&back));
            assert!(!open());
            dom.render_immediate_to_vec();
            assert_eq!(app.read().chat.input, "keep this draft");
        }
    }
    #[test]
    fn keyboard_caps_do_not_replace_the_natural_actions_measurement() {
        assert_eq!(
            natural_actions_height(570.0, 500.0, 500.0, 1.0),
            Some(570.0)
        );
        assert_eq!(
            natural_actions_height(270.0, 200.0, 500.0, 1.0),
            Some(570.0)
        );
        assert_eq!(
            natural_actions_height(405.0, 300.0, 500.0, 1.5),
            Some(570.0)
        );
        assert_eq!(natural_actions_height(0.0, 0.0, 0.0, 1.0), None);
        assert_eq!(natural_actions_height(270.0, 200.0, 500.0, 0.0), None);
    }

    #[test]
    fn only_model_and_access_can_shrink_below_actions() {
        let root = 378.0;
        assert_eq!(
            page_height(DrawerPage::Actions, root, Some((DrawerPage::Model, 800.0))),
            root
        );
        assert_eq!(
            page_height(DrawerPage::Effort, root, Some((DrawerPage::Model, 800.0))),
            root
        );
        assert_eq!(
            page_height(DrawerPage::Effort, root, Some((DrawerPage::Effort, 140.0))),
            root
        );
        assert_eq!(
            page_height(DrawerPage::Model, root, Some((DrawerPage::Model, 700.0))),
            700.0
        );
        assert_eq!(
            page_height(DrawerPage::Model, root, Some((DrawerPage::Model, 248.0))),
            248.0
        );
        assert_eq!(
            page_height(DrawerPage::Model, root, Some((DrawerPage::Model, 0.0))),
            root
        );
        assert_eq!(
            page_height(DrawerPage::Model, root, Some((DrawerPage::Model, f64::NAN))),
            root
        );
        assert_eq!(page_height(DrawerPage::Model, root, None), root);
        assert_eq!(
            page_height(DrawerPage::Access, root, Some((DrawerPage::Access, 284.0))),
            284.0
        );
    }
}

#[component]
fn DrawerPillRow(
    label: &'static str,
    value: String,
    aria_label: &'static str,
    onclick: EventHandler<()>,
    #[props(default)] disabled: bool,
    /// The value is still on its way: the spinner stands where it goes.
    #[props(default)]
    loading: bool,
) -> Element {
    rsx! {
        Button {
            id: "mobile-drawer-{label}", class: ROW, disabled,
            aria_label: "{aria_label}",
            onclick: move |_| onclick.call(()),
            span { class: "shrink-0 text-[15px] font-semibold text-kanto-primary", "{label}" }
            span { class: PILL,
                if loading { crate::components::shared::loading::LoadingMark { label: "Loading" } } else { span { class: "min-w-0 truncate", "{value}" } }
                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-3 shrink-0 text-kanto-muted", view_box: "0 0 24 24",
                    path { d: "m7 10 5 5 5-5" }
                }
            }
        }
    }
}
