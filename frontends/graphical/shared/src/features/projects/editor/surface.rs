use super::{
    buffer::{Buffer, BufferError, Motion, Selection},
    controller,
    input::InputSession,
    language, projection,
    store::{EditorScope, EditorStore},
};
use crate::{
    features::{appearance::Appearance, draft::Edit},
    models::AppState,
    primitives::controls::{Button, Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_contracts::projects::language::{LanguageOperation, LocateTarget};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
struct Actions {
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
    active: Rc<Cell<bool>>,
}
impl Actions {
    fn edit(&self, operation: impl FnOnce(&mut Buffer) -> Result<(), BufferError>) {
        if self.current() {
            controller::edit(self.app, self.store, &self.scope, self.index, operation);
        }
    }
    fn current(&self) -> bool {
        self.active.get()
            && self.app.try_peek().is_ok_and(|s| self.scope.current(&s))
            && self
                .store
                .try_peek()
                .is_ok_and(|s| s.accepts(&self.scope, self.index))
    }
    #[cfg(target_arch = "wasm32")]
    fn add_selection(&self) {
        if !self.current() {
            return;
        }
        let state = self.store.peek();
        let buffer = &state.documents[self.index].buffer;
        if buffer.composing() {
            return;
        }
        let Some(selection) = buffer.selections().iter().find(|s| s.anchor != s.head) else {
            return;
        };
        let range = selection.range();
        let text = buffer.slice(range.clone());
        let first = buffer.position(range.start).0 + 1;
        let (last, column) = buffer.position(range.end);
        let last = (last + usize::from(column != 0)).max(first);
        let kind = kanto_frontend_shared::conversations::chips::ChipKind::Editor {
            path: buffer.target.path.clone(),
            lines: Some((first as u32, last as u32)),
            text,
            note: String::new(),
        };
        drop(state);
        crate::features::shortcuts::selection::add(self.app, kind);
    }
    /// Asks the server about the caret, or the character the pointer named, when it is current.
    fn ask(&self, operation: impl FnOnce(usize) -> LanguageOperation) {
        if self.current() {
            let at = self.store.peek().documents[self.index].buffer.selections()[0].head;
            language::ask(self.app, self.store, &self.scope, self.index, operation(at));
        }
    }
    fn copy(&self, mut feedback: Signal<Option<String>>, cut: bool) {
        if !self.current() {
            return;
        }
        let state = self.store.peek();
        let b = &state.documents[self.index].buffer;
        if b.composing() {
            return;
        }
        let revision = b.revision();
        let selections = b.selections().to_vec();
        if selections.iter().all(|s| s.anchor == s.head) {
            drop(state);
            crate::features::notice::show(self.app, "No source text selected.");
            return;
        }
        let source = selections
            .iter()
            .map(|s| b.slice(s.range()))
            .collect::<Vec<_>>()
            .join("\n");
        drop(state);
        let Some(clipboard) = try_consume_context::<crate::platform::clipboard::Clipboard>() else {
            crate::features::notice::show(self.app, "Clipboard unavailable.");
            return;
        };
        let captured = crate::features::run_view::capture(self.app);
        let actions = self.clone();
        captured.clone().spawn(async move {
            if captured.revalidate().await.is_err() || !actions.current() {
                return;
            }
            // Existing Clipboard/DeviceExperience acquires and retains the
            // physical Permit; validation here must never replace that owner.
            let result = clipboard.write(source).await;
            if !actions.current() {
                return;
            }
            match result {
                Ok(()) => {
                    if cut {
                        actions.edit(|b| {
                            if b.selections() != selections.as_slice() {
                                return Err(BufferError::StaleRevision);
                            }
                            b.insert(revision, "")
                        });
                    }
                    feedback.set(Some("Selection copied.".into()));
                }
                Err(error) => crate::features::notice::show(actions.app, error),
            }
        });
    }
    fn key(
        &self,
        event: KeyboardEvent,
        mut finding: Signal<bool>,
        feedback: Signal<Option<String>>,
    ) {
        if !self.current() || event.is_composing() {
            return;
        }
        let composing = self.store.peek().documents[self.index].buffer.composing();
        if composing {
            return;
        }
        let modifiers = event.modifiers();
        let command = modifiers.intersects(Modifiers::CONTROL | Modifiers::META)
            && !modifiers.contains(Modifiers::ALT);
        let shift = modifiers.contains(Modifiers::SHIFT);
        if command {
            if let Key::Character(key) = event.key() {
                match key.to_ascii_lowercase().as_str() {
                    "z" => self.edit(|b| {
                        if shift {
                            b.redo(b.revision()).map(|_| ())
                        } else {
                            b.undo(b.revision()).map(|_| ())
                        }
                    }),
                    "y" => self.edit(|b| b.redo(b.revision()).map(|_| ())),
                    "a" => self.edit(|b| {
                        b.select(vec![Selection {
                            anchor: 0,
                            head: b.len(),
                        }])
                    }),
                    "s" => controller::save(self.app, self.store, self.scope.clone(), self.index),
                    "f" => finding.set(true),
                    "c" => self.copy(feedback, false),
                    "x" => self.copy(feedback, true),
                    " " => self.ask(|at| LanguageOperation::Completion { offset: at as u32 }),
                    // All other app shortcuts and native paste belong to their existing owner.
                    _ => return,
                }
                event.prevent_default();
                event.stop_propagation();
                return;
            }
        }
        if modifiers.intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT) {
            return;
        }
        // An open completion list takes the arrows, Enter/Tab and Escape.
        if self.store.peek().documents[self.index]
            .language
            .completion
            .is_some()
        {
            let handled = match event.key() {
                Key::ArrowDown => {
                    language::move_completion(self.store, &self.scope, self.index, 1);
                    true
                }
                Key::ArrowUp => {
                    language::move_completion(self.store, &self.scope, self.index, -1);
                    true
                }
                Key::Enter | Key::Tab => {
                    language::accept_completion(
                        self.app,
                        self.store,
                        &self.scope,
                        self.index,
                        None,
                    );
                    true
                }
                Key::Escape => {
                    language::close_popups(self.store, &self.scope, self.index);
                    true
                }
                _ => false,
            };
            if handled {
                event.prevent_default();
                event.stop_propagation();
                return;
            }
        }
        language::close_popups(self.store, &self.scope, self.index);
        if event.key() == Key::F12 {
            self.ask(|at| LanguageOperation::Locate {
                target: LocateTarget::Definition,
                offset: at as u32,
            });
            event.prevent_default();
            event.stop_propagation();
            return;
        }
        let motion = match event.key() {
            Key::ArrowLeft => Some(Motion::Left),
            Key::ArrowRight => Some(Motion::Right),
            Key::ArrowUp => Some(Motion::Up),
            Key::ArrowDown => Some(Motion::Down),
            Key::PageUp => Some(Motion::PageUp),
            Key::PageDown => Some(Motion::PageDown),
            Key::Home => Some(Motion::Home),
            Key::End => Some(Motion::End),
            _ => None,
        };
        if let Some(motion) = motion {
            self.edit(|b| b.move_selection(motion, shift));
        } else {
            match event.key() {
                Key::Backspace => self.edit(|b| b.delete(b.revision(), true)),
                Key::Delete => self.edit(|b| b.delete(b.revision(), false)),
                Key::Enter => self.edit(|b| {
                    let newline = if b.source().contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    };
                    b.insert(b.revision(), newline)
                }),
                Key::Tab => self.edit(|b| b.insert(b.revision(), "\t")),
                Key::Escape => {
                    self.edit(|b| b.select(vec![Selection::caret(b.selections()[0].head)]))
                }
                _ => return,
            }
        }
        event.prevent_default();
        event.stop_propagation();
    }
}

