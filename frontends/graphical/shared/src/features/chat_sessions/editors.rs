//! Real native textareas, keyed by the stable draft/chat owner, not its chat ID.
use super::{state, EditorOwner};
use crate::{
    features::run_view::{self, Source},
    models::AppState,
    primitives::{
        controls::{Div, Textarea},
        focus::{self, Branch, Focus},
    },
};
use dioxus::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[cfg(any(target_arch = "wasm32", test))]
mod mentions;

/// Keep this one bank at the existing composer slot across tabs and Settings.
/// Textarea's native Value/Undo bridge remains the owner of local DOM edits.
#[component]
pub(crate) fn MessageEditors(
    app: Signal<AppState>,
    class: String,
    placeholder: String,
    #[props(default = true)] active: bool,
    #[props(default)] phone: bool,
    #[props(default)] mentions: bool,
    #[props(default)] phone_chips: bool,
    #[props(default)] oninput: EventHandler<FormEvent>,
    #[props(default)] oncommand: Option<Callback<KeyboardEvent, bool>>,
    #[props(default)] onkeydown: EventHandler<KeyboardEvent>,
    #[props(default)] onpointerdown: EventHandler<PointerEvent>,
    #[props(default)] onfocus: EventHandler<FocusEvent>,
    #[props(default)] onblur: EventHandler<FocusEvent>,
) -> Element {
    // Synchronous: an auth effect must not allow a frame of B's draft in A's DOM.
    super::prepare(app);
    let owners = app
        .read()
        .chat_sessions
        .entries
        .iter()
        .map(|entry| entry.owner)
        .collect::<Vec<_>>();
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/chat-sessions.css") }
        Div { class: if phone_chips { "chat-message-editor-bank phone-chip-bank" } else { "chat-message-editor-bank" },
            for owner in owners {
                Editor { key: "{owner}", app, owner, class: class.clone(), placeholder: placeholder.clone(), active, phone, mentions, phone_chips,
                    oninput, oncommand, onkeydown, onpointerdown, onfocus, onblur }
            }
        }
    }
}

/// Only a composition actually begun by this receiver may settle after hiding.
/// The one final input echo after compositionend is local draft data, not permission
/// to invoke send/slash/focus or mutate today's active owner.
#[derive(Default)]
struct Settlement {
    composing: Cell<bool>,
    final_echo: Cell<bool>,
}
impl Settlement {
    fn start(&self) {
        self.composing.set(true);
        self.final_echo.set(false);
    }
    fn end(&self) -> bool {
        let begun = self.composing.replace(false);
        if begun {
            self.final_echo.set(true);
        }
        begun
    }
    fn input(&self, active: bool) -> bool {
        let final_echo = self.final_echo.replace(false);
        active || self.composing.get() || final_echo
    }
}

