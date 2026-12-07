//! A dialog return is input to the pre-open owner, never a new acquisition.
use super::*;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

/// An immutable frontend correlation token, not backend authorization. The
/// captured connection still authenticates every upload on the owning runtime.
#[derive(Clone)]
pub(super) struct Capture {
    pub source: run_view::Source,
    pub target: Target,
    pub epoch: u64,
    pub binding: Option<kanto_contracts::identity::SessionBinding>,
    pub workspace: Option<kanto_contracts::projects::PrepareChatWorkspace>,
    principal: Option<String>,
    ticket: Edit,
}

pub(super) fn navigation_error(state: &AppState) -> Option<&'static str> {
    if state.chat.loading_chat {
        Some("Chat is still loading. Choose the file again once it opens.")
    } else if state.chat.conversation_pending || state.projects.pending.is_some() {
        Some("Wait for the chat change to finish, then choose the file again.")
    } else if state.chat.selected_chat == 0
        && state.chat.goal_pending.is_some_and(|(chat, _)| chat == 0)
    {
        Some("Wait for the goal command to finish, then choose the file again.")
    } else {
        None
    }
}

/// Must finish synchronously in the activation handler, before its default
/// action invokes the picker. Do not call this from a returned change event.
pub(super) fn capture(mut app: Signal<AppState>) -> Option<Capture> {
    let error = navigation_error(&app.peek());
    if let Some(error) = error {
        crate::features::notice::show(app, error);
        return None;
    }
    let source = run_view::capture(app);
    if !source.current() {
        return None;
    }
    let mut state = app.write();
    state.attachment_state.acquisition = Edit::default();
    Some(Capture {
        source,
        target: Target::capture(&state),
        epoch: state.chat.attachment_epoch,
        binding: state.auth.binding.clone(),
        workspace: workspace::request(&mut state),
        principal: state.auth.principal_id.clone(),
        ticket: state.attachment_state.acquisition.clone(),
    })
}

impl Capture {
    pub fn current(&self) -> bool {
        self.source.current()
            && self.source.app.try_peek().is_ok_and(|state| {
                state.auth.principal_id == self.principal
                    && state.attachment_state.acquisition == self.ticket
                    && navigation_error(&state).is_none()
            })
    }

    fn invalidate(&self) {
        let mut app = self.source.app;
        if app
            .try_peek()
            .is_ok_and(|state| state.attachment_state.acquisition == self.ticket)
        {
            app.write().attachment_state.acquisition = Edit::default();
        }
    }
}

#[derive(Default)]
pub(super) struct Dialog {
    opened: bool,
    owner: Option<Capture>,
}
impl Dialog {
    pub fn open(&mut self, app: Signal<AppState>) -> bool {
        // Two outstanding dialogs on the same input cannot be distinguished by
        // the renderer. Retire it rather than overwrite the first owner with B.
        if self.opened {
            self.cancel();
            crate::features::notice::show(
                app,
                "This file dialog was reopened before returning. Choose the files again.",
            );
            return false;
        }
        self.owner = capture(app).filter(Capture::current);
        // A rejected activation never opened a native dialog. Do not leave a
        // phantom outstanding picker that would reject the next valid click.
        self.opened = self.owner.is_some();
        self.opened
    }

    pub fn take(&mut self) -> Option<Capture> {
        let owner = self.owner.take()?;
        if owner.current() {
            return Some(owner);
        }
        owner.invalidate();
        None
    }

    pub fn cancel(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.invalidate();
        }
    }
}

/// A fresh DOM input/name for each attempt also correlates native responses
/// after unmount/element-ID reuse. This nonce is not a resource or authority ID.
pub(crate) const RETURN_TICKET: &str = "kanto-attachment-return-ticket";