#[component]
pub(super) fn EditorSurface(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    index: usize,
    active: bool,
    exposed: bool,
) -> Element {
    #[cfg(target_arch = "wasm32")]
    let wide = crate::routes::use_wide_layout();
    #[cfg(target_arch = "wasm32")]
    let mut menu = use_signal(|| None::<(f64, f64)>);
    let mut receiver = use_signal(String::new);
    let mut input = use_signal(InputSession::default);
    let mut input_element = use_signal(|| None::<Rc<MountedData>>);
    let mut viewport = use_signal(|| None::<Rc<MountedData>>);
    let measuring = use_signal(|| false);
    let remeasure = use_signal(|| None::<(f64, f64)>);
    let painted_top = use_signal(|| None::<usize>);
    let enabled = use_hook(|| Rc::new(Cell::new(active)));
    enabled.set(active);
    let mut query = use_signal(String::new);
    let mut replacement = use_signal(String::new);
    let mut finding = use_signal(|| false);
    let mut feedback = use_signal(|| None::<String>);
    let mut drag = use_signal(|| None::<usize>);
    let mut pointer_press = use_signal(|| (Edit::default(), false));
    let mut model = use_signal(|| None::<Rc<MountedData>>);
    let pointer = use_signal(|| None::<language::Pointer>);
    let hover_serial = use_signal(|| 0_u64);
    let appearance = try_consume_context::<Appearance>();
    let code_size = appearance.map(|a| a.value().code_size).unwrap_or(12);
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    let line_height = f64::from(code_size) * 1.65;
    let snapshot = store.read();
    let Some(document) = snapshot
        .documents
        .get(index)
        .filter(|d| d.resource == scope.resource())
    else {
        return rsx! {};
    };
    let buffer = &document.buffer;
    let projection = if exposed {
        projection::project(buffer)
    } else {
        projection::Projection {
            first: 0,
            total: 0,
            lines: vec![],
        }
    };
    let language_current = document.language.scope.as_ref() == Some(&scope);
    let syntax = (exposed && language_current)
        .then(|| document.language.visible_syntax(buffer))
        .flatten()
        .cloned();
    let revision = buffer.revision();
    let syntax_range = language::projected_window(buffer, &projection);
    let language_scope = scope.clone();
    let (line, column) = buffer.position(buffer.selections()[0].head);
    #[cfg(target_arch = "wasm32")]
    let selected = wide
        && exposed
        && active
        && !buffer.composing()
        && buffer.selections().iter().any(|s| s.anchor != s.head);
    let composing = buffer.composing();
    let held = document.custody.is_some();
    let observed = exposed.then(|| document.observed.clone()).flatten();
    let pending = document.pending_save.is_some() || held;
    let inspecting = document.pending_inspect.is_some();
    let conflict = exposed && document.save_conflict;
    let dirty = exposed && buffer.dirty();
    let preedit = if exposed {
        buffer.preedit().to_owned()
    } else {
        String::new()
    };
    let left = buffer.view.left_column;
    let columns_clipped = left > 0
        || projection
            .lines
            .iter()
            .any(|row| row.leading || row.trailing);
    let total = projection.total;
    let language_shown = exposed && language_current;
    let diagnostics = if language_shown {
        document.language.diagnostics.clone()
    } else {
        Vec::new()
    };
    let syntax_error = language_shown
        .then(|| document.language.error.clone())
        .flatten();
    let notice = language_shown
        .then(|| document.language.notice.clone())
        .flatten();
    let hover = pointer().and_then(|p| {
        document
            .language
            .hover
            .as_ref()
            .filter(|h| active && language_shown && h.at == p.at)
            .map(|h| (p, h.contents.clone()))
    });
    let completion_open = language_shown && document.language.completion.is_some();
    let completion_top = (line as f64 + 1.0) * line_height;
    let completion_left = format!("calc(5ch + {}ch)", column.saturating_sub(left));
    use_effect(use_reactive(
        (
            &active,
            &language_scope,
            &revision,
            &syntax_range,
            &composing,
        ),
        move |(active, scope, revision, range, _)| {
            language::synchronize(app, store, scope, index, active, (revision, range));
        },
    ));
    let actions = Actions {
        app,
        store,
        scope,
        index,
        active: enabled.clone(),
    };
    // Settings/inertness is not discard. Keep the receiver, preedit baseline
    // and Undo mounted; old callbacks are fenced by Actions::current.
    let restore_actions = actions.clone();
    use_effect(use_reactive((&active, &code_size, &scale), move |_| {
        let view = store.read().documents[index].buffer.view.clone();
        let top = view.top_line;
        let fraction = view.top_fraction;
        let Some(element) = viewport.read().clone() else {
            return;
        };
        if !restore_actions.current() || *painted_top.peek() == Some(top) {
            return;
        }
        let actions = restore_actions.clone();
        let mut painted_top = painted_top;
        painted_top.set(Some(top));
        spawn(async move {
            if !actions.current() {
                return;
            }
            let result = element
                .scroll(
                    dioxus::html::geometry::PixelsVector2D::new(
                        0.0,
                        (top as f64 + fraction) * line_height,
                    ),
                    ScrollBehavior::Instant,
                )
                .await;
            if result.is_err() && actions.current() {
                actions.edit(|_| Err(BufferError::Platform));
            }
        });
    }));
    let scroll_actions = actions.clone();
    let resize_actions = actions.clone();
    let key_actions = actions.clone();
    let input_actions = actions.clone();
    let start_actions = actions.clone();
    let update_actions = actions.clone();
    let end_actions = actions.clone();
    let leave_actions = actions.clone();
    // Disposal fences callbacks and retires the actual language request, not
    // the retained editor's preedit/Undo. Only deliberate editor resolution may
    // cancel its composition; authority loss must not silently discard it.
    let cleanup_scope = actions.scope.clone();
    use_drop(move || {
        enabled.set(false);
        language::cancel(app, store, &cleanup_scope, index);
    });
    let first = projection.first;
    let lines: Vec<(projection::Line, usize, usize)> = projection
        .lines
        .into_iter()
        .map(|row| {
            let range = buffer.line_range(row.number);
            (row, range.start, range.end)
        })
        .collect();
    rsx! {
        Div { class: "kanto-editor-model",
            onmounted: move |event: MountedEvent| model.set(Some(event.data())),
            if finding() && exposed {
                Div { class: "kanto-editor-find",
                    Input { class: "kanto-field", aria_label: "Find literal text", value: query(), autofocus: true, disabled: !active || composing,
                        oninput: move |e: FormEvent| query.set(e.value()) }
                    Input { class: "kanto-field", aria_label: "Replacement text", value: replacement(), disabled: !active || composing,
                        oninput: move |e: FormEvent| replacement.set(e.value()) }
                    Button { r#type: "button", class: "kanto-button", disabled: !active || composing || query().is_empty(),
                        onclick: { let a = actions.clone(); move |_| a.edit(|b| {
                            let found = b.find_next(&query.peek())?;
                            feedback.set((!found).then(|| "No matches.".into())); Ok(())
                        }) }, "Next" }
                    Button { r#type: "button", class: "kanto-button", disabled: !active || composing || query().is_empty(),
                        onclick: { let a = actions.clone(); move |_| a.edit(|b| {
                            let matches = b.find(&query.peek(), 128);
                            if !matches.is_empty() { b.select(matches.into_iter().map(|r| Selection { anchor: r.start, head: r.end }).collect())?; }
                            Ok(())
                        }) }, "Select matches (up to 128)" }
                    Button { r#type: "button", class: "kanto-button", disabled: !active || composing || query().is_empty(),
                        onclick: { let a = actions.clone(); move |_| a.edit(|b| b.replace_all(b.revision(), &query.peek(), &replacement.peek()).map(|count| feedback.set(Some(format!("Replaced {count} matches."))))) }, "Replace all (max 128)" }
                    Button { r#type: "button", class: "kanto-button", onclick: move |_| finding.set(false), "Close find" }
                }
            }
            if conflict { p { class: "kanto-editor-error", role: "alert", {controller::SAVE_CONFLICT} } }
            if conflict || dirty {
                Div { class: "kanto-editor-conflict-actions",
                    if conflict {
                        Button { r#type: "button", class: "kanto-button", disabled: !active || composing || pending || inspecting,
                            onclick: { let a = actions.clone(); move |_| if a.current() { controller::inspect(a.app, a.store, a.scope.clone(), a.index); } },
                            if inspecting { "Checking…" } else { "Check disk version" }
                        }
                    }
                    if dirty {
                        Button { r#type: "button", class: "kanto-button", disabled: !active || composing || pending || inspecting,
                            onclick: { let a = actions.clone(); move |_| if a.current() { controller::request_discard(a.app, a.store, a.scope.clone(), a.index); } },
                            "Discard changes…"
                        }
                    }
                }
            }
            if let Some(file) = observed {
                details { class: "kanto-editor-inspection",
                    summary { "File on disk · your edits are unchanged" }
                    pre { "{file.content}" }
                    Button { r#type: "button", class: "kanto-button", disabled: !active || composing || pending || inspecting,
                        onclick: { let a = actions.clone(); move |_| if a.current() { controller::adopt_checkpoint(a.app, a.store, &a.scope, a.index, revision, &file); } },
                        "Keep my text on this disk version"
                    }
                    p { "This keeps your text and Undo. Save applies it; Discard changes restores this disk version." }
                }
            }
            if columns_clipped {
                Div { class: "kanto-editor-column-controls",
                    Button { r#type: "button", class: "kanto-button", aria_label: "Show earlier columns", title: "Show earlier columns", disabled: !active || composing || left == 0,
                        onclick: { let a = actions.clone(); move |_| a.edit(|b| { b.view.left_column = b.view.left_column.saturating_sub(120); Ok(()) }) },
                        crate::components::shared::icons::LineIcon { size: 14, path { d: "m15 18-6-6 6-6" } } }
                    Button { r#type: "button", class: "kanto-button", aria_label: "Show later columns", title: "Show later columns", disabled: !active || composing,
                        onclick: { let a = actions.clone(); move |_| a.edit(|b| { b.view.left_column = (b.view.left_column + 120).min(262144); Ok(()) }) },
                        crate::components::shared::icons::LineIcon { size: 14, path { d: "m9 18 6-6-6-6" } } }
                }
            }
            Div { class: "kanto-editor-viewport", style: "--editor-line-height:{line_height}px;", tabindex: "-1",
                onmounted: move |e: MountedEvent| {
                    viewport.set(Some(e.data()));
                },
                oncontextmenu: move |e: MouseEvent| {
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = e;
                    #[cfg(target_arch = "wasm32")]
                    if selected {
                        e.prevent_default();
                        let point = e.client_coordinates();
                        menu.set(Some((point.x, point.y)));
                    }
                },
                onscroll: move |_| { leave(&scroll_actions, pointer); measure(scroll_actions.clone(), viewport, measuring, remeasure, painted_top, (line_height, scale)) },
                onresize: move |_| measure(resize_actions.clone(), viewport, measuring, remeasure, painted_top, (line_height, scale)),
                onpointerdown: move |e: PointerEvent| {
                    if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                        pointer_press.set((Edit::default(), true));
                    }
                },
                // A drag that ends outside the text stops selecting here.
                onpointerup: move |_| end_press(pointer_press, drag),
                onpointercancel: move |_| end_press(pointer_press, drag),
                onpointerleave: move |_| { end_press(pointer_press, drag); leave(&leave_actions, pointer); },
                // Blank space (past a line's text, or below the last line) puts the caret at
                // the end of the line under the pointer. Focus goes to the input.
                onmousedown: { let a = actions.clone(); move |e: MouseEvent| {
                    if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                    #[cfg(target_arch = "wasm32")]
                    menu.set(None);
                    e.prevent_default();
                    let point = e.client_coordinates();
                    blank_press(a.clone(), viewport, point.y, e.modifiers(), drag, input_element, line_height, pointer_press);
                } },
                Div { class: "kanto-editor-scroll-space", style: "height:{total as f64 * line_height}px;",
                    Div { class: "kanto-editor-visible-lines", style: "top:{first as f64 * line_height}px;",
                        for (row, start, end) in lines {
                            // The line's box, past its text, puts the caret at the line's end.
                            Div { key: "{row.number}", class: "kanto-editor-line",
                                onmousedown: { let a = actions.clone(); move |e: MouseEvent| {
                                    if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                                    #[cfg(target_arch = "wasm32")]
                                    menu.set(None);
                                    e.prevent_default(); e.stop_propagation();
                                    press(&a, end, e.modifiers(), Some(drag), input_element);
                                } },
                                span { class: "kanto-editor-gutter", aria_hidden: "true",
                                    onmousedown: { let a = actions.clone(); move |e: MouseEvent| {
                                        if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                                        #[cfg(target_arch = "wasm32")]
                                        menu.set(None);
                                        e.prevent_default(); e.stop_propagation();
                                        press(&a, start, e.modifiers(), Some(drag), input_element);
                                    } },
                                    "{row.number + 1}"
                                }
                                Div { class: "kanto-editor-source-line", aria_label: "Line {row.number + 1}",
                                    if row.leading { span { class: "kanto-editor-elision", title: "More text to the left", "‹" } }
                                    {render_runs(language::decorate(row.runs, syntax.as_ref(), &diagnostics), &actions, input_element, drag, pointer, hover_serial)}
                                    if row.trailing { span { class: "kanto-editor-elision", title: "More text to the right", "›" } }
                                }
                            }
                        }
                    }
                    // One tiny native receiver enables OS keyboard/IME/paste.
                    // Its value is only preedit/new input, never source/Undo.
                    Textarea { class: "kanto-editor-input-receiver", aria_label: "Source text input", "aria-description": "Use arrow keys and Shift to select, then Copy selection in the toolbar.",
                        style: "top:{line as f64 * line_height}px;left:calc(5ch + {column.saturating_sub(left)}ch);",
                        value: receiver(), rows: "1", spellcheck: "false", autocomplete: "off", disabled: !active || held,
                        onmounted: move |e: MountedEvent| input_element.set(Some(e.data())),
                        onmousedown: move |e: MouseEvent| e.stop_propagation(),
                        onblur: move |_| { input.write().forget(); receiver.set(String::new()); },
                        onkeydown: move |e: KeyboardEvent| key_actions.key(e, finding, feedback),
                        oninput: move |e: FormEvent| {
                            let value = e.value();
                            input_actions.edit(|b| {
                                receiver.set(value.clone());
                                input.write().input(b, value)
                            });
                        },
                        oncompositionstart: move |_| start_actions.edit(|b| { input.write().start(b); Ok(()) }),
                        oncompositionupdate: move |e: CompositionEvent| update_actions.edit(|b| { b.update_composition(e.data().data()); Ok(()) }),
                        oncompositionend: move |e: CompositionEvent| end_actions.edit(|b| {
                            let result = input.write().end(b, e.data().data());
                            receiver.set(input.peek().acknowledged().to_owned());
                            result
                        }),
                    }
                    {
                    #[cfg(target_arch = "wasm32")]
                    let actions_view = rsx! { if selected {
                        {
                            let add = actions.clone();
                            // The editor owns its selection; its hidden input only receives keys.
                            let top = ((line as f64 + 1.5) * line_height).min((total as f64 - 1.0) * line_height).max(0.0);
                            rsx! {
                                crate::features::shortcuts::selection::SelectionPill {
                                    class: "editor-selection-action",
                                    style: format!("top:{top}px;right:20px"),
                                    onclick: move |_| { menu.set(None); add.add_selection(); }
                                }
                            }
                        }
                        if let Some((x, y)) = menu() {
                            {
                                let add = actions.clone();
                                rsx! {
                                    button { class: "editor-selection-menu", r#type: "button",
                                        style: "left:min({x}px,calc(100vw - 180px));top:min({y}px,calc(100dvh - 32px));",
                                        onmounted: move |event| {
                                            let field = event.data();
                                            spawn(async move { let _ = field.set_focus(true).await; });
                                        },
                                        onblur: move |_| menu.set(None),
                                        onkeydown: move |event: KeyboardEvent| {
                                            if event.key() == Key::Escape {
                                                event.prevent_default(); event.stop_propagation();
                                                menu.set(None);
                                                if let Some(input) = input_element.peek().clone() {
                                                    spawn(async move { let _ = input.set_focus(true).await; });
                                                }
                                            }
                                        },
                                        onmousedown: move |event: MouseEvent| { event.prevent_default(); event.stop_propagation(); },
                                        onclick: move |_| { menu.set(None); add.add_selection(); },
                                        "Add to chat"
                                    }
                                }
                            }
                        }
                    }
                    };
                    #[cfg(not(target_arch = "wasm32"))]
                    let actions_view = VNode::empty();
                    actions_view
                    }
                    if completion_open {
                        language::CompletionList { app, store, scope: actions.scope.clone(), index, top: completion_top, left: completion_left.clone() }
                    }
                }
            }
            if held { p { class: "kanto-editor-feedback", role: "status", "The save result is unknown; your edits were kept." } }
            if composing && exposed { p { class: "kanto-editor-preedit", role: "status", "{preedit}" } }
            if let Some(error) = syntax_error { p { class: "kanto-editor-feedback", role: "status", "{error}" } }
            if let Some(message) = feedback().filter(|_| exposed).or(notice) { p { class: "kanto-editor-feedback", role: "status", "{message}" } }
            if let Some((position, contents)) = hover {
                language::HoverPopup { key: "{position.at}", x: position.x, y: position.y, model, contents }
            }
        }
    }
}

