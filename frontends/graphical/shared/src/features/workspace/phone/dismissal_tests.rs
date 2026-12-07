use super::*;
use crate::primitives::focus;
use dioxus::core::{AttributeValue, ElementId, Mutation};
use dioxus::html::{
    geometry::{ClientPoint, ElementPoint, PagePoint, ScreenPoint},
    input_data::{MouseButton, MouseButtonSet},
    HtmlEventConverter, InteractionElementOffset, InteractionLocation, MountedData, MountedResult,
    PlatformEventData, PointerInteraction, RenderedElementBacking,
};
use std::{any::Any, collections::BTreeMap, future::Future, pin::Pin};

#[derive(Clone, Default)]
struct Capture(Rc<RefCell<Vec<String>>>);
impl PartialEq for Capture {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

fn fixture(capture: Capture) -> Element {
    focus::provide();
    let mut app = use_signal(AppState::default);
    let editor = use_signal(EditorStore::default);
    let terminal = use_signal(TerminalStore::default);
    let epoch = use_memo(|| 0);
    use_context_provider(|| Stores {
        editor,
        terminal,
        epoch,
        next_epoch: Rc::new(Cell::new(0)),
    });
    let mut navigation = use_signal(|| false);
    let scope = Scope {
        runtime_id: "runtime".into(),
        principal_id: "owner".into(),
        chat_id: 1,
        project_directory_id: None,
        owner: None,
    };
    use_web();
    let entry = use_hook(|| {
        let mut state = app.write();
        let entry = state.workspace.ensure(scope);
        entry.add(Tool::Subagents);
        entry.clone()
    });
    use_context_provider(|| capture);
    rsx! {
        Div {
            crate::components::mobile::shell::MobileTopBar {
                app, on_toggle_sidebar: move |_| navigation.set(true),
            }
            Bar { app, entry, active: true, composing: false }
            if navigation() { span { "Navigation opened" } }
        }
    }
}

#[derive(Clone)]
struct Mounted(String, Capture);
impl RenderedElementBacking for Mounted {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn set_focus(&self, enabled: bool) -> Pin<Box<dyn Future<Output = MountedResult<()>>>> {
        let this = self.clone();
        Box::pin(async move {
            if enabled {
                this.1 .0.borrow_mut().push(this.0);
            }
            Ok(())
        })
    }
}
#[derive(Clone, Copy)]
struct Input;
impl ModifiersInteraction for Input {
    fn modifiers(&self) -> Modifiers {
        Modifiers::empty()
    }
}
impl dioxus::html::HasKeyboardData for Input {
    fn key(&self) -> Key {
        Key::Escape
    }
    fn code(&self) -> Code {
        Code::Escape
    }
    fn location(&self) -> Location {
        Location::Standard
    }
    fn is_auto_repeating(&self) -> bool {
        false
    }
    fn is_composing(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
impl dioxus::html::HasFocusData for Input {
    fn as_any(&self) -> &dyn Any {
        self
    }
}
impl dioxus::html::HasMouseData for Input {
    fn as_any(&self) -> &dyn Any {
        self
    }
}
impl InteractionLocation for Input {
    fn client_coordinates(&self) -> ClientPoint {
        ClientPoint::zero()
    }
    fn screen_coordinates(&self) -> ScreenPoint {
        ScreenPoint::zero()
    }
    fn page_coordinates(&self) -> PagePoint {
        PagePoint::zero()
    }
}
impl InteractionElementOffset for Input {
    fn element_coordinates(&self) -> ElementPoint {
        ElementPoint::zero()
    }
}
impl PointerInteraction for Input {
    fn trigger_button(&self) -> Option<MouseButton> {
        Some(MouseButton::Primary)
    }
    fn held_buttons(&self) -> MouseButtonSet {
        MouseButtonSet::default()
    }
}
struct Converter;
macro_rules! converter {
    (enum Event { $(
        #[convert = $convert:ident]
        #[events = [$($events:tt)*]]
        $(#[raw = [$($raw:tt)*]])?
        $group:ident($data:ident),
    )* }) => {
        impl HtmlEventConverter for Converter {
            $(fn $convert(&self, event: &PlatformEventData) -> dioxus::html::$data {
                converter!(@data $convert, event)
            })*
        }
    };
    (@data convert_mounted_data, $event:ident) => {
        MountedData::new($event.downcast::<Mounted>().unwrap().clone())
    };
    (@data convert_keyboard_data, $event:ident) => { dioxus::html::KeyboardData::new(Input) };
    (@data convert_focus_data, $event:ident) => { dioxus::html::FocusData::new(Input) };
    (@data convert_mouse_data, $event:ident) => { dioxus::html::MouseData::new(Input) };
    (@data $convert:ident, $event:ident) => {{ let _ = $event; panic!("unexpected event: {}", stringify!($convert)) }};
}
dioxus::html::with_html_event_groups!(converter);

fn event(dom: &VirtualDom, id: ElementId, name: &str, data: impl Any) {
    dom.runtime().handle_event(
        name,
        Event::new(
            Rc::new(PlatformEventData::new(Box::new(data))) as Rc<dyn Any>,
            name != "mounted",
        ),
        id,
    );
}
fn settle(dom: &mut VirtualDom, ids: &mut BTreeMap<String, ElementId>, capture: &Capture) {
    for _ in 0..16 {
        for mutation in dom.render_immediate_to_vec().edits {
            if let Mutation::SetAttribute {
                name: "id",
                value: AttributeValue::Text(name),
                id,
                ..
            } = mutation
            {
                ids.insert(name.clone(), id);
                event(dom, id, "mounted", Mounted(name, capture.clone()));
            }
        }
    }
}

#[test]
fn escape_removes_sheet_restores_tools_focus_and_unblocks_navigation() {
    // The renderer converter is process-wide; isolate it from parallel fixtures.
    const CHILD: &str = "KANTO_PHONE_TOOLS_DISMISSAL";
    const DONE: &str = "phone tools dismissal verified";
    if std::env::var_os(CHILD).is_none() {
        let (_, module) = module_path!().split_once("::").unwrap();
        let name = stringify!(escape_removes_sheet_restores_tools_focus_and_unblocks_navigation);
        let filter = format!("{module}::{name}");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &filter, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == DONE),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let _converter = crate::install_test_event_converter(Converter);
    let capture = Capture::default();
    let mut dom = VirtualDom::new_with_props(fixture, capture.clone());
    let initial = dom.rebuild_to_vec();
    let mut ids = BTreeMap::new();
    for mutation in initial.edits {
        if let Mutation::SetAttribute {
            name: "id",
            value: AttributeValue::Text(name),
            id,
            ..
        } = mutation
        {
            ids.insert(name.clone(), id);
            event(&dom, id, "mounted", Mounted(name, capture.clone()));
        }
    }
    settle(&mut dom, &mut ids, &capture);
    let id_of = |ids: &BTreeMap<String, ElementId>, prefix: &str| {
        ids.iter()
            .find(|(name, _)| name.starts_with(prefix))
            .map(|(_, id)| *id)
            .unwrap()
    };
    let top_bar_inert = |html: &str| {
        html.split('>')
            .find(|tag| tag.contains("<header") && tag.contains("mobile-top-bar"))
            .unwrap()
            .contains("inert")
    };
    // The open tools and More: each sheet takes focus, leaves the rest of the
    // screen inert, and Escape hands focus back to the button that opened it.
    for (attempt, (trigger, sheet, label)) in [
        ("phone-tools-switch-", "phone-tools-sheet-", "Tools"),
        ("phone-tools-more-", "phone-tools-more-sheet-", "More"),
    ]
    .into_iter()
    .cycle()
    .take(4)
    .enumerate()
    {
        let button = ids
            .iter()
            .find(|(name, _)| name.starts_with(trigger) && !name.contains("sheet"))
            .map(|(_, id)| *id)
            .unwrap();
        event(&dom, button, "focus", Input);
        event(&dom, button, "click", Input);
        settle(&mut dom, &mut ids, &capture);
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("role=\"dialog\""), "{attempt}: {html}");
        assert!(html.contains(&format!("aria-label=\"{label}\"")));
        assert!(html.contains("sheet-grabber"));
        assert!(!html.contains("Cancel"));
        assert!(capture.0.borrow().last().unwrap().starts_with(sheet));
        assert!(top_bar_inert(&html));
        event(&dom, id_of(&ids, sheet), "keydown", Input);
        settle(&mut dom, &mut ids, &capture);
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("role=\"dialog\""));
        let focused = capture.0.borrow().last().unwrap().clone();
        assert!(
            focused.starts_with(trigger) && !focused.contains("sheet"),
            "{focused}"
        );
        assert!(!top_bar_inert(&html));
    }
    event(&dom, ids["mobile-navigation-trigger"], "click", Input);
    settle(&mut dom, &mut ids, &capture);
    assert!(dioxus::ssr::render(&dom).contains("Navigation opened"));
    println!("\n{DONE}");
}