pub(crate) fn input_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "kanto-attachment-picker-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Extract only this input's files. Native Dioxus 0.7.10 echoes `target_name`
/// in returned form values; generic `event.files()` would include other inputs.
pub(crate) fn returned_files(event: &FormEvent, name: &str) -> Option<Vec<FileData>> {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let event_target = event.downcast::<web_sys::Event>()?.target()?;
        let input = event_target.dyn_into::<web_sys::HtmlInputElement>().ok()?;
        if input.name() != name {
            return None;
        }
        let files = event.files();
        // Reset the picker, not the message editor. The same file can be chosen
        // again without disturbing composer value, IME, selection or Undo.
        input.set_value("");
        return Some(files);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let values = event.values();
        // The framework preserves our scoped hidden form field even when the
        // user cancels (when there is no file entry). Element IDs alone cannot
        // correlate a cancellation after unmount/reuse. An untagged platform
        // response fails closed; it must never consume the newest dialog.
        if !values.iter().any(|(key, value)| {
            key == RETURN_TICKET
                && matches!(value, dioxus::html::FormValue::Text(ticket) if ticket == name)
        }) {
            return None;
        }
        Some(
            values
                .into_iter()
                .filter_map(|(key, value)| {
                    if key != name {
                        return None;
                    }
                    if let dioxus::html::FormValue::File(Some(file)) = value {
                        Some(file)
                    } else {
                        None
                    }
                })
                .collect(),
        )
    }
}

#[component]
pub(super) fn DialogInput(
    app: Signal<AppState>,
    photos: bool,
    onpick: EventHandler<()>,
    onretire: EventHandler<()>,
    #[props(default)] id: Option<String>,
    #[props(default)] label: Option<String>,
) -> Element {
    // Server output and the first hydration render omit the same name. Assign
    // the native-response nonce only after the client lifecycle starts; never
    // derive authority from an SSR value or a process-local counter on reload.
    let mut name = use_signal(|| None::<String>);
    use_effect(move || {
        if name.peek().is_none() {
            name.set(Some(input_name()));
        }
    });
    let dialog = use_hook(|| Rc::new(RefCell::new(Dialog::default())));
    let clicking = dialog.clone();
    let changing = dialog.clone();
    let cancelling = dialog.clone();
    let dropped = dialog.clone();
    use_drop(move || dropped.borrow_mut().cancel());
    let change_name = name();
    let rendered = run_view::capture(app);
    let activation = rendered.clone();
    let focus = use_hook(crate::primitives::focus::current);
    let branch =
        use_hook(|| try_consume_context::<crate::primitives::focus::Branch>().unwrap_or_default());
    rsx! {
        // This is a correlation value only. The owning Form deliberately has
        // no submit operation, and no filename/value supplies backend authority.
        input { r#type: "hidden", name: RETURN_TICKET, value: name() }
        Input { class: "sr-only", r#type: "file", multiple: true, name: name(), disabled: name().is_none(), id,
            accept: photos.then_some("image/*,video/*"),
            aria_label: label.unwrap_or_else(|| (if photos { "Attach photos and videos" } else { "Attach files" }).to_owned()),
            onclick: move |event: MouseEvent| {
                // Browser default activation and the native framework's window
                // click interceptor follow this synchronous typed input handler.
                // Keyboard/assistive activation synthesizes the same click.
                if name.peek().is_none() || !activation.current() || !focus.branch_active(&branch) {
                    event.prevent_default();
                    return;
                }
                if !clicking.borrow_mut().open(app) {
                    event.prevent_default();
                    onretire.call(());
                }
            },
            onkeydown: move |event: KeyboardEvent| {
                let activating = event.key() == Key::Enter || event.key() == Key::Character(" ".into());
                if event.is_auto_repeating() && activating { event.prevent_default(); }
            },
            oncancel: move |_: dioxus::html::CancelEvent| {
                let current = cancelling.borrow().owner.as_ref().is_some_and(Capture::current);
                cancelling.borrow_mut().cancel();
                onretire.call(());
                if current { onpick.call(()); }
            },
            onchange: move |event: FormEvent| {
                let Some(change_name) = change_name.as_deref() else { return; };
                let Some(files) = returned_files(&event, change_name) else { return; };
                let owner = changing.borrow_mut().take();
                onretire.call(());
                let Some(owner) = owner else {
                    if !changing.borrow().opened && rendered.current() {
                        crate::features::notice::show(app, "Could not add that file.");
                    }
                    return;
                };
                if files.is_empty() {
                    owner.invalidate();
                } else if files.len() > super::available_uploads(&app.peek()) {
                    owner.invalidate();
                    crate::features::notice::show(
                        app,
                        "Too many files. Choose fewer or wait for uploads to finish.",
                    );
                } else {
                    for file in files { super::attach_file(app, &owner, file); }
                }
                // Never dismiss/refocus a different chat from a stale return.
                onpick.call(());
            }
        }
    }
}

#[cfg(test)]
mod tests;