#[component]
fn Editor(
    mut app: Signal<AppState>,
    owner: EditorOwner,
    class: String,
    placeholder: String,
    active: bool,
    phone: bool,
    mentions: bool,
    phone_chips: bool,
    oninput: EventHandler<FormEvent>,
    oncommand: Option<Callback<KeyboardEvent, bool>>,
    onkeydown: EventHandler<KeyboardEvent>,
    onpointerdown: EventHandler<PointerEvent>,
    onfocus: EventHandler<FocusEvent>,
    onblur: EventHandler<FocusEvent>,
) -> Element {
    let source = run_view::capture(app);
    let focus = use_hook(focus::current);
    let branch = use_hook(|| try_consume_context::<Branch>().unwrap_or_default());
    let settlement = use_hook(|| Rc::new(Settlement::default()));
    let retained_value = use_hook(|| Rc::new(RefCell::new(String::new())));
    let snapshot = app.read();
    let authorized = super::active_owner(&snapshot) == Some(owner);
    if let Some((value, selected)) = snapshot.chat_sessions.editor(owner, &snapshot.chat) {
        // An unacknowledged direct integer relabel is NOT a new input owner.
        // Keep A's last value instead of mirroring an unrelated global draft.
        if !selected || authorized {
            *retained_value.borrow_mut() = value;
        }
    }
    // A sent message shows in the transcript at once, so the editor shows empty
    // until the server takes it; the text comes back only if it is refused.
    let sending = super::pending_send::pending_for_owner(&snapshot, owner);
    let value = if sending {
        String::new()
    } else {
        retained_value.borrow().clone()
    };
    #[cfg(target_arch = "wasm32")]
    let draft = use_hook(|| Rc::new(RefCell::new(mentions::Draft::default())));
    #[cfg(target_arch = "wasm32")]
    let value = if mentions || phone_chips {
        draft.borrow_mut().restore(&value).to_owned()
    } else {
        value
    };
    let composing = snapshot.chat.draft_activity.composing;
    #[cfg(target_arch = "wasm32")]
    let menu = mentions::browser::use_menu(
        format!("chat-message-editor-{owner}"),
        (mentions || phone_chips) && active && authorized && !sending && !composing,
        phone_chips,
        source.clone(),
        draft.clone(),
        &snapshot,
    );
    // Older browsers ignore field-sizing. Keep recovered explicit lines visible
    // there too; the existing maximum height bounds longer drafts.
    let rows = value.split('\n').take(8).count();
    let visible = authorized;
    let enabled = active && visible;
    drop(snapshot);
    let permitted = {
        let source = source.clone();
        let focus = focus.clone();
        let branch = branch.clone();
        Rc::new(move || selected_now(&source, owner, active, &focus, &branch))
    };
    let input_permitted = permitted.clone();

    let start_permitted = permitted.clone();
    let update_permitted = permitted.clone();
    let key_permitted = permitted.clone();
    let pointer_permitted = permitted.clone();
    let focus_permitted = permitted.clone();
    let input_settlement = settlement.clone();
    let start_settlement = settlement.clone();
    let update_settlement = settlement.clone();
    let end_settlement = settlement.clone();
    let end_permitted = permitted.clone();
    // Leave default paste enabled: the browser still owns text, selection and Undo.
    #[cfg(target_arch = "wasm32")]
    let file_paste_listener = {
        let permitted = permitted.clone();
        vec![dioxus::html::onpaste(move |event: ClipboardEvent| {
            if permitted() && !sending {
                crate::features::attachments::paste_browser_files(app, &event);
            }
        })]
    };
    #[cfg(not(target_arch = "wasm32"))]
    let file_paste_listener = Vec::new();
    let id = format!("chat-message-editor-{owner}");
    #[cfg(target_arch = "wasm32")]
    let input_id = id.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let _ = phone;
    #[cfg(target_arch = "wasm32")]
    let (
        popup,
        peek,
        layer,
        controls,
        selected,
        mut menu_input,
        mut menu_paste,
        mut menu_key,
        mut menu_click,
        mut menu_keyup,
        mut menu_blur,
        menu_scroll,
    ) = (
        menu.view(permitted.clone()),
        menu.peek(permitted.clone(), app, owner),
        if mentions || phone_chips {
            menu.layer(permitted.clone())
        } else {
            rsx! {}
        },
        menu.open().then(|| menu.list.clone()),
        menu.active_row(),
        menu.clone(),
        menu.clone(),
        menu.clone(),
        menu.clone(),
        menu.clone(),
        menu.clone(),
        menu,
    );
    #[cfg(not(target_arch = "wasm32"))]
    let (popup, peek, layer, controls, selected) =
        (rsx! {}, rsx! {}, rsx! {}, None::<String>, None::<String>);
    #[cfg(target_arch = "wasm32")]
    let paste = {
        let allowed = permitted.clone();
        use_callback(move |event: web_sys::ClipboardEvent| {
            if mentions && allowed() && !composing {
                menu_paste.paste(&event);
            }
        })
    };
    #[cfg(target_arch = "wasm32")]
    let paste_listener = use_hook(|| Rc::new(RefCell::new(None)));
    #[cfg(not(target_arch = "wasm32"))]
    let _ = composing;
    rsx! {
        {popup}
        {peek}
        div { class: "chat-message-editor-owner", hidden: !visible,
            // The browser treats the presence of inert, even "false", as true.
            inert: (!enabled).then_some("true"), aria_hidden: (!enabled).to_string(),
            ..file_paste_listener,
            {layer}
            Textarea {
                spellcheck: "false",
                id, "data-message-editor-owner": owner.to_string(),
                class, placeholder, rows: rows.to_string(), aria_label: "Message Kanto Bot", value, readonly: sending,
                "data-focus-region": "true", "data-focus-main": "true", "data-focus-span": ".kanto-workbench-conversation",
                aria_controls: controls,
                aria_activedescendant: selected,
                tabindex: if enabled { "0" } else { "-1" },
                onclick: move |_| {
                    #[cfg(target_arch = "wasm32")]
                    if mentions || phone_chips {
                        menu_click.close_peek();
                        menu_click.refresh(false);
                    }
                },
                onkeyup: move |_| {
                    #[cfg(target_arch = "wasm32")]
                    if mentions { menu_keyup.refresh(false); }
                },
                onscroll: move |_| {
                    #[cfg(target_arch = "wasm32")]
                    if mentions || phone_chips { menu_scroll.scroll(); }
                },
                onmounted: move |event| {
                    #[cfg(target_arch = "wasm32")]
                    { *paste_listener.borrow_mut() = mentions::browser::PasteListener::attach(event, paste); }
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = event;
                },
                oninput: move |event: FormEvent| {
                    let current = input_permitted();
                    if !current { event.stop_propagation(); }
                    if !input_settlement.input(current) { return; }
                    let value = event.value();
                    #[cfg(target_arch = "wasm32")]
                    if phone && current && !input_settlement.composing.get() {
                        keep_end_visible(&input_id, &value);
                    }
                    #[cfg(target_arch = "wasm32")]
                    let value = if mentions || phone_chips { draft.borrow_mut().input(value) } else { value };
                    app.with_mut(|state| state::edit(state, owner, value));
                    if current {
                        #[cfg(target_arch = "wasm32")]
                        if mentions || phone_chips {
                            menu_input.close_peek();
                            menu_input.refresh(true);
                        }
                        oninput.call(event);
                    }
                },
                oncompositionstart: move |event: CompositionEvent| {
                    if !start_permitted() { event.stop_propagation(); return; }
                    start_settlement.start();
                    app.with_mut(|s| state::composition(s, owner, true));
                },
                oncompositionupdate: move |event: CompositionEvent| {
                    let current = update_permitted();
                    if !current { event.stop_propagation(); }
                    if current || update_settlement.composing.get() {
                        app.with_mut(|s| state::composition(s, owner, true));
                    }
                },
                oncompositionend: move |event: CompositionEvent| {
                    if !end_permitted() { event.stop_propagation(); }
                    if end_settlement.end() { app.with_mut(|s| state::composition(s, owner, false)); }
                },
                onkeydown: move |event: KeyboardEvent| {
                    if key_permitted() {
                        // A chord owns its next keystroke before draft history can consume it.
                        if oncommand.is_some_and(|command| command.call(event.clone())) { return; }
                        #[cfg(target_arch = "wasm32")]
                        if (mentions || phone_chips) && !composing && !event.is_composing()
                            && (menu_key.key(&event) || (mentions && menu_key.recall(&event, app, owner))) { return; }
                        onkeydown.call(event);
                    } else { event.prevent_default(); event.stop_propagation(); }
                },
                onpointerdown: move |event: PointerEvent| {
                    if pointer_permitted() { onpointerdown.call(event); }
                    else { event.prevent_default(); event.stop_propagation(); }
                },
                onfocus: move |event: FocusEvent| { if focus_permitted() { onfocus.call(event); } },
                // A delayed blur from A must not close B's newly focused IME.
                onblur: move |event: FocusEvent| {
                    #[cfg(target_arch = "wasm32")]
                    if mentions || phone_chips {
                        menu_blur.close();
                        menu_blur.blur_peek(&event);
                    }
                    if permitted() { onblur.call(event); }
                },
            }
        }
    }
}