fn focus(actions: Actions, element: Signal<Option<Rc<MountedData>>>) {
    if let Some(element) = element.peek().clone() {
        spawn(async move {
            if actions.current() && element.set_focus(true).await.is_err() {
                actions.edit(|_| Err(BufferError::Platform));
            }
        });
    }
}
fn measure(
    actions: Actions,
    viewport: Signal<Option<Rc<MountedData>>>,
    mut measuring: Signal<bool>,
    mut remeasure: Signal<Option<(f64, f64)>>,
    mut painted_top: Signal<Option<usize>>,
    metrics: (f64, f64),
) {
    if !actions.current() {
        return;
    }
    if *measuring.peek() {
        remeasure.set(Some(metrics));
        return;
    }
    let Some(element) = viewport.peek().clone() else {
        return;
    };
    measuring.set(true);
    spawn(async move {
        let (mut line_height, mut scale) = metrics;
        loop {
            let result = async {
                Ok::<_, dioxus::html::MountedError>((
                    element.get_client_rect().await?,
                    element.get_scroll_offset().await?,
                ))
            }
            .await;
            let next = remeasure.write().take();
            if !actions.current() {
                break;
            }
            if let Ok((rect, offset)) = result {
                painted_top.set(Some((offset.y / line_height).floor() as usize));
                actions.edit(|b| {
                    b.view.visible_lines = ((rect.size.height / scale / line_height).ceil()
                        as usize)
                        .clamp(1, projection::MAX_VISIBLE_LINES);
                    b.view.top_line =
                        ((offset.y / line_height).floor() as usize).min(b.line_count() - 1);
                    b.view.top_fraction = (offset.y / line_height).fract().clamp(0.0, 1.0);
                    Ok(())
                });
            }
            let Some(metrics) = next else { break };
            (line_height, scale) = metrics;
        }
        measuring.set(false);
    });
}

