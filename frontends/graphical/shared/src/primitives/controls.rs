//! HTML elements with Rust-owned focus metadata. Each renders the same single
//! element, with no editor substitution, value copying or input delay.
use super::focus::use_control;
use dioxus::prelude::*;

mod value;

#[cfg(not(target_arch = "wasm32"))]
fn textarea_default(attributes: &[Attribute]) -> Option<String> {
    let value = attributes.iter().find(|a| a.name == "value")?;
    let dioxus::core::AttributeValue::Text(value) = &value.value else {
        return None;
    };
    let mut escaped = String::with_capacity(value.len());
    // The parser ignores the first LF immediately after a textarea start tag.
    if value.starts_with('\n') {
        escaped.push('\n');
    }
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '\r' => escaped.push_str("&#13;"),
            ch => escaped.push(ch),
        }
    }
    Some(escaped)
}

macro_rules! forward {
    ($attributes:ident, $($handler:ident),*) => { $(
        if let Some(handler) = $handler { $attributes.push(dioxus::html::$handler(handler)); }
    )* };
}
macro_rules! element {
    (input, $attributes:ident, $children:ident) => {
        rsx! { input { ..$attributes } }
    };
    (textarea, $attributes:ident, $children:ident) => {{
        // The HTML parser takes the initial value from RCDATA. Don't emit a
        // dynamic child: its hydration markers would become editable text.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(body) = textarea_default(&$attributes) {
            let index = $attributes.partition_point(|a| a.name < "dangerous_inner_html");
            $attributes.insert(
                index,
                Attribute::new("dangerous_inner_html", body, None, false),
            );
        }
        rsx! { textarea { ..$attributes } }
    }};
    ($tag:ident, $attributes:ident, $children:ident) => {
        rsx! { $tag { ..$attributes, {$children} } }
    };
}
macro_rules! control {
    ($name:ident, $tag:ident) => {
        #[component]
        pub(crate) fn $name(
            #[props(extends = GlobalAttributes, extends = $tag)] attributes: Vec<Attribute>,
            children: Element,
            #[props(default)] autofocus: bool,
            #[props(default)] spellcheck: Option<String>,
            #[props(default)] onclick: Option<EventHandler<MouseEvent>>,
            #[props(default)] ondoubleclick: Option<EventHandler<MouseEvent>>,
            #[props(default)] onmouseenter: Option<EventHandler<MouseEvent>>,
            #[props(default)] onmousedown: Option<EventHandler<MouseEvent>>,
            #[props(default)] oninput: Option<EventHandler<FormEvent>>,
            #[props(default)] onchange: Option<EventHandler<FormEvent>>,
            #[props(default)] oncancel: Option<EventHandler<dioxus::html::CancelEvent>>,
            #[props(default)] onkeydown: Option<EventHandler<KeyboardEvent>>,
            #[props(default)] onkeyup: Option<EventHandler<KeyboardEvent>>,
            #[props(default)] onmounted: Option<EventHandler<MountedEvent>>,
            #[props(default)] onfocus: Option<EventHandler<FocusEvent>>,
            #[props(default)] onblur: Option<EventHandler<FocusEvent>>,
            #[props(default)] oncompositionstart: Option<EventHandler<CompositionEvent>>,
            #[props(default)] oncompositionupdate: Option<EventHandler<CompositionEvent>>,
            #[props(default)] oncompositionend: Option<EventHandler<CompositionEvent>>,
            #[props(default)] onresize: Option<EventHandler<ResizeEvent>>,
            #[props(default)] ontransitionend: Option<EventHandler<TransitionEvent>>,
            #[props(default)] onvisible: Option<EventHandler<VisibleEvent>>,
            #[props(default)] oncontextmenu: Option<EventHandler<MouseEvent>>,
            #[props(default)] onerror: Option<EventHandler<ImageEvent>>,
            #[props(default)] onloadedmetadata: Option<EventHandler<MediaEvent>>,
            #[props(default)] onplaying: Option<EventHandler<MediaEvent>>,
            #[props(default)] onpause: Option<EventHandler<MediaEvent>>,
            #[props(default)] onseeking: Option<EventHandler<MediaEvent>>,
            #[props(default)] onseeked: Option<EventHandler<MediaEvent>>,
            #[props(default)] onstalled: Option<EventHandler<MediaEvent>>,
            #[props(default)] onended: Option<EventHandler<MediaEvent>>,
            #[props(default)] onscroll: Option<EventHandler<ScrollEvent>>,
            #[props(default)] onwheel: Option<EventHandler<WheelEvent>>,
            #[props(default)] ondragstart: Option<EventHandler<DragEvent>>,
            #[props(default)] ondragover: Option<EventHandler<DragEvent>>,
            #[props(default)] ondragleave: Option<EventHandler<DragEvent>>,
            #[props(default)] ondragend: Option<EventHandler<DragEvent>>,
            #[props(default)] ondrop: Option<EventHandler<DragEvent>>,
            #[props(default)] onpointerdown: Option<EventHandler<PointerEvent>>,
            #[props(default)] onpointermove: Option<EventHandler<PointerEvent>>,
            #[props(default)] onpointerup: Option<EventHandler<PointerEvent>>,
            #[props(default)] onpointercancel: Option<EventHandler<PointerEvent>>,
            #[props(default)] onpointerleave: Option<EventHandler<PointerEvent>>,
            #[props(default)] ontouchstart: Option<EventHandler<TouchEvent>>,
            #[props(default)] ontouchmove: Option<EventHandler<TouchEvent>>,
            #[props(default)] ontouchend: Option<EventHandler<TouchEvent>>,
            #[props(default)] ontouchcancel: Option<EventHandler<TouchEvent>>,
            #[props(default)] onsubmit: Option<EventHandler<FormEvent>>,
        ) -> Element {
            let mut attributes = attributes;
            // All retained input renderers share the same local-echo boundary.
            // A layout render is not permission to reapply a volatile value;
            // explicit external clear/restore/normalization still writes once.
            let oninput = if matches!(stringify!($tag), "input" | "textarea") {
                // The forwarder is made once per input, not per render: a handler created in
                // the component body lives until the component drops, so typing would pile them up.
                let (state, slot, forward) = use_hook(|| {
                    let state = std::rc::Rc::new(std::cell::RefCell::new(value::Value::default()));
                    let slot = std::rc::Rc::new(std::cell::RefCell::new(None::<EventHandler<FormEvent>>));
                    let forward = EventHandler::new({
                        let (state, slot) = (state.clone(), slot.clone());
                        move |event: FormEvent| {
                            state.borrow_mut().observe(event.value());
                            let handler = *slot.borrow();
                            if let Some(handler) = handler {
                                handler.call(event);
                            }
                        }
                    });
                    (state, slot, forward)
                });
                if let Some(attribute) = attributes.iter_mut().find(|a| a.name == "value") {
                    if let dioxus::core::AttributeValue::Text(requested) = &attribute.value {
                        let (value, write) = state.borrow_mut().render(requested);
                        attribute.value = dioxus::core::AttributeValue::Text(value);
                        attribute.volatile = write;
                    }
                }
                let attached = oninput.is_some();
                *slot.borrow_mut() = oninput;
                attached.then_some(forward)
            } else { oninput };
            // SSR treats an empty string boolean as false, unlike setAttribute.
            // Keep retained-page inertness identical before and after hydration.
            for attribute in &mut attributes {
                if attribute.name == "inert" && matches!(&attribute.value, dioxus::core::AttributeValue::Text(value) if value.is_empty()) {
                    attribute.value = dioxus::core::AttributeValue::Bool(true);
                }
            }
            if autofocus {
                attributes.push(Attribute::new("autofocus", true, None, false));
            }
            let control = use_control(&attributes, stringify!($tag));
            if control.modal && !attributes.iter().any(|a| a.name == "tabindex") {
                attributes.push(Attribute::new("tabindex", "-1", None, false));
            }
            if let Some(value) = spellcheck {
                attributes.push(Attribute::new("spellcheck", value, None, false));
            }
            if control.blocked {
                attributes.retain(|a| a.name != "inert" && a.name != "aria-hidden");
                attributes.push(Attribute::new("inert", "true", None, false));
                attributes.push(Attribute::new("aria-hidden", "true", None, false));
            }
            // Only real supplied handlers become listeners/observers.
            forward!(
                attributes,
                onclick, ondoubleclick,
                onmouseenter,
                onmousedown,
                oninput,
                onchange,
                oncancel,
                onblur,
                oncompositionupdate,
                oncompositionend,
                onresize, ontransitionend, onvisible, oncontextmenu, onerror,
                onloadedmetadata, onplaying, onpause, onseeking, onseeked, onstalled, onended,
                onscroll,
                onwheel,
                ondragstart, ondragover, ondragleave, ondragend, ondrop,
                onpointerdown,
                onpointermove,
                onpointerup,
                onpointercancel, onpointerleave,
                ontouchstart,
                ontouchmove,
                ontouchend,
                ontouchcancel,
                onsubmit
            );
            let mounted = control.clone();
            let focused = control.clone();
            let composition = control.clone();
            attributes.push(dioxus::html::oncompositionstart(
                move |event: CompositionEvent| {
                    if composition.can_focus() { composition.focus.invalidate(); }
                    if let Some(handler) = oncompositionstart {
                        handler.call(event);
                    }
                },
            ));
            attributes.push(dioxus::html::onmounted(move |event: MountedEvent| {
                mounted.mount(event.clone());
                if let Some(handler) = onmounted {
                    handler.call(event);
                }
            }));
            attributes.push(dioxus::html::onfocus(move |event: FocusEvent| {
                focused.focused(event.clone());
                if let Some(handler) = onfocus { handler.call(event); }
            }));
            attributes.push(dioxus::html::onkeydown(move |event: KeyboardEvent| {
                // Composition keys belong to the OS editor/candidate window, not
                // dialog Escape handlers, menu selection, or submit shortcuts.
                if event.is_composing() {
                    return;
                }
                if let Some(handler) = onkeydown {
                    handler.call(event.clone());
                }
                control.key(&event);
            }));
            attributes.push(dioxus::html::onkeyup(move |event: KeyboardEvent| {
                if event.is_composing() {
                    return;
                }
                if let Some(handler) = onkeyup {
                    handler.call(event);
                }
            }));
            // Dioxus merges dynamic attribute spreads by sorted name. Appending
            // focus/inert metadata must not make a retained dialog lose listeners.
            attributes.sort_by(|a, b| a.name.cmp(b.name));
            element!($tag, attributes, children)
        }
    };
}
control!(Button, button);
control!(Input, input);
control!(Textarea, textarea);
control!(Select, select);
control!(Fieldset, fieldset);
control!(Summary, summary);
control!(Anchor, a);
control!(Div, div);
control!(Section, section);
control!(Main, main);
control!(Aside, aside);
control!(Header, header);
control!(Nav, nav);
control!(Form, form);
control!(Video, video);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_forwards_typed_cancel_data_and_event_metadata() {
        // Dioxus installs the renderer event converter process-wide. This
        // fixture's cancel-only converter must not replace another mounted
        // fixture's renderer while the libtest runner executes them in parallel.
        const CHILD: &str = "KANTO_CANCEL_EVENT_FIXTURE";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "primitives::controls::tests::input_forwards_typed_cancel_data_and_event_metadata", "--nocapture"])
                .env(CHILD, "1")
                .output().unwrap();
            assert!(
                output.status.success(),
                "cancel fixture failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        use std::{cell::Cell, rc::Rc};
        #[derive(Clone, Copy)]
        struct Cancelled(u8);
        impl dioxus::html::HasCancelData for Cancelled {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        struct CancelEvents;
        // The host fixture has no renderer. Supply only the real event contract
        // exercised here, without turning on Dioxus's serialization feature.
        macro_rules! converter {
            (enum Event { $(
                #[convert = $convert:ident]
                #[events = [$($events:tt)*]]
                $(#[raw = [$($raw:tt)*]])?
                $group:ident($data:ident),
            )* }) => {
                impl dioxus::html::HtmlEventConverter for CancelEvents {
                    $(fn $convert(&self, event: &dioxus::html::PlatformEventData) -> dioxus::html::$data {
                        converter!(@data $convert, event)
                    })*
                }
            };
            (@data convert_cancel_data, $event:ident) => {
                dioxus::html::CancelData::new(*$event.downcast::<Cancelled>().expect("typed cancel fixture"))
            };
            (@data $other:ident, $event:ident) => {{
                let _ = $event;
                panic!("unexpected fixture event: {}", stringify!($other))
            }};
        }
        dioxus::html::with_html_event_groups!(converter);
        let _converter = crate::install_test_event_converter(CancelEvents);
        fn fixture(calls: Rc<Cell<u8>>) -> Element {
            rsx! { Input { r#type: "file", oncancel: move |event: dioxus::html::CancelEvent| {
                calls.set(calls.get() + event.downcast::<Cancelled>().unwrap().0);
                event.prevent_default();
                event.stop_propagation();
            } } }
        }
        let calls = Rc::new(Cell::new(0));
        let mut dom = VirtualDom::new_with_props(fixture, calls.clone());
        let mutations = dom.rebuild_to_vec();
        let id = mutations
            .edits
            .iter()
            .find_map(|edit| match edit {
                dioxus::core::Mutation::NewEventListener { name, id } if name == "cancel" => {
                    Some(*id)
                }
                _ => None,
            })
            .expect("Input must register the supplied cancel listener");
        let event = Event::new(
            Rc::new(dioxus::html::PlatformEventData::new(Box::new(Cancelled(7)))),
            true,
        )
        .into_any();
        dom.runtime().handle_event("cancel", event.clone(), id);
        assert_eq!(
            calls.get(),
            7,
            "the supplied typed callback runs exactly once"
        );
        assert!(!event.default_action_enabled());
        assert!(!event.propagates());
    }

    #[test]
    fn empty_boolean_inert_is_present_in_ssr_only_when_closed() {
        fn fixture(closed: bool) -> Element {
            rsx! {Div {inert:if closed{Some("")}else{None},Button {"Retained control"}}}
        }
        for closed in [true, false] {
            let mut dom = VirtualDom::new_with_props(fixture, closed);
            dom.rebuild_in_place();
            let html = dioxus::ssr::pre_render(&dom);
            assert_eq!(html.contains(" inert"), closed, "{html}");
        }
    }
    #[test]
    fn retained_modal_state_does_not_remove_unchanged_event_listeners() {
        use std::{cell::RefCell, rc::Rc};
        fn fixture(capture: Rc<RefCell<Option<Signal<bool>>>>) -> Element {
            let open = use_signal(|| true);
            use_hook(|| *capture.borrow_mut() = Some(open));
            rsx! { Section { role: "dialog", aria_modal: open().to_string(), Button { "Retained control" } } }
        }
        let capture = Rc::new(RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(fixture, capture.clone());
        dom.rebuild_in_place();
        for _ in 0..16 {
            dom.render_immediate_to_vec();
        }
        let mut open = capture.borrow().unwrap();
        for shown in [false, true, false] {
            open.set(shown);
            for _ in 0..16 {
                let edits = dom.render_immediate_to_vec();
                assert!(
                    !edits.edits.iter().any(|edit| matches!(
                        edit,
                        dioxus::core::Mutation::RemoveEventListener { .. }
                    )),
                    "unchanged listeners were removed: {:?}",
                    edits.edits
                );
            }
        }
    }
    #[test]
    fn textarea_has_no_raw_hydration_markers_before_the_client_starts() {
        fn fixture() -> Element {
            rsx! { Textarea { placeholder: "Message...", value: "" } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::pre_render(&dom);
        let inside = html
            .split_once('>')
            .unwrap()
            .1
            .split_once("</textarea>")
            .unwrap()
            .0;
        assert_eq!(
            inside, "",
            "SSR comments become literal textarea text: {html}"
        );
        assert!(html.contains("placeholder=\"Message...\""));
    }
}
