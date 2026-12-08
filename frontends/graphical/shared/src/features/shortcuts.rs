//! One device-local shortcut map shared by dispatch, Settings and shortcut hints.
use crate::components::shared::command_picker::remember_command_focus;
use crate::features::conversations::start_new_chat;
use crate::features::conversations::state::MessageRole;
use crate::features::notice::Notices;
use crate::features::provider_catalog::state::RuntimePickerView;
use crate::models::AppState;
use crate::models::CommandSurface;
use crate::routes::AppRoute;
use kanto_contracts::device_preferences::{ThinkingView, ToolCallView};
use kanto_frontend_shared::commands::shortcut_bindings as bindings;
pub(crate) mod selection;
mod settings;
#[cfg(test)]
mod tests;
use crate::platform::preferences::{self, Preference};
pub(crate) use bindings::{Bindings, Chord};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_frontend_shared::commands::shortcuts::{ShortcutAction, ShortcutPlatform};
pub(crate) use settings::ShortcutSettingsPanel;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Shortcuts {
    pub value: Signal<Bindings>,
    pub ready: Signal<bool>,
    pub saving: Signal<bool>,
    pub recording: Signal<bool>,
    owner: ScopeId,
    #[cfg(target_arch = "wasm32")]
    pub selection_peek: Signal<Option<(String, String)>>,
}
fn state() -> Shortcuts {
    let value = use_signal(Bindings::default);
    let ready = use_signal(|| false);
    let saving = use_signal(|| false);
    let recording = use_signal(|| false);
    #[cfg(target_arch = "wasm32")]
    let selection_peek = use_signal(|| None);
    use_context_provider(|| Shortcuts {
        value,
        ready,
        saving,
        recording,
        owner: current_scope_id(),
        #[cfg(target_arch = "wasm32")]
        selection_peek,
    })
}
pub(crate) fn provide() {
    let shortcuts = state();
    use_effect(move || shortcuts.reload());
}
pub(crate) fn current() -> Option<Shortcuts> {
    try_consume_context()
}
pub(crate) fn effective() -> Bindings {
    current()
        .map(|state| state.value.read().clone())
        .unwrap_or_default()
}
pub(crate) fn hint(action: ShortcutAction, title: &str) -> String {
    match effective().label(action, crate::platform::input::shortcut_platform()) {
        Some(keys) => format!("{title} ({keys})"),
        None => title.into(),
    }
}
const SAVE_ERROR: &str = "Couldn't save shortcuts.";

impl Shortcuts {
    fn reload(self) {
        // This device preference is shared by the application, not by an account.
        Runtime::current().spawn(self.owner, async move {
            let result = super::appearance::retry_device_read(|| async {
                match preferences::load(Preference::Shortcuts).await? {
                    Some(raw) => Bindings::parse(&raw, crate::platform::input::shortcut_platform()),
                    None => Ok(Bindings::default()),
                }
            })
            .await;
            self.accept_read(result);
        });
    }
    fn accept_read(mut self, result: Result<Bindings, String>) {
        if let Ok(value) = result {
            self.value.set(value);
            self.ready.set(true);
        }
    }
    pub fn change(
        self,
        next: Bindings,
        platform: ShortcutPlatform,
        notices: Notices,
        failed: Signal<bool>,
    ) -> bool {
        let encoded =
            serde_json::to_string(&next).map_err(|_| "Could not encode shortcuts.".to_owned());
        self.persist(next, platform, notices, failed, async move {
            preferences::save(Preference::Shortcuts, encoded?).await
        })
    }
    fn persist(
        mut self,
        next: Bindings,
        platform: ShortcutPlatform,
        notices: Notices,
        mut failed: Signal<bool>,
        write: impl std::future::Future<Output = Result<(), String>> + 'static,
    ) -> bool {
        if !*self.ready.peek() || *self.saving.peek() {
            return false;
        }
        if let Err(error) = next.validate(platform) {
            failed.set(true);
            notices.show(error);
            return false;
        }
        self.saving.set(true);
        failed.set(false);
        notices.withdraw(SAVE_ERROR);
        Runtime::current().spawn(self.owner, async move {
            // Do not publish unacknowledged changes or tie a disk write to an editor.
            // Storage wording stays out of the notice.
            match write.await {
                Ok(()) => self.value.set(next),
                Err(_) => {
                    // The editor stays open when it is still there.
                    if let Ok(mut failed) = failed.try_write() {
                        *failed = true;
                    }
                    notices.show(SAVE_ERROR);
                }
            }
            self.saving.set(false);
        });
        true
    }
}