fn end_press(mut pointer_press: Signal<(Edit, bool)>, mut drag: Signal<Option<usize>>) {
    pointer_press.write().1 = false;
    drag.set(None);
}

/// A press places the caret at `head`. Shift extends from the selection's anchor,
/// Alt adds a cursor, and a drag from here selects. Focus always goes to the input.
fn press(
    actions: &Actions,
    head: usize,
    modifiers: Modifiers,
    drag: Option<Signal<Option<usize>>>,
    input: Signal<Option<Rc<MountedData>>>,
) {
    language::close_popups(actions.store, &actions.scope, actions.index);
    let mut anchor_set = None;
    actions.edit(|b| {
        let mut selections = if modifiers.contains(Modifiers::ALT) {
            b.selections().to_vec()
        } else {
            vec![]
        };
        let anchor = if modifiers.contains(Modifiers::SHIFT) {
            b.selections()[0].anchor
        } else {
            head
        };
        anchor_set = Some(anchor);
        selections.push(Selection { anchor, head });
        b.select(selections)?;
        b.reveal_primary();
        Ok(())
    });
    if let Some(mut drag) = drag {
        drag.set(anchor_set);
    }
    focus(actions.clone(), input);
}

/// A press on the viewport but off any line's text, such as right of a short line or below
/// the last line. The line comes from the scroll position, and the caret goes to its end.
fn blank_press(
    actions: Actions,
    viewport: Signal<Option<Rc<MountedData>>>,
    pointer_y: f64,
    modifiers: Modifiers,
    drag: Signal<Option<usize>>,
    input: Signal<Option<Rc<MountedData>>>,
    line_height: f64,
    pointer_press: Signal<(Edit, bool)>,
) {
    let Some(element) = viewport.peek().clone() else {
        return;
    };
    // Touch browsers may synthesize mousedown after pointerup. The tap
    // still places the caret; only a press that remains held can drag.
    let (press_edit, _) = pointer_press.peek().clone();
    spawn(async move {
        let measured = async {
            Ok::<_, dioxus::html::MountedError>((
                element.get_scroll_offset().await?,
                element.get_client_rect().await?,
            ))
        }
        .await;
        let Ok((offset, rect)) = measured else {
            return;
        };
        let (latest, held) = pointer_press.peek().clone();
        if latest != press_edit || !actions.current() {
            return;
        }
        let line = ((pointer_y - rect.origin.y + offset.y) / line_height).max(0.0) as usize;
        let head = line_end(&actions.store.peek().documents[actions.index].buffer, line);
        press(&actions, head, modifiers, held.then_some(drag), input);
    });
}

