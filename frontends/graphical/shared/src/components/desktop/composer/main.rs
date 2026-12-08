//! Desktop chrome and the retained composer shared by wide/phone presentation.
//! Feature owners keep input, native Undo/IME, selectors and submission custody.
use crate::components::shared::icons::IconSend;
use crate::features::chat_sessions::MessageEditors;
use crate::features::conversations::composer::{
    layout::{self, Slot},
    runtime::{readable_model_label, RuntimeControl, RuntimeOpen, RuntimePanel},
    slash, RuntimePickerOption,
};
use crate::features::formatting::{format_cost, format_tokens};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings_controls::{model_picker_value, parse_model_picker_value};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Section};
use dioxus::prelude::*;

pub(super) mod compact;
mod files;
mod request_bar;
use files::AddFiles;

#[component]
pub(crate) fn LandingView(
    has_messages: bool,
    app: Signal<AppState>,
    on_send: EventHandler<()>,
) -> Element {
    rsx! { RetainedComposer { has_messages, app, on_send } }
}

#[component]
pub(crate) fn RetainedComposer(
    has_messages: bool,
    mut app: Signal<AppState>,
    on_send: EventHandler<()>,
    #[props(default)] phone: Option<crate::components::responsive::PhoneComposer>,
    #[props(default)] shell_sheet: bool,
) -> Element {
    // This component and the editor slot below are never keyed by presentation.
    // Phone/wide chrome changes attributes or siblings, not the native receiver.
    let phone_layout = phone.is_some();
    let media =
        use_hook(try_consume_context::<crate::features::media_interaction::ForegroundMedia>);
    let voice = use_hook(try_consume_context::<crate::features::voice_call::VoiceCall>);
    let mut geometry = layout::provide();
    let adaptive = crate::routes::use_adaptive_layout();
    let compact = !phone_layout && adaptive() == crate::routes::AdaptiveLayout::Mobile;
    let wide = !phone_layout && !compact;
    let squeeze = if wide {
        geometry.squeeze()
    } else {
        Default::default()
    };
    // Production shell hosts the sheet outside the contained workspace. Keep
    // the standalone composer fixtures usable without inventing another root.
    let shell_controls = try_use_context::<compact::Compact>();
    let local_controls = compact::provide();
    let mut compact_controls = shell_controls.unwrap_or(local_controls);
    let mut open_picker = use_signal(|| None::<RuntimeOpen>);
    let model_picker_open =
        use_memo(move || open_picker().is_some_and(|open| open.panel == RuntimePanel::Model));
    crate::features::provider_catalog::use_picker_refresh(model_picker_open, app);
    let source = crate::features::run_view::capture(app);
    let question_source = source.clone();
    let queue_source = source.clone();
    let focus = use_hook(crate::primitives::focus::current);
    let branch =
        use_hook(|| try_consume_context::<crate::primitives::focus::Branch>().unwrap_or_default());
    let send_focus = focus.clone();
    let send_branch = branch.clone();
    let guarded_send = use_callback(move |()| {
        if source.current()
            && phone.is_none_or(|controls| !(controls.open)())
            && send_focus.branch_active(&send_branch)
            && !crate::primitives::focus::modal_open()
            && crate::features::chat_sessions::active_owner(&app.peek()).is_some()
        {
            on_send.call(());
        }
    });
    let guarded_queue = use_callback(move |()| {
        if queue_source.current()
            && phone.is_none_or(|controls| !(controls.open)())
            && focus.branch_active(&branch)
            && !crate::primitives::focus::modal_open()
        {
            crate::features::conversations::queue::enqueue(app);
        }
    });
    let snapshot = app.read();
    let write_to = crate::features::conversations::botchat::write_to(&snapshot);
    let messenger = write_to.is_some();
    let bot_place = crate::features::conversations::botchat::place(&snapshot);
    let can_queue = crate::features::conversations::queue::can_enqueue(&snapshot);
    use_effect(use_reactive!(|phone| {
        if let Some(mut controls) = phone {
            let picker = app.read().runtime.picker;
            if let Some(picker) = picker {
                use crate::components::mobile::DrawerPage;
                let page = match picker {
                    RuntimePickerKind::Project | RuntimePickerKind::Worktree => DrawerPage::Project,
                    RuntimePickerKind::Agent => DrawerPage::Agent,
                    RuntimePickerKind::Model => DrawerPage::Model,
                    RuntimePickerKind::Variant => DrawerPage::Effort,
                    RuntimePickerKind::Speed => DrawerPage::Speed,
                };
                app.write().runtime.picker = None;
                controls.page.set(page);
                controls.open.set(true);
                crate::primitives::focus::request("mobile-composer-drawer");
            }
            if open_picker.peek().is_some() {
                open_picker.set(None);
            }
            return;
        }
        if app.read().chat.loading_chat {
            if open_picker.peek().is_some() {
                open_picker.set(None);
            }
            return;
        }
        let picker = app.read().runtime.picker;
        if adaptive() == crate::routes::AdaptiveLayout::Mobile {
            if let Some(picker) = picker {
                use crate::components::mobile::DrawerPage;
                compact_controls.show(
                    app,
                    match picker {
                        RuntimePickerKind::Project | RuntimePickerKind::Worktree => {
                            DrawerPage::Project
                        }
                        RuntimePickerKind::Agent => DrawerPage::Agent,
                        RuntimePickerKind::Model => DrawerPage::Model,
                        RuntimePickerKind::Variant => DrawerPage::Effort,
                        RuntimePickerKind::Speed => DrawerPage::Speed,
                    },
                );
                app.write().runtime.picker = None;
            }
            if open_picker.peek().is_some() {
                open_picker.set(None);
            }
            return;
        }
        if let Some(picker) = picker {
            let has_agent = app
                .read()
                .published_agents()
                .iter()
                .any(|agent| agent.is_main_agent);
            if let Some(next) = RuntimeOpen::request(picker, has_agent) {
                open_picker.set(Some(next));
                app.write().runtime.picker = None;
            }
        }
    }));
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let device = appearance.map(|a| a.value());
    let composer_at_bottom = phone_layout
        || has_messages
        || device
            .and_then(|d| d.composer_bottom)
            .unwrap_or(snapshot.chat.composer_stick_to_bottom);
    let motion = device
        .and_then(|d| d.composer_motion)
        .unwrap_or(snapshot.chat.composer_motion);
    let stage_modifiers = composer_stage_modifiers(composer_at_bottom, motion);
    // The empty-chat heading fades up and out while the composer glides down,
    // only when this chat's own composer leaves the middle (not on a switch).
    let reduced = appearance.is_some_and(|a| a.value().reduce_motion((a.system)()));
    let chat_key = snapshot.chat.selected_chat;
    let mut intro_shown = use_signal(|| (chat_key, composer_at_bottom));
    let intro_leaving = motion && !reduced && composer_at_bottom && {
        let (shown_chat, shown_bottom) = *intro_shown.read();
        shown_chat == chat_key && !shown_bottom
    };
    use_effect(use_reactive!(|chat_key,
                              composer_at_bottom,
                              motion,
                              reduced| {
        let current = *intro_shown.peek();
        let next = (chat_key, composer_at_bottom);
        if current != next && (current.0 != chat_key || !composer_at_bottom || !motion || reduced) {
            intro_shown.set(next);
        }
    }));
    let input_value = snapshot.chat.input.clone();
    let slash_menu = slash::use_slash_menu(&input_value);
    let slash_open = slash_menu.open();
    let slash_commands = slash_menu.rows();
    let slash_selected = slash_menu.selected();
    let mut slash_keys = slash_menu.clone();
    let mut slash_input = slash_menu.clone();
    let mut slash_hover = slash_menu.clone();
    let mut slash_pick = slash_menu.clone();
    let slash_input_value = input_value.clone();
    let attachments = snapshot.chat.attachments.clone();
    let attachment_uploads = snapshot.chat.attachment_uploads;
    let input_has_text = !input_value.trim().is_empty() || !attachments.is_empty();
    let run_active = snapshot.chat.pending_run_chat_id == Some(snapshot.chat.selected_chat as i64);
    let mut held_question = use_signal(|| {
        None::<(
            kanto_contracts::runs::questions::PendingQuestion,
            crate::features::run_view::Source,
        )>
    });
    let question = held_question
        .read()
        .as_ref()
        .filter(|(_, source)| source.current())
        .map(|(question, _)| question.clone())
        .or_else(|| {
            run_active
                .then(|| request_bar::pending(&snapshot))
                .flatten()
        });
    let asking = question.is_some();
    let reply = use_signal(|| None::<request_bar::ReplyEditor>);
    let reply_field = reply
        .read()
        .as_ref()
        .filter(|editor| {
            question
                .as_ref()
                .is_some_and(|pending| pending.id == editor.question_id)
        })
        .cloned();
    let modal_open = crate::primitives::focus::use_modal_open();
    let mut dictation = use_signal(|| None::<crate::features::media_interaction::Dictation>);
    let insert_dictation = use_callback(move |transcript| {
        if let Some(mut controls) = phone {
            if *controls.open.peek() {
                controls.open.set(false);
            }
        }
        if *compact_controls.open.peek() {
            compact_controls.open.set(false);
        }
        dictation.set(Some(transcript));
    });
    // The focus owner must release the popup before the editor can accept text.
    use_effect(use_reactive!(|modal_open, asking| {
        if !modal_open && !asking && dictation.read().is_some() {
            if let Some(transcript) = dictation.with_mut(Option::take) {
                crate::features::conversations::composer::dictation::insert(app, transcript);
            }
        }
    }));
    if let Some(media) = media {
        crate::features::media_interaction::use_dictation(app, media, insert_dictation);
    }
    let effective_provider = snapshot.effective_provider();
    let effective_model = snapshot.effective_model();
    let connected_providers = snapshot
        .auth
        .accounts
        .iter()
        .filter(|account| {
            account.status == crate::features::provider_catalog::state::ProviderAccountStatus::Ready
                && (!wide || account.credential_present)
        })
        .map(|account| account.provider_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let available_models = use_memo(use_reactive!(|phone_layout, wide| {
        let state = app.read();
        let connected = state
            .auth
            .accounts
            .iter()
            .filter(|account| {
                account.status
                    == crate::features::provider_catalog::state::ProviderAccountStatus::Ready
                    && (!(phone_layout || wide) || account.credential_present)
            })
            .map(|account| account.provider_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        // Phone runtime lists belong to its drawer and are loaded only there.
        // The retained input needs just its exact selected model projection.
        if phone_layout {
            let provider = state.effective_provider();
            let selected = state.effective_model();
            return if connected.contains(provider.as_str()) {
                state
                    .catalog_for(&provider)
                    .and_then(|models| models.iter().find(|m| m.id == selected))
                    .cloned()
                    .map(|model| vec![(provider, model)])
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        }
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
    }));
    let available_models = available_models.read();
    let has_runtime_catalog = !available_models.is_empty();
    let active_agent_name = snapshot.chat_agent_label();
    let agent_unavailable = snapshot.chat_agent_unavailable();
    let agent_default_thinking = snapshot
        .active_agent()
        .map(|agent| {
            kanto_contracts::providers::ThinkingVariant::from_label(&agent.default_thinking_variant)
        })
        .unwrap_or(kanto_contracts::providers::ThinkingVariant::Default);
    let effective_thinking = snapshot.effective_thinking();
    let active_model = available_models
        .iter()
        .find(|(provider_id, model)| {
            provider_id == &effective_provider && model.id == effective_model
        })
        .map(|(_, model)| model);
    let mut last_model_label = use_signal(|| None);
    let model_identity = (
        snapshot.auth.owner_identity(),
        snapshot.machine_name.clone(),
        effective_provider.clone(),
        effective_model.clone(),
    );
    let reported_label = active_model.map(|model| model.label.clone());
    let retained_identity = model_identity.clone();
    use_effect(use_reactive!(|(retained_identity, reported_label)| {
        if let Some(label) = reported_label {
            last_model_label.set(Some((retained_identity, label)));
        }
    }));
    // A saved pool alias is the real intent; the direct pin behind it is obsolete.
    let pool_alias = match &snapshot.runtime.model_selection {
        Some(kanto_contracts::providers::pools::ModelSelection::PoolAlias { alias_id, .. }) => {
            Some(alias_id.clone())
        }
        _ => None,
    };
    let model_label = if pool_alias.is_some() {
        snapshot
            .runtime
            .pool_label
            .clone()
            .unwrap_or_else(|| "Saved pool alias".into())
    } else {
        active_model
            .map(|model| model.label.clone())
            .or_else(|| {
                last_model_label
                    .read()
                    .as_ref()
                    .filter(|(identity, _)| identity == &model_identity)
                    .map(|(_, label)| label.clone())
            })
            .unwrap_or_else(|| {
                if wide && effective_model.is_empty() {
                    "Choose model".into()
                } else {
                    readable_model_label(&effective_model)
                }
            })
    };
    // The pill names who serves the model while a panel is open; a pool has no one provider.
    let provider_label = if pool_alias.is_some() || effective_model.is_empty() {
        String::new()
    } else {
        kanto_contracts::providers::inventory::find_provider(&effective_provider)
            .map(|provider| provider.label.to_string())
            .unwrap_or_default()
    };
    let goal_command = kanto_frontend_shared::commands::goal::parse(&input_value).is_some();
    let goal_pending = crate::features::goal::pending(&snapshot);
    let runtime_ready = snapshot.auth.accounts.iter().any(|account| {
        account.provider_id == effective_provider
            && account.status
                == crate::features::provider_catalog::state::ProviderAccountStatus::Ready
            && account.credential_present
    });
    let attachments_block_send = crate::features::attachments::blocks_send(&snapshot);
    let can_send = input_has_text
        && !snapshot.chat.draft_activity.composing
        && !snapshot.chat.loading_chat
        && !snapshot.chat.conversation_pending
        && snapshot.projects.pending.is_none()
        && (goal_command
            || (!agent_unavailable && crate::features::projects::selection_ready(&snapshot)))
        // A signed-out account doesn't hold the send: the message goes into
        // the chat with its sign-in line under it.
        && (goal_command
            || pool_alias.is_some()
            || active_model.is_some()
            || !effective_model.is_empty())
        && attachment_uploads == 0
        && !crate::features::attachments::blocks_send(&snapshot)
        && !goal_pending
        && !crate::features::conversations::composer::access::blocked(app);
    let agent_options = snapshot
        .published_agents()
        .iter()
        .filter(|agent| !phone_layout && agent.is_main_agent)
        .map(|agent| RuntimePickerOption {
            group: None,
            provider_id: None,
            value: agent.id.clone(),
            label: agent.name.clone(),
            detail: if agent.model.is_empty() {
                "Agent".to_owned()
            } else {
                agent.model.clone()
            },
            notice: None,
        })
        .collect::<Vec<_>>();
    let model_picker_open = model_picker_open();
    let model_options = available_models
        .iter()
        .take_while(|_| model_picker_open)
        .map(|(provider_id, model)| {
            let provider_label = kanto_contracts::providers::inventory::find_provider(provider_id)
                .map(|provider| provider.label)
                .unwrap_or(provider_id);
            RuntimePickerOption {
                group: None,
                provider_id: Some(provider_id.clone()),
                value: model_picker_value(provider_id, &model.id),
                label: model.label.clone(),
                detail: format!("{} · {}", provider_label, model_capability_summary(model)),
                notice: model.selection_notice.clone(),
            }
        })
        .collect::<Vec<_>>();
    let active_reasoning = active_model
        .and_then(|model| model.capabilities.reasoning.value())
        .filter(|reasoning| reasoning.supported);
    let discovered_variants = active_reasoning
        .filter(|reasoning| reasoning.wire_format.value().is_some())
        .map(|reasoning| reasoning.variants.clone())
        .unwrap_or_default();
    let valid_agent_default = if agent_default_thinking
        == kanto_contracts::providers::ThinkingVariant::Default
        || discovered_variants.contains(&agent_default_thinking)
    {
        agent_default_thinking
    } else {
        kanto_contracts::providers::ThinkingVariant::Default
    };
    let discovered_levels = discovered_variants.clone();
    // Effort lists the model's real levels only; there is no "default" row.
    let variant_options = discovered_variants
        .into_iter()
        .map(|variant| RuntimePickerOption {
            group: None,
            provider_id: None,
            value: variant.label().to_owned(),
            label: variant.label().to_owned(),
            notice: None,
            detail: if variant == valid_agent_default {
                "Agent default".to_owned()
            } else {
                String::new()
            },
        })
        .collect::<Vec<_>>();
    // As the mock's effortFor: the wanted level when the model offers it (the provider's
    // default wants the agent's level), else Medium, else the model's first level. A model
    // with levels always shows one; a model without shows none, never "Default".
    let shown_variant = shown_effort(&discovered_levels, effective_thinking, valid_agent_default);
    let variant_label = shown_variant.map_or("", |variant| variant.label());
    let selected_variant = variant_label.to_owned();
    // Speed is advertised per model by its adapter; only then does the picker exist.
    let speed_variants = active_model
        .as_ref()
        .map(|model| model.speed_variants.clone())
        .unwrap_or_default();
    let speed_notice = active_model
        .as_ref()
        .and_then(|model| model.capabilities.speed.value())
        .and_then(|speed| speed.notice.clone());
    let speed_options = if speed_variants.len() > 1 {
        speed_variants
            .into_iter()
            .filter(|variant| *variant != kanto_contracts::providers::SpeedVariant::Default)
            .map(|variant| RuntimePickerOption {
                group: None,
                provider_id: None,
                value: variant.label().to_owned(),
                label: if variant == kanto_contracts::providers::SpeedVariant::Normal {
                    "Standard".to_owned()
                } else {
                    variant.label().to_owned()
                },
                detail: String::new(),
                notice: (variant == kanto_contracts::providers::SpeedVariant::Fast)
                    .then(|| speed_notice.clone())
                    .flatten(),
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let speed_label = snapshot
        .runtime
        .speed_override
        .map(|variant| variant.label())
        .unwrap_or("Normal");
    let selected_speed = speed_label.to_owned();
    // Nothing typed and no files: send is the call button (wide window; the
    // phone keeps Call in its drawer).
    let call_ready = !phone_layout
        && voice.is_some()
        && !asking
        && !run_active
        && !input_has_text
        && attachment_uploads == 0;
    let send_runtime_ready = if phone_layout {
        runtime_ready
    } else {
        has_runtime_catalog
    };
    let completion = rsx! {
        if slash_open {
            slash::SlashMenuList {
                commands: slash_commands, selected: slash_selected,
                on_highlight: move |index| slash_hover.select(index),
                on_pick: move |command| slash_pick.accept(app, command),
            }
        }
    };
    use_effect(move || {
        if app.read().chat.model_unavailable.is_some() {
            app.with_mut(|state| {
                state.chat.model_unavailable = None;
                state.runtime.picker = Some(RuntimePickerKind::Model);
            });
            crate::features::notice::show(app, "Choose another model.");
        }
    });
    let mut agent_pick = use_signal(|| false);
    let mut tried_mid_run = use_signal(|| false);
    use_effect(use_reactive!(|run_active| {
        if !run_active && *tried_mid_run.peek() {
            tried_mid_run.set(false);
        }
    }));
    // One quiet line under the card when Send is blocked by the runtime.
    let blocked = blocked_line(Blocked {
        quiet: phone_layout || asking || goal_command || !input_has_text,
        running: run_active,
        tried_mid_run: tried_mid_run(),
        model_ready: pool_alias.is_some() || (active_model.is_some() && runtime_ready),
        model_chosen: !effective_model.is_empty(),
        any_provider: !connected_providers.is_empty(),
    });
    rsx! {
        crate::features::conversations::composer::ComposerStyles {}
        if wide { style { dangerous_inner_html: include_str!("composer.css") } }
        if shell_controls.is_none() && !shell_sheet && !phone_layout { compact::Sheet { app, controls: compact_controls, compact } }
        // A chat kept at the bottom still greets in the middle of its transcript.
        if !phone_layout && !has_messages && composer_at_bottom && !intro_leaving {
            Section { class: "composer-empty-heading", EmptyChatHeading { app } }
        }
        Div { class: if phone_layout {
                "mobile-composer-wrap relative shrink-0 z-[60] bg-kanto-canvas px-3.5 pb-[calc(8px+env(safe-area-inset-bottom,0px))] pt-2".to_owned()
            } else { format!("composer-stage {stage_modifiers} flex flex-col items-center") },
            aria_busy: snapshot.chat.loading_chat,
            onpointerdown: move |event: PointerEvent| if phone_layout { event.stop_propagation(); },
            onwheel: move |event: WheelEvent| if phone_layout { event.stop_propagation(); },
            onresize: move |event: ResizeEvent| {
                if let (Some(mut controls), Ok(size)) = (phone, event.data().get_border_box_size()) {
                    let next = size.height.round();
                    if next.is_finite() && (next - *controls.height.peek()).abs() > 0.5 { controls.height.set(next); }
                }
            },
            if phone_layout {
                crate::features::run_view::SubmissionNotice { app }
                if !asking { {completion.clone()} }
            }
            if !phone_layout && (!composer_at_bottom || intro_leaving) {
                div { class: "composer-greeting", "data-leaving": intro_leaving.to_string(),
                    inert: intro_leaving.then_some("true"),
                    onanimationend: move |_| if intro_leaving { intro_shown.set((chat_key, true)); },
                    EmptyChatHeading { app }
                }
            }

            crate::features::conversations::subagent_bar::SubagentBar { app, armed: agent_pick, phone: phone_layout }
            crate::features::conversations::todo_list::TodoList { app }
            crate::features::conversations::queue::Tray { app }
            if let Some(question) = question {
                // Keep the question attached to the composer across layout changes.
                div { class: if phone_layout { "request-slot phone-request-slot" } else { "request-slot" },
                    request_bar::RequestBar { key: "{question.id}", question, app, phone: phone_layout, editor: reply,
                        on_hold: move |value: Option<kanto_contracts::runs::questions::PendingQuestion>| held_question.set(value.map(|q| (q, question_source.clone()))) }
                }
            }
            Div { class: if phone_layout { "mobile-input-row w-full request-composer" } else { "w-full request-composer" },
                Div { class: if phone_layout {
                        "mobile-input-pill flex w-full min-w-0 min-h-[104px] flex-col overflow-hidden rounded-[26px] border border-kanto-border bg-kanto-content [padding:14px_10px_8px_18px] shadow-none"
                    } else { "composer-surface composer-parity relative min-h-[92px] rounded-[26px] border border-kanto-border bg-kanto-content px-3.5 pb-[9px] pt-3 shadow-none" },
                    style: "--composer-width:{geometry.width()}px",
                    onmounted: move |node| geometry.surface.set(Some(node)),
                    onresize: move |_| geometry.revision += 1,
                    crate::features::goal::GoalContext { app, class: if phone_layout { "-mt-[14px] -mr-[10px] -ml-[18px] mb-3 pl-[18px] pr-[10px]".to_owned() } else { "-mx-3.5 -mt-3 mb-3 px-3.5".to_owned() } }
                    if !asking && !phone_layout { {completion} }
                    crate::features::attachments::AttachmentStrip { app, attachments }
                    if let Some(editor) = reply_field.clone() {
                        request_bar::ReplyField { key: "{editor.question_id}", reply: editor }
                    }
                    if let Some(media) = media.filter(|_| !asking) {
                        crate::features::media_interaction::DictationRow { media }
                    }
                    Div { class: if asking { "hidden" } else if phone_layout { "mobile-textarea-slot flex [min-height:24px] min-w-0 [flex:1_1_auto]" } else { "composer-editor-slot flex min-h-[34px]" },
                        hidden: asking, inert: asking.then_some("true"),
                        MessageEditors {
                            app,
                            mentions: wide,
                            phone: phone_layout,
                            phone_chips: phone_layout,
                            active: !asking && phone.map_or(!(compact_controls.open)(), |controls| !(controls.open)()),
                            class: if phone_layout { "composer-text-input w-full min-w-0 min-h-6 max-h-[min(42dvh,264px)] flex-1 resize-none overflow-y-auto border-0 bg-transparent p-0 text-base leading-6 text-kanto-primary outline-none placeholder:text-kanto-secondary" } else { "composer-text-input min-w-0 min-h-8 max-h-[200px] flex-1 resize-none overflow-y-auto border-0 bg-transparent px-0.5 py-1 text-base leading-6 text-kanto-primary outline-none placeholder:text-kanto-muted" },
                            onblur: move |_| agent_pick.set(false),
                            placeholder: match (&write_to, phone_layout) {
                                (Some(name), _) => format!("Message {name}"),
                                (None, true) => "Message".to_owned(),
                                (None, false) => "Message…".to_owned(),
                            },
                            oninput: move |_| slash_input.rearm(),
                            oncommand: move |event: KeyboardEvent| {
                                !phone_layout && crate::features::conversations::subagent_bar::composer_key(app, agent_pick, &event)
                            },
                            onkeydown: move |event: KeyboardEvent| {
                                if slash_keys.handle_key(app, &event, &slash_input_value) {
                                    return;
                                }
                                if crate::features::device_preferences::submit_key_current(&event) {
                                    event.prevent_default();
                                    if !event.is_auto_repeating() {
                                        if can_queue {
                                            guarded_queue.call(());
                                        } else if run_active {
                                            tried_mid_run.set(true);
                                        } else if can_send {
                                            guarded_send.call(());
                                        }
                                    }
                                }
                            },
                        }
                    }
                    if agent_unavailable && !asking {
                        p { class: "text-xs text-kanto-secondary", role: "status",
                            if phone_layout || compact { "{active_agent_name}. Choose another agent before sending." }
                            else { "Choose another agent before sending." }
                        }
                    }
                    if !phone_layout { crate::features::run_view::SubmissionNotice { app } }
                    Div { class: if phone_layout { "mobile-toolbar-row flex min-w-0 w-full items-center justify-between [gap:10px] [margin-top:8px]" } else { "composer-toolbar text-xs text-kanto-muted" }, "data-squeeze": squeeze.level.to_string(), style: squeeze.style(if wide { geometry.runtime_room() } else { None }),
                        onresize: move |event: ResizeEvent| if let Ok(size) = event.data().get_border_box_size() {
                            geometry.measure(None, size.width);
                        },
                        Div { class: if phone_layout { "mobile-toolbar-left flex min-w-0 items-center [gap:8px] [flex:1_1_auto]" } else if compact { "composer-files-slot min-w-[max(44px,calc(44px/var(--ui-scale,1)))]" } else { "composer-files-slot" },
                            onresize: move |event: ResizeEvent| if let Ok(size) = event.data().get_border_box_size() {
                                geometry.measure(Some(Slot::Files), size.width);
                            },
                            if let Some(mut controls) = phone {
                                Button { id: "mobile-composer-trigger",
                                    class: "mobile-plus-button grid size-11 shrink-0 place-items-center rounded-full border-0 bg-kanto-raised text-kanto-primary outline-none transition-[background-color,transform] duration-150 hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent active:scale-[.96]",
                                    aria_label: "Message composer",
                                    onclick: move |_| {
                                        controls.page.set(crate::components::mobile::DrawerPage::Actions);
                                        controls.open.set(true);
                                        crate::primitives::focus::request("mobile-composer-drawer");
                                    },
                                    crate::components::shared::icons::IconPlus {}
                                }
                                if !messenger { crate::components::mobile::PhoneAccess { app, controls } }
                            } else if compact { compact::Trigger { app, controls: compact_controls } }
                            else { AddFiles { app } }
                        }
                        if !phone_layout && !messenger {
                        if compact { compact::Access { app, controls: compact_controls } }
                        else {
                            // Project | access: one pill like agent | model, one panel.
                            crate::features::conversations::composer::place::PlacePicker { app, started: has_messages }
                        }
                        Div { class: "composer-selectors", hidden: compact,
                            inert: if compact || snapshot.chat.loading_chat || snapshot.chat.runtime_unread { Some("true") } else { None },
                            if wide && connected_providers.is_empty() {
                                Div { class: "runtime-control", "data-reduced": appearance.is_some_and(|a| a.value().reduce_motion((a.system)())).to_string(),
                                    Button {
                                        class: "runtime-trigger runtime-connect", r#type: "button",
                                        onresize: move |event: ResizeEvent| {
                                            if let Ok(size) = event.data().get_border_box_size() {
                                                geometry.measure(Some(Slot::Runtime), size.width);
                                            }
                                        },
                                        onclick: move |_| {
                                            dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection { section: "providers".into() });
                                        },
                                        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true",
                                            path { d: "M12 22v-5M15 8V2M17 8a1 1 0 0 1 1 1v4a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1zM9 8V2" }
                                        }
                                        span { "Connect a provider" }
                                    }
                                }
                            } else {
                            RuntimeControl {
                                open: open_picker,
                                agent: active_agent_name.clone(),
                                agents: agent_options,
                                agent_selected: snapshot.effective_agent_id(),
                                on_agent: move |agent_id: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    if app.with_mut(|state| state.select_chat_agent(&agent_id)) {
                                        crate::features::conversations::run::persist_runtime(app);
                                    }
                                },
                                model: model_label.clone(),
                                provider: provider_label.clone(),
                                models: model_options,
                                model_selected: model_picker_value(&effective_provider, &effective_model),
                                on_model: move |selection: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    let Some((provider_id, model_id)) = parse_model_picker_value(&selection) else {
                                        return;
                                    };
                                    app.with_mut(|state| {
                                        state.auth.select_provider(&provider_id, state.runtime.provider != provider_id);
                                        state.runtime.provider = provider_id.clone();
                                        state.runtime.set_model_override(&provider_id, model_id);
                                    });
                                    crate::features::conversations::run::persist_runtime(app);
                                    // Root-owned refresh uses the captured authenticated service.
                                    drop(crate::features::connections::capture(app).selection(provider_id));
                                },
                                effort: variant_label,
                                efforts: variant_options,
                                effort_selected: selected_variant,
                                on_effort: move |variant: String| {
                                    if crate::features::conversations::run::runtime_save_pending(&app.peek()) { return; }
                                    app.write().runtime.set_thinking_override(kanto_contracts::providers::ThinkingVariant::from_label(&variant));
                                    crate::features::conversations::run::persist_runtime(app);
                                },
                                speeds: speed_options,
                                speed_selected: selected_speed,
                                on_speed: move |value: String| {
                                    app.write().runtime.set_speed_override(kanto_contracts::providers::SpeedVariant::from_label(&value));
                                },
                                pools: Some(rsx! { crate::features::provider_catalog::pool_picker::ComposerPoolSelection { app, active: model_picker_open, on_selected: move |_| open_picker.set(None) } }),
                                pool_selected: pool_alias.is_some(),
                                app,
                                disabled: crate::features::conversations::run::runtime_save_pending(&app.read()),
                            }
                            }
                            ContextUsageIndicator {
                                estimate: transcript_tokens(&snapshot.chat.messages),
                                chat_id: snapshot.chat.selected_chat as i64,
                                usage: snapshot.chat.context_usage.clone(),
                                provider_id: effective_provider.clone(),
                                model: active_model.cloned(),
                            }
                        }
                        }
                        // The whole right group (call controls, mic, queue, stop, send) is
                        // the Send slot, so the mic's width counts before pills reflow.
                        Div { class: if phone_layout { "mobile-toolbar-right flex min-w-0 items-center [gap:8px] [flex:0_0_auto]" } else { "composer-actions" },
                            onresize: move |event: ResizeEvent| if let Ok(size) = event.data().get_border_box_size() {
                                geometry.measure(Some(Slot::Send), size.width);
                            },
                            crate::features::voice_call::CallControls {
                                app,
                                compact: compact || phone_layout,
                            }
                            // Dictation sits beside send, as in ChatGPT; the phone keeps it in its drawer.
                            if let Some(media) = media.filter(|_| !phone_layout) {
                                crate::features::media_interaction::DictationMic {
                                    app, media, class: "composer-mic".to_string(),
                                }
                            }
                            if can_queue && !asking {
                                Button { class: "composer-queue-add sk-btn", r#type: "button",
                                    aria_label: "Queue message", title: "Queue message",
                                    onclick: move |_| guarded_queue.call(()),
                                    IconSend {}
                                }
                            }
                            if asking && run_active {
                                Button { class: "composer-stop", r#type: "button",
                                    aria_label: "Stop generating", title: "Stop generating",
                                    onclick: move |_| crate::features::conversations::run::cancel_current_run(app),
                                    svg { width: "18", height: "18", view_box: "0 0 24 24", "aria-hidden": "true", style: "fill:currentColor;stroke:none",
                                        rect { x: "5", y: "5", width: "14", height: "14", rx: "3" }
                                    }
                                }
                            }
                            if asking {
                                Button { class: "request-answer", r#type: "button",
                                    aria_label: "Answer the question",
                                    disabled: !reply_field.as_ref().is_some_and(request_bar::ReplyEditor::ready),
                                    onclick: move |_| {
                                        if let Some(editor) = &reply_field { editor.advance.call(()); }
                                    },
                                    "Answer"
                                }
                            } else {
                            Button {
                                class: if phone_layout { (if can_send || run_active { "mobile-send-btn grid size-11 shrink-0 place-items-center rounded-full border-0 bg-kanto-primary text-kanto-inverse outline-none transition-[opacity,transform] duration-150 hover:opacity-85 focus-visible:outline-2 focus-visible:outline-kanto-accent active:scale-[.96] active" } else { "mobile-send-btn grid size-11 shrink-0 place-items-center rounded-full border-0 bg-kanto-raised text-kanto-muted outline-none focus-visible:outline-2 focus-visible:outline-kanto-accent disabled:opacity-100" }).to_owned() } else { format!("{} {}", if compact { "min-h-[max(44px,calc(44px/var(--ui-scale,1)))] min-w-[max(44px,calc(44px/var(--ui-scale,1)))]" } else { "" }, if can_send || run_active || call_ready {
                                    "composer-send flex cursor-pointer items-center justify-center rounded-full border-0 bg-kanto-primary text-kanto-inverse outline-none transition-opacity duration-150 hover:opacity-85 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-kanto-accent active:opacity-70"
                                } else {
                                    "composer-send flex cursor-default items-center justify-center rounded-full border-0 bg-kanto-raised text-kanto-muted"
                                }) },
                                "data-reduced": (!phone_layout).then(|| reduced.to_string()),
                                aria_label: if run_active { "Stop generating" } else if call_ready { "Start a call" } else if attachment_uploads > 0 { "Wait for attachments to finish" } else if phone_layout && attachments_block_send { "Resolve attachment before sending" } else if goal_pending { "Wait for goal command" } else if goal_command { "Apply goal command" } else if send_runtime_ready { "Send message" } else { "Connect a provider before sending" },
                                disabled: !can_send && !run_active && !call_ready,
                                onclick: move |_| if call_ready { crate::features::voice_call::start_call(app) } else { guarded_send.call(()) },
                                if run_active { StopIcon { phone: phone_layout } } else if phone_layout { IconSend {} } else { SendIcons { call: call_ready } }
                            }
                            }
                        }
                    }
                }
                if let Some(line) = blocked {
                    p { class: "composer-blocked", role: "status", "{line}" }
                }
                // A chat a bot started: where it works, quietly, where the
                // working copy would show. The phone's header names the
                // project, so its line starts at the copy.
                if let Some(place) = bot_place.as_ref() {
                    if let Some(text) = if phone_layout { place.copy.clone() } else { Some(place.line.clone()).filter(|l| !l.is_empty()) } {
                        Div { class: "composer-bot-place", title: "{place.title}",
                            span { class: "composer-branch",
                                BranchIcon {}
                                span { class: "composer-bot-place-text", "{text}" }
                            }
                        }
                    }
                }
                if !phone_layout && !compact && !has_messages && !messenger {
                    // The project is picked in the toolbar pill; with none, no git either, so
                    // the row has only the recovery entry.
                    Div { class: "composer-checkout",
                        Div { class: "composer-checkout-end",
                            if !crate::features::projects::selected_value(&snapshot).is_empty() {
                                crate::features::projects::worktrees::WorktreePicker { app }
                            }
                            crate::features::recovered_drafts::RecoveryEntry { app, compact: true }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn StopIcon(#[props(default)] phone: bool) -> Element {
    if !phone {
        // Desktop: the mock's 20px stop square.
        return rsx! {
            svg { class: "send-stop", style: "fill:currentColor;stroke:none", view_box: "0 0 24 24", "aria-hidden": "true",
                rect { x: "5", y: "5", width: "14", height: "14", rx: "3" }
            }
        };
    }
    rsx! {
        svg { style: "fill:currentColor;stroke:none", view_box: "0 0 24 24", class: "size-[18px]",
            rect { x: "7", y: "7", width: "10", height: "10", rx: "1.5" }
        }
    }
}

/// The send button's two faces, stacked in place: the up arrow, and the
/// waveform that starts a call while nothing is typed. They cross-fade; the
/// button never moves or resizes.
#[component]
fn SendIcons(call: bool) -> Element {
    rsx! {
        span { class: "send-icons", "data-mode": if call { "call" } else { "send" }, "aria-hidden": "true",
            span { class: "send-icon send-icon-up",
                svg { width: "19", height: "19", view_box: "0 0 24 24", style: "fill:none;stroke:currentColor;stroke-width:1.65;stroke-linecap:round;stroke-linejoin:round",
                    path { d: "m5 12 7-7 7 7" }
                    path { d: "M12 19V5" }
                }
            }
            span { class: "send-icon send-icon-call",
                svg { width: "18", height: "18", view_box: "0 0 24 24", style: "fill:none;stroke:currentColor;stroke-width:2;stroke-linecap:round;stroke-linejoin:round",
                    path { d: "M2 10v3" }
                    path { d: "M6 6v11" }
                    path { d: "M10 3v18" }
                    path { d: "M14 8v7" }
                    path { d: "M18 5v13" }
                    path { d: "M22 10v3" }
                }
            }
        }
    }
}

#[component]
fn ContextUsageIndicator(
    estimate: u64,
    chat_id: i64,
    usage: Option<kanto_contracts::conversations::sessions::ChatContextUsage>,
    provider_id: String,
    model: Option<kanto_contracts::providers::catalog::CatalogModelView>,
) -> Element {
    use kanto_frontend_shared::presentation::usage::{context_usage, ContextWindow};

    let model_id = model
        .as_ref()
        .map(|model| model.id.clone())
        .unwrap_or_default();
    let projected = context_usage(
        usage.as_ref(),
        chat_id,
        &provider_id,
        &model_id,
        ContextWindow::CatalogFirst(
            model
                .as_ref()
                .and_then(|model| model.capabilities.context_window.value().copied()),
        ),
    );
    // Reported counts win; otherwise the transcript gives an estimate, which
    // the tooltip says plainly ("About …").
    let estimated = projected.used.is_none();
    let used = projected.used.unwrap_or(estimate);
    let percent = projected
        .window
        .filter(|_| used > 0)
        .map(|window| (used as f64 / window as f64 * 100.0).min(100.0))
        .filter(|percent| *percent >= 1.0 || !estimated);
    let total_cost = projected.total_cost();
    let geometry = try_use_context::<layout::ComposerLayout>();
    // With no measured share there is nothing to show, and the toolbar gets
    // the ring's room back.
    let shown = percent.is_some();
    use_effect(use_reactive!(|shown| {
        if let (false, Some(geometry)) = (shown, geometry) {
            geometry.forget(Slot::Context);
        }
    }));
    let Some(progress) = percent else {
        return rsx! {};
    };
    let share = format_percent(progress);
    let headline = context_line(progress, estimated);
    let tokens = format!(
        "{} of {} tokens",
        format_tokens(used),
        projected.window.map(format_tokens).unwrap_or_default()
    );
    let level = if progress >= 95.0 {
        "full"
    } else if progress >= 80.0 {
        "warn"
    } else {
        "ok"
    };
    let circumference = 2.0 * std::f64::consts::PI * 8.0;
    let dash_offset = circumference * (1.0 - progress / 100.0);

    rsx! {
        Div {
            class: "composer-context-usage group relative shrink-0",
            onresize: move |event: ResizeEvent| if let (Some(geometry), Ok(size)) = (geometry, event.data().get_border_box_size()) {
                geometry.measure(Some(Slot::Context), size.width + 8.0);
            },
            tabindex: "0",
            aria_label: "{headline}",
            svg { class: "overflow-visible", width: "20", height: "20", view_box: "0 0 20 20", "aria-hidden": "true",
                g { transform: "rotate(-90 10 10)",
                    circle { class: "context-ring-track", fill: "none", stroke_width: "2", cx: "10", cy: "10", r: "8" }
                    circle {
                        class: "context-ring-arc", "data-level": level, fill: "none", stroke_width: "2", stroke_linecap: "round",
                        cx: "10", cy: "10", r: "8",
                        stroke_dasharray: "{circumference}", stroke_dashoffset: "{dash_offset}",
                    }
                }
            }
            span { class: "context-percent", aria_hidden: "true", "{share}%" }
            Div { class: "composer-context-tooltip absolute bottom-[calc(100%+10px)] right-0 z-30 hidden group-hover:block group-focus-visible:block", role: "tooltip",
                strong { class: "usage-headline", "{headline}" }
                span { "{tokens}" }
                if total_cost.is_some() {
                    span { "{format_cost(total_cost)} so far" }
                }
            }
        }
    }
}

/// Whole percents, with "<1" for a share that is real but rounds to nothing.
fn format_percent(value: f64) -> String {
    if value > 0.0 && value < 1.0 {
        "<1".into()
    } else {
        format!("{}", value.round() as u64)
    }
}

/// "42% of context used", or "About 42% …" while the figure is an estimate.
fn context_line(percent: f64, estimated: bool) -> String {
    format!(
        "{}{}% of context used",
        if estimated { "About " } else { "" },
        format_percent(percent)
    )
}

/// The transcript's size when the provider has not reported a count: about
/// four characters a token, from the latest compaction on, reasoning left out.
fn transcript_tokens(messages: &[crate::features::conversations::state::ChatMessage]) -> u64 {
    use crate::features::conversations::state::MessageRole;
    let start = messages
        .iter()
        .rposition(|message| message.role == MessageRole::Compaction)
        .unwrap_or(0);
    messages[start..]
        .iter()
        .filter(|message| message.role != MessageRole::Thinking)
        .map(|message| (message.content.len() as u64).div_ceil(4))
        .sum()
}

#[derive(Clone, Copy)]
struct Blocked {
    quiet: bool,
    running: bool,
    tried_mid_run: bool,
    model_ready: bool,
    model_chosen: bool,
    any_provider: bool,
}

/// Why Send can't go, in one short line; nothing while it can. Only a
/// missing model holds it: a signed-out account says so in the chat.
fn blocked_line(state: Blocked) -> Option<String> {
    if state.quiet {
        return None;
    }
    if state.running {
        return state
            .tried_mid_run
            .then(|| "Still replying. Stop it to send this.".to_owned());
    }
    if state.model_ready || state.model_chosen {
        None
    } else if state.any_provider {
        Some("Pick a model to send".to_owned())
    } else {
        Some("Connect a provider to send".to_owned())
    }
}

#[component]
fn BranchIcon() -> Element {
    rsx! {
        svg { width: "13", height: "13", view_box: "0 0 24 24", "aria-hidden": "true",
            style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
            circle { cx: "6", cy: "6", r: "3" }
            circle { cx: "18", cy: "6", r: "3" }
            circle { cx: "6", cy: "18", r: "3" }
            path { d: "M18 9a9 9 0 0 1-9 9M6 9v6" }
        }
    }
}

/// The empty chat's greeting: a bot's own face and starters, the project it
/// works in, or an open question.
#[component]
fn EmptyChatHeading(app: Signal<AppState>) -> Element {
    let state = app.read();
    if let Some(bot) = crate::features::conversations::botchat::intro_bot(&state) {
        drop(state);
        return rsx! { crate::features::conversations::botchat::Intro { app, bot } };
    }
    let project = crate::features::projects::selected_title(&state);
    let locked =
        crate::features::projects::directory_locked(&state) || state.projects.pending.is_some();
    drop(state);
    rsx! {
        if let Some(project) = project {
            h1 { "What’s next in " strong { "{project}" } "?" }
            Button { class: "composer-empty-skip", r#type: "button", disabled: locked,
                onclick: move |_| crate::features::projects::select_value(app, String::new(), || {}),
                "or just chat"
            }
        } else {
            h1 { "What’s on your mind?" }
        }
    }
}

/// The level the pill shows, as the mock's `effortFor`: `wanted` when the model offers it (the
/// provider's default wants the agent's level), else Medium, else the model's first level.
/// None only for a model without levels.
fn shown_effort(
    levels: &[kanto_contracts::providers::ThinkingVariant],
    wanted: kanto_contracts::providers::ThinkingVariant,
    agent: kanto_contracts::providers::ThinkingVariant,
) -> Option<kanto_contracts::providers::ThinkingVariant> {
    use kanto_contracts::providers::ThinkingVariant::{Default, Medium};
    let wanted = if wanted == Default { agent } else { wanted };
    let offered = |level| level != Default && levels.contains(&level);
    [wanted, Medium]
        .into_iter()
        .find(|level| offered(*level))
        .or_else(|| levels.iter().copied().find(|level| *level != Default))
}

fn model_capability_summary(
    model: &kanto_contracts::providers::catalog::CatalogModelView,
) -> String {
    let mut details = vec![model.protocol.label().to_owned()];
    if let Some(context) = model.capabilities.context_window.value() {
        details.push(format!("{} context", format_tokens(*context)));
    }
    if let Some(output) = model.capabilities.max_output_tokens.value() {
        details.push(format!("{} max output", format_tokens(*output)));
    }
    if let Some(modalities) = model
        .capabilities
        .input_modalities
        .value()
        .filter(|values| !values.is_empty())
    {
        details.push(format!("{} input", modalities.join(" + ")));
    }
    details.join(" · ")
}

fn composer_stage_modifiers(at_bottom: bool, animate: bool) -> &'static str {
    match (at_bottom, animate) {
        (true, true) => "composer-stage-bottom composer-stage-motion",
        (true, false) => "composer-stage-bottom",
        (false, true) => "composer-stage-motion",
        (false, false) => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_always_names_a_real_effort_when_the_model_has_levels() {
        use kanto_contracts::providers::ThinkingVariant::{Default, High, Low, Max, Medium};
        let claude = [Low, Medium, High, Max];
        assert_eq!(shown_effort(&claude, High, Default), Some(High));
        // The provider's default shows the agent's level, else Medium.
        assert_eq!(shown_effort(&claude, Default, Max), Some(Max));
        assert_eq!(shown_effort(&claude, Default, Default), Some(Medium));
        // A level the model lacks falls back the same way; a model without Medium shows its first.
        assert_eq!(shown_effort(&[Low, High], Max, Default), Some(Low));
        assert_eq!(shown_effort(&[], High, Default), None);
    }

    fn authenticated() -> AppState {
        let mut state = AppState::default();
        state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    }

    #[test]
    fn project_uses_the_shared_search_picker_without_a_permanent_registration_form() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = authenticated();
                state.runtime.picker =
                    Some(crate::features::provider_catalog::state::RuntimePickerView::Project);
                state
                    .projects
                    .registered
                    .push(kanto_contracts::projects::ProjectDirectory {
                        id: "fixture-directory".into(),
                        label: "Kanto".into(),
                        path: "/projects/kanto".into(),
                        record_id: None,
                    });
                state
            });
            rsx! {
                div { style: "height:100dvh;display:flex;flex-direction:column",
                    crate::components::desktop::top_bar::TopBar { app }
                    div { class: "composer-layout relative flex min-h-0 flex-1 flex-col overflow-hidden",
                        LandingView { has_messages: false, app, on_send: |_| {} }
                    }
                }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        // Effects run after renderer commits. A retained attachment surface can
        // request an earlier commit before the project-open effect is polled.
        // Drain ready work, just as the renderer does; do not sleep or change UI state.
        use std::{
            future::Future,
            task::{Context, Waker},
        };
        for turn in 0..64 {
            dom.render_immediate_to_vec();
            let pending = {
                let mut work = std::pin::pin!(dom.wait_for_work());
                work.as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            };
            if pending {
                break;
            }
            assert!(turn < 63, "Project picker did not settle");
        }
        let html = dioxus::ssr::pre_render(&dom);
        // The project | access panel, as the mock: Chat, then each project with its path.
        assert!(html.contains("placeholder=\"Search projects…\""));
        assert!(html.contains("aria-label=\"Search projects\""));
        assert!(html.contains("/projects/kanto"));
        // Hydration markers wrap dynamic text, so match the words alone.
        assert!(html.contains("Chat"));
        assert!(!html.contains("Let the agent pick"));
        assert!(!html.contains("class=\"composer-picker-group"));
        assert!(!html.contains("private working folder"));
        assert!(!html.contains("<details"));
    }

    #[test]
    fn closed_composer_starts_with_one_file_menu_and_one_project_picker() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = authenticated();
                state.runtime.thinking_override =
                    Some(kanto_contracts::providers::ThinkingVariant::Default);
                state
                    .projects
                    .registered
                    .push(kanto_contracts::projects::ProjectDirectory {
                        id: "fixture-directory".into(),
                        label: "workspace".into(),
                        path: "/projects/workspace".into(),
                        record_id: None,
                    });
                state.projects.selected_id = Some("fixture-directory".into());
                state
            });
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let full = dioxus::ssr::render(&dom);
        // The inert retained compact drawer has its own project action. Inspect
        // the live wide composer, not hidden controls in the other presentation.
        let html = full.split_once("class=\"composer-surface").unwrap().1;
        assert_eq!(html.matches("aria-label=\"Add files\"").count(), 1);
        assert!(!html.contains(">Saved files<"));
        assert!(!html.contains("Choose thinking variant"));
        assert_eq!(html.matches("<textarea").count(), 1);
        let toolbar = html.find("class=\"composer-toolbar").unwrap();
        let add = html.find("aria-label=\"Add files\"").unwrap();
        let pill = html
            .find("class=\"runtime-trigger place-trigger\"")
            .unwrap();
        let checkout = html.find("class=\"composer-checkout\"").unwrap();
        // Project | access is one pill in the toolbar right after +; the row
        // under the card keeps the branch and worktree only.
        assert!(toolbar < add && add < pill && pill < checkout, "{html}");
        assert_eq!(
            html.matches("class=\"runtime-trigger place-trigger\"")
                .count(),
            1
        );
        // Attributes render in name order, so the pill starts at its button.
        let pill = &html[html[..pill].rfind("<button").unwrap()..checkout];
        assert!(
            pill.contains("class=\"project-label\">workspace</span>"),
            "{pill}"
        );
        assert!(pill.contains("title=\"Project and access\""), "{pill}");
        assert!(pill.contains("aria-haspopup=\"dialog\""), "{pill}");
        // A project always names its access: Write in the pill, in full for the label.
        let label = "aria-label=\"Project: workspace, access: Workspace write\"";
        assert!(pill.contains(label), "{pill}");
        assert!(
            pill.contains("class=\"composer-access-value\">Write</span>"),
            "{pill}"
        );
        assert!(!html.contains("place-panel"));
        assert!(!html.contains("composer-access-trigger"));
        assert!(!html.contains("aria-label=\"Choose project\""));
        assert!(!html.contains("Branch: Auto, not available yet"));
        // The branch chip waits for the real branch; it never says Auto.
        assert!(!html[checkout..].contains("Choose branch and worktree"));
        assert!(!html[checkout..].contains("Auto"));
    }

    #[test]
    fn a_bot_chat_has_a_messenger_box_and_greets_with_the_bot() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = authenticated();
                state.bots.items.push(
                    serde_json::from_value(serde_json::json!({
                        "id": "b1", "name": "Juno", "icon": "", "instructions": "",
                        "agent_id": "a", "provider": "p", "model": "m",
                        "thinking_variant": "Default", "created_at": 1, "tag": "Plans your week",
                    }))
                    .unwrap(),
                );
                state.bots.pending_chat_bot = Some("b1".into());
                state
            });
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("placeholder=\"Message Juno\""), "{html}");
        assert!(
            html.contains("<h1>Juno</h1>") && html.contains("Plans your week"),
            "{html}"
        );
        assert!(!html.contains("What’s on your mind?"), "{html}");
        let surface = html.split_once("class=\"composer-surface").unwrap().1;
        // + and send only: the bot's model and access are its own.
        assert!(!surface.contains("class=\"composer-selectors"), "{surface}");
        assert!(!surface.contains("composer-place"), "{surface}");
        assert!(!surface.contains("aria-label=\"Model: "), "{surface}");
        assert!(surface.contains("aria-label=\"Add files\""), "{surface}");
    }

    #[test]
    fn strip_names_no_machine_and_never_says_auto() {
        fn fixture() -> Element {
            let app = use_signal(authenticated);
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let place = html.find("class=\"composer-place\"").unwrap();
        let place = &html[place..place + html[place..].find("composer-selectors").unwrap()];
        // No project reads as Chat (its temp folder), never "No project", and
        // the pill names its access: Chat | Write.
        assert!(
            place.contains("class=\"project-label\">Chat</span>"),
            "{place}"
        );
        let label = "aria-label=\"Project: Chat, access: Workspace write\"";
        assert!(place.contains(label), "{place}");
        assert!(
            place.contains("class=\"composer-access-value\">Write</span>"),
            "{place}"
        );
        assert!(
            !place.contains("No project") && !place.contains(">Auto<"),
            "{place}"
        );
        assert!(!place.to_lowercase().contains("machine"), "{place}");
        let strip = &html[html.find("class=\"composer-checkout\"").unwrap()..];
        assert!(!strip.contains("Choose project"), "{strip}");
        assert!(!strip.contains("Auto"), "{strip}");
        assert!(!strip.to_lowercase().contains("machine"), "{strip}");
        assert!(!strip.contains(&"a".repeat(32)), "{strip}");
        // No reply yet, so no stats line and no branch chip.
        assert!(!strip.contains("request-stats"), "{strip}");
        assert!(!strip.contains("Choose branch and worktree"), "{strip}");
    }

    #[test]
    fn wide_empty_state_greets_and_the_context_ring_hides_when_unknown() {
        fn fixture() -> Element {
            let app = use_signal(authenticated);
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("What’s on your mind?"), "{html}");
        assert!(!html.contains("How can I help"), "{html}");
        assert!(!html.contains("Connect a model provider in Settings to start chatting."));
        assert!(html.contains("Connect a provider"));
        assert!(!html.contains("class=\"composer-context-usage"));
        assert!(!html.contains("stroke-dasharray=\"2 2\""));
    }

    #[test]
    fn provider_action_requires_a_ready_credential_not_a_model_catalog() {
        use crate::features::provider_catalog::state::{ProviderAccount, ProviderAccountStatus};
        fn fixture((status, credential_present): (ProviderAccountStatus, bool)) -> Element {
            let app = use_signal(move || {
                let mut state = authenticated();
                state.auth.accounts.push(ProviderAccount {
                    id: "account".into(),
                    provider_id: "openai".into(),
                    label: "OpenAI".into(),
                    credential_present,
                    status,
                    detail: None,
                    method: String::new(),
                    region: String::new(),
                });
                state
            });
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        for (status, credential, picker) in [
            (ProviderAccountStatus::Ready, true, true),
            (ProviderAccountStatus::Ready, false, false),
            (ProviderAccountStatus::Disabled, true, false),
        ] {
            let mut dom = VirtualDom::new_with_props(fixture, (status, credential));
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert_eq!(html.contains(">Connect a provider</span>"), !picker);
            assert_eq!(html.contains("aria-label=\"Model: "), picker);
            assert!(!html.contains("runtime-unavailable"));
        }
    }

    #[test]
    fn capability_tooltip_keeps_only_reported_facts() {
        use kanto_contracts::providers::catalog::{
            CapabilityStatus, CatalogModelView, ModelProtocol,
        };
        let mut model = CatalogModelView {
            family: None,
            id: "model".into(),
            label: "Model".into(),
            protocol: ModelProtocol::OpenAiResponses,
            speed_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![],
            capabilities: Default::default(),
            selection_notice: None,
            cached_at: 0,
        };
        assert_eq!(model_capability_summary(&model), model.protocol.label());
        model.capabilities.context_window = CapabilityStatus::available(1000);
        assert_eq!(
            model_capability_summary(&model),
            "OpenAI Responses · 1.0K context"
        );
    }

    #[test]
    fn send_is_blocked_with_one_quiet_reason() {
        let base = Blocked {
            quiet: false,
            running: false,
            tried_mid_run: false,
            model_ready: false,
            model_chosen: true,
            any_provider: true,
        };
        assert_eq!(
            blocked_line(Blocked {
                quiet: true,
                ..base
            }),
            None
        );
        assert_eq!(
            blocked_line(Blocked {
                model_ready: true,
                ..base
            }),
            None
        );
        assert_eq!(
            blocked_line(Blocked {
                running: true,
                ..base
            }),
            None
        );
        assert_eq!(
            blocked_line(Blocked {
                running: true,
                tried_mid_run: true,
                ..base
            })
            .as_deref(),
            Some("Still replying. Stop it to send this.")
        );
        // A chosen model on a signed-out account sends; the chat says why it didn't go.
        assert_eq!(blocked_line(base), None);
        assert_eq!(
            blocked_line(Blocked {
                model_chosen: false,
                ..base
            })
            .as_deref(),
            Some("Pick a model to send")
        );
        assert_eq!(
            blocked_line(Blocked {
                model_chosen: false,
                any_provider: false,
                ..base
            })
            .as_deref(),
            Some("Connect a provider to send")
        );
    }

    #[test]
    fn context_line_says_about_only_for_an_estimate() {
        assert_eq!(context_line(42.4, false), "42% of context used");
        assert_eq!(context_line(42.4, true), "About 42% of context used");
    }

    #[test]
    fn the_checkout_row_shows_before_the_first_message_only() {
        fn fixture(has_messages: bool) -> Element {
            let app = use_signal(authenticated);
            rsx! { LandingView { has_messages, app, on_send: |_| {} } }
        }
        for has_messages in [false, true] {
            let mut dom = VirtualDom::new_with_props(fixture, has_messages);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert_eq!(html.contains("class=\"composer-checkout\""), !has_messages);
            // No project, no git: the row stays quiet instead of saying "No worktree".
            assert!(!html.contains("No worktree"), "{html}");
            // The pill stays: a started chat opens the same panel.
            let place = html.find("class=\"composer-place\"").unwrap();
            let end = place + html[place..].find("composer-selectors").unwrap();
            let pill = &html[place..end];
            assert!(
                pill.contains("class=\"project-label\">Chat</span>"),
                "{pill}"
            );
            assert!(pill.contains("aria-haspopup=\"dialog\""), "{pill}");
        }
    }

    #[test]
    fn the_place_panel_lists_chat_first_and_the_access_levels_beside() {
        use crate::features::conversations::composer::access;
        use kanto_contracts::runs::access::AccessScope;
        fn fixture(has_messages: bool) -> Element {
            let app = use_signal(|| {
                let mut state = authenticated();
                state
                    .projects
                    .registered
                    .push(kanto_contracts::projects::ProjectDirectory {
                        id: "fixture-directory".into(),
                        label: "workspace".into(),
                        path: "/projects/workspace".into(),
                        record_id: None,
                    });
                state.runtime.picker = Some(RuntimePickerKind::Project);
                state
            });
            access::provide();
            rsx! { LandingView { has_messages, app, on_send: |_| {} } }
        }
        for has_messages in [false, true] {
            let mut dom = VirtualDom::new_with_props(fixture, has_messages);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            let start = "class=\"runtime-menu runtime-panel place-panel with-side\"";
            let at = html.find(start).expect(&html);
            let panel = &html[html[..at].rfind("<div").unwrap()..];
            assert!(
                panel.contains("aria-label=\"Project and access\""),
                "{panel}"
            );
            assert!(
                panel.contains("placeholder=\"Search projects…\""),
                "{panel}"
            );
            assert!(
                panel.contains("<h3 class=\"runtime-group-name\">Project</h3>"),
                "{panel}"
            );
            let chat = panel.find("<span>Chat</span>").expect(panel);
            assert!(
                chat < panel.find("<span>workspace</span>").expect(panel),
                "{panel}"
            );
            assert!(panel.contains(">/projects/workspace</small>"), "{panel}");
            assert!(panel.contains("<span>Add project…</span>"), "{panel}");
            let head = "<div class=\"runtime-side-head\"><span>Access</span></div>";
            assert!(panel.contains(head), "{panel}");
            for scope in [
                AccessScope::ReadOnly,
                AccessScope::WorkspaceWrite,
                AccessScope::AutoReview,
                AccessScope::FullAccess,
            ] {
                let level = format!("<span>{}</span>", access::label(scope));
                assert!(panel.contains(&level), "{panel}");
            }
            // The Access column is a group, its levels enabled while nothing runs,
            // with a check on the chat's level.
            let group = "<div class=\"runtime-side\" role=\"group\" aria-label=\"Access\">";
            let side = &panel[panel.find(group).expect(panel)..];
            let side = &side[..side.find("composer-selectors").expect(side)];
            assert!(!side.contains("disabled"), "{side}");
            let checked = "<span>Workspace write</span><span class=\"runtime-option-check\"><svg";
            assert!(side.contains(checked), "{side}");
            // A started chat keeps its project: the others open a new chat.
            assert_eq!(
                panel.contains("Opens a new chat here"),
                has_messages,
                "{panel}"
            );
        }
    }

    #[test]
    fn context_share_rounds_like_the_mock() {
        assert_eq!(format_percent(0.4), "<1");
        assert_eq!(format_percent(0.0), "0");
        assert_eq!(format_percent(42.5), "43");
        assert_eq!(format_percent(100.0), "100");
    }

    #[test]
    fn wide_composer_rules_reach_the_wide_layout_only() {
        let css = include_str!("composer.css");
        let mut rules = 0;
        for rule in css.split('}') {
            let selector = rule
                .rsplit("*/")
                .next()
                .unwrap()
                .split('{')
                .next()
                .unwrap()
                .trim();
            if selector.is_empty() {
                continue;
            }
            rules += 1;
            assert!(
                selector.starts_with(".kanto-app[data-phone=false] "),
                "{selector}"
            );
        }
        assert!(rules > 40);
        assert!(!css.contains('#'), "colours come from tokens");
        for value in [
            "min-height: 96px; padding: 14px 16px 10px",
            "border-radius: 26px",
            "transition: stroke-dashoffset 340ms cubic-bezier(.22, 1, .36, 1)",
            "margin: 6px 0 0; padding: 0 10px; border: 0",
        ] {
            assert!(css.contains(value), "{value}");
        }
    }

    #[test]
    fn slash_draft_opens_the_command_completion_menu() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = authenticated();
                state.chat.input = "/".into();
                state
            });
            rsx! { LandingView { has_messages: false, app, on_send: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("role=\"option\"").count(), 2, "{html}");
        assert!(html.contains("/plan"));
        assert!(html.contains("/goal"));
    }

    #[test]
    fn composer_position_and_animation_are_independent() {
        assert_eq!(composer_stage_modifiers(false, false), "");
        assert_eq!(
            composer_stage_modifiers(false, true),
            "composer-stage-motion"
        );
        assert_eq!(
            composer_stage_modifiers(true, false),
            "composer-stage-bottom"
        );
        assert_eq!(
            composer_stage_modifiers(true, true),
            "composer-stage-bottom composer-stage-motion"
        );
    }
}