pub(crate) fn selection_supported(mobile: bool) -> bool {
    !mobile
}

pub(crate) fn dispatch_app_action(
    action: ShortcutAction,
    mut app: Signal<AppState>,
    navigator: dioxus::prelude::dioxus_router::Navigator,
    mobile: bool,
) {
    match action {
        ShortcutAction::SurfaceClose => {
            let mut state = app.write();
            if state.ui.command_surface.take().is_some() {
                state.ui.command_query.clear();
                return;
            }
            if state.runtime.picker.take().is_some() {
                return;
            }
            if state.ui.active_modal.take().is_some() {
                return;
            }
            if state.ui.sidebar_open {
                state.ui.sidebar_open = false;
            }
        }
        ShortcutAction::RunStop => {
            let snapshot = app.read();
            let active =
                snapshot.chat.pending_run_chat_id == Some(snapshot.chat.selected_chat as i64);
            drop(snapshot);
            if active {
                crate::features::conversations::run::cancel_current_run(app);
            }
        }
        ShortcutAction::CommandPalette => {
            remember_command_focus();
            app.with_mut(|state| {
                state.ui.command_query.clear();
                state.ui.command_surface = Some(CommandSurface::Palette);
            });
        }
        ShortcutAction::NewChat => {
            dismiss_navigation_surfaces(app, true);
            navigator.push(AppRoute::Chat {});
            start_new_chat(app);
            focus_composer();
        }
        ShortcutAction::OpenDashboard if !mobile => {
            dismiss_navigation_surfaces(app, false);
            navigator.push(AppRoute::Chat {});
            crate::features::workspace::tabs::open_dashboard(app);
        }
        ShortcutAction::FocusComposer => {
            dismiss_navigation_surfaces(app, true);
            front_chat(app);
            navigator.push(AppRoute::Chat {});
            focus_composer();
        }
        ShortcutAction::AddSelection => {
            #[cfg(target_arch = "wasm32")]
            {
                if selection_supported(mobile) {
                    if let Err(message) = selection::import_focused(app) {
                        crate::features::notice::show(app, message);
                    }
                }
            }
        }
        ShortcutAction::SearchChats => {
            dismiss_navigation_surfaces(app, true);
            navigator.push(AppRoute::Chat {});
            crate::components::shared::modals::open_search(app);
        }
        ShortcutAction::AddProject => {
            dismiss_navigation_surfaces(app, true);
            navigator.push(AppRoute::Chat {});
            crate::features::projects::open_create(app);
        }
        ShortcutAction::ToggleSidebar => {
            dismiss_navigation_surfaces(app, false);
            navigator.push(AppRoute::Chat {});
            if mobile {
                let open = app.read().ui.sidebar_open;
                app.write().ui.sidebar_open = !open;
            } else {
                let collapsed = app.read().ui.desktop_sidebar_collapsed;
                app.write().ui.desktop_sidebar_collapsed = !collapsed;
            }
        }
        ShortcutAction::SelectModel => {
            dismiss_navigation_surfaces(app, true);
            front_chat(app);
            navigator.push(AppRoute::Chat {});
            app.write().runtime.picker = Some(RuntimePickerView::Model);
        }
        ShortcutAction::SelectMainAgent => {
            dismiss_navigation_surfaces(app, true);
            front_chat(app);
            navigator.push(AppRoute::Chat {});
            app.write().runtime.picker = Some(RuntimePickerView::Agent);
        }
        ShortcutAction::SelectThinking => {
            dismiss_navigation_surfaces(app, true);
            front_chat(app);
            navigator.push(AppRoute::Chat {});
            app.write().runtime.picker = Some(RuntimePickerView::Variant);
        }
        ShortcutAction::OpenSettings => {
            dismiss_navigation_surfaces(app, true);
            navigator.push(AppRoute::Settings {});
        }
        ShortcutAction::ShowShortcuts => {
            remember_command_focus();
            app.with_mut(|state| {
                state.ui.command_query.clear();
                state.ui.command_surface = Some(CommandSurface::Shortcuts);
            });
        }
        ShortcutAction::ToggleTools => {
            use crate::features::device_preferences::{Change, DeviceExperience};
            let Some(device) = try_consume_context::<DeviceExperience>() else {
                return;
            };
            let (mut next, revision) = {
                let saved = device.value.peek();
                (saved.chat, saved.revision)
            };
            next.tool_calls = match next.tool_calls {
                ToolCallView::Full => ToolCallView::Minimal,
                ToolCallView::Minimal => ToolCallView::Compressed,
                ToolCallView::Compressed => ToolCallView::Full,
            };
            let view = next.tool_calls;
            device.change_after_save(app, revision, Change::Chat(next), move || {
                crate::features::notice::show(app, format!("Tool view: {}", tool_view_label(view)));
            });
        }
        ShortcutAction::ToggleReasoning => {
            let shown = app.with_mut(|state| {
                state.chat.thinking = if state.chat.thinking == ThinkingView::Full {
                    ThinkingView::Compressed
                } else {
                    ThinkingView::Full
                };
                state.chat.thinking == ThinkingView::Full
            });
            crate::features::notice::show(
                app,
                if shown {
                    "Reasoning shown"
                } else {
                    "Reasoning hidden"
                },
            );
        }
        ShortcutAction::CopyLastResponse => {
            let response = app
                .read()
                .chat
                .messages
                .iter()
                .rev()
                .find(|message| {
                    message.role == MessageRole::Assistant
                        && message.persisted
                        && !message.content.trim().is_empty()
                })
                .cloned();
            if let Some(response) = response {
                let clipboard = consume_context::<crate::platform::clipboard::Clipboard>();
                let source = crate::features::run_view::capture(app);
                let metadata = app.peek().chat.history.entries.get(&response.id).copied();
                let offset = app
                    .peek()
                    .chat
                    .history
                    .content_offsets
                    .get(&response.id)
                    .copied()
                    .unwrap_or_default();
                let epoch = app.peek().chat.history.epoch;
                spawn(async move {
                    let result = crate::features::conversations::history::copy_message(
                        &source,
                        response.id,
                        response.content,
                        metadata,
                        epoch,
                        offset,
                        &clipboard,
                    )
                    .await;
                    if !source.current() {
                        return;
                    }
                    let status = match result {
                        Ok(()) => "Last response copied".to_owned(),
                        Err(error) => error,
                    };
                    crate::features::notice::show(app, status);
                });
            } else {
                crate::features::notice::show(app, "No completed response to copy");
            }
        }
        // Feature-specific navigation is dispatched by its focused owner.
        _ => {}
    }
}

/// Composer keys act on the chat, so a page tab in front gives way to it.
fn front_chat(mut app: Signal<AppState>) {
    app.with_mut(|state| {
        crate::features::workspace::tabs::show_chat(state);
        state.ui.desktop_scheduled = false;
    });
}

pub(crate) fn dismiss_navigation_surfaces(mut app: Signal<AppState>, close_sidebar: bool) {
    app.with_mut(|state| {
        state.ui.command_surface = None;
        state.ui.command_query.clear();
        state.runtime.picker = None;
        state.ui.active_modal = None;
        if close_sidebar {
            state.ui.sidebar_open = false;
        }
    });
}
pub(crate) fn focus_composer() {
    crate::primitives::focus::request("Message Kanto Bot");
}

fn tool_view_label(view: ToolCallView) -> &'static str {
    match view {
        ToolCallView::Full => "Full",
        ToolCallView::Minimal => "Minimal",
        ToolCallView::Compressed => "Compressed",
    }
}