/// The byte at the end of `line`. A line past the last one means the end of the file.
fn line_end(buffer: &Buffer, line: usize) -> usize {
    if line < buffer.line_count() {
        buffer.line_range(line).end
    } else {
        buffer.len()
    }
}

/// How long the pointer rests on a character before the server is asked what it is.
const HOVER_REST: std::time::Duration = std::time::Duration::from_millis(450);

/// The pointer moved onto the character at `at`. Its hover is asked for once the pointer rests
/// there. Moving on hides the current hover at once.
fn hover_move(
    actions: &Actions,
    at: usize,
    point: (f64, f64),
    drag: Signal<Option<usize>>,
    mut pointer: Signal<Option<language::Pointer>>,
    mut serial: Signal<u64>,
) {
    if drag.peek().is_some() || pointer.peek().is_some_and(|p| p.at == at) {
        return;
    }
    pointer.set(Some(language::Pointer {
        at,
        x: point.0,
        y: point.1,
    }));
    let next = serial.peek().wrapping_add(1);
    serial.set(next);
    language::clear_hover(actions.store, &actions.scope, actions.index);
    let actions = actions.clone();
    spawn(async move {
        futures_timer::Delay::new(HOVER_REST).await;
        if *serial.peek() == next && pointer.peek().is_some_and(|p| p.at == at) && actions.current()
        {
            language::ask(
                actions.app,
                actions.store,
                &actions.scope,
                actions.index,
                LanguageOperation::Hover { offset: at as u32 },
            );
        }
    });
}