/// A compact textarea can stop scrolling at the caret glyph, short of the
/// bottom of its line box. Finish that scroll only for edits at the end, without
/// rewriting the DOM value, moving the selection or interrupting composition.
#[cfg(target_arch = "wasm32")]
fn keep_end_visible(id: &str, value: &str) {
    use wasm_bindgen::JsCast;
    let Some(editor) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.active_element())
        .filter(|element| element.id() == id)
        .and_then(|element| element.dyn_into::<web_sys::HtmlTextAreaElement>().ok())
    else {
        return;
    };
    let height = editor.scroll_height();
    if height <= editor.client_height() {
        return;
    }
    let Some(end) = editor.selection_end().ok().flatten() else {
        return;
    };
    if editor.selection_start().ok().flatten() == Some(end)
        && end as usize == value.encode_utf16().count()
    {
        editor.set_scroll_top(height);
    }
}

fn selected_now(
    source: &Source,
    owner: EditorOwner,
    active: bool,
    focus: &Focus,
    branch: &Branch,
) -> bool {
    active
        && source.current()
        && focus.branch_active(branch)
        && !focus::modal_open()
        && source
            .app
            .try_peek()
            .is_ok_and(|state| super::active_owner(&state) == Some(owner))
}

#[cfg(test)]
mod tests;