/// The pointer left the text, or the text scrolled: the popups no longer name what is under it.
fn leave(actions: &Actions, mut pointer: Signal<Option<language::Pointer>>) {
    pointer.set(None);
    language::close_popups(actions.store, &actions.scope, actions.index);
}

fn render_runs(
    runs: Vec<language::StyledRun>,
    actions: &Actions,
    input_element: Signal<Option<Rc<MountedData>>>,
    drag: Signal<Option<usize>>,
    mut pointer: Signal<Option<language::Pointer>>,
    serial: Signal<u64>,
) -> Element {
    let mut glyphs = Vec::new();
    for styled in runs {
        let run = styled.run;
        let severity = styled.severity.unwrap_or("");
        if run.text.is_empty() {
            glyphs.push((
                run.start,
                String::new(),
                run.selected,
                run.caret,
                styled.token,
                severity,
            ));
        }
        for (offset, character) in run.text.char_indices() {
            glyphs.push((
                run.start + offset,
                character.to_string(),
                run.selected,
                run.caret && offset == 0,
                styled.token,
                severity,
            ));
        }
    }
    rsx! {
        for (byte, text, selected, caret, token, severity) in glyphs {
            span { key: "{byte}", class: "kanto-editor-glyph", "data-token": token, "data-severity": severity, "data-selected": selected.to_string(), "data-caret": caret.to_string(),
                onmousedown: { let actions = actions.clone(); move |e: MouseEvent| {
                    if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                    e.prevent_default(); e.stop_propagation();
                    press(&actions, byte, e.modifiers(), Some(drag), input_element);
                } },
                // A drag that moves over text extends the selection from the press point.
                onmouseenter: { let actions = actions.clone(); move |_| {
                    if let Some(anchor) = drag() {
                        actions.edit(|b| b.select(vec![Selection { anchor, head: byte }]));
                    }
                } },
                onmousemove: { let actions = actions.clone(); move |e: MouseEvent| {
                    let point = e.client_coordinates();
                    hover_move(&actions, byte, (point.x, point.y), drag, pointer, serial);
                } },
                onmouseleave: { let actions = actions.clone(); move |_| {
                    if pointer.peek().is_some_and(|p| p.at == byte) {
                        pointer.set(None);
                        language::clear_hover(actions.store, &actions.scope, actions.index);
                    }
                } },
                "{text}"
            }
        }
    }
}
