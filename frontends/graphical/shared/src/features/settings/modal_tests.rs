use super::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct State {
    open: Option<Signal<bool>>,
    input: Option<Signal<String>>,
    back: Option<crate::features::back::Back>,
    mounts: usize,
}

fn scene(state: Rc<RefCell<State>>) -> Element {
    crate::primitives::focus::provide();
    let back = crate::features::back::provide();
    use_context_provider(|| state.clone());
    let mut open = use_signal(|| true);
    use_hook(move || {
        let mut state = state.borrow_mut();
        state.open = Some(open);
        state.back = Some(back);
    });
    rsx! {
        SettingsModal { title: "Edit connection", open: open(), on_close: move |_| open.set(false),
            RetainedInput {}
        }
    }
}

#[component]
fn RetainedInput() -> Element {
    let state = use_context::<Rc<RefCell<State>>>();
    let mut input = use_signal(String::new);
    use_hook(move || {
        let mut state = state.borrow_mut();
        state.input = Some(input);
        state.mounts += 1;
    });
    rsx! { crate::primitives::controls::Input {
        aria_label: "Name", value: input(), oninput: move |event: FormEvent| input.set(event.value())
    } }
}

#[test]
fn editor_tabs_support_arrow_home_end_and_one_keyboard_stop() {
    // The event converter is shared by all VDOMs in a process.
    const CHILD: &str = "KANTO_EDITOR_TAB_EVENT_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let test = concat!(
            module_path!(),
            "::editor_tabs_support_arrow_home_end_and_one_keyboard_stop"
        );
        let (_, test) = test.split_once("::").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("running 1 test"),
            "editor tab fixture failed: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    use dioxus::core::{ElementId, Mutation};
    use dioxus::html::{
        MountedData, MountedResult, PlatformEventData, RenderedElementBacking,
        SerializedKeyboardData,
    };
    use std::{any::Any, cell::Cell, future::Future, pin::Pin};

    #[derive(Clone)]
    struct Mounted(usize, Rc<Cell<Option<usize>>>);
    impl RenderedElementBacking for Mounted {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn set_focus(&self, enabled: bool) -> Pin<Box<dyn Future<Output = MountedResult<()>>>> {
            self.1.set(enabled.then_some(self.0));
            Box::pin(async { Ok(()) })
        }
    }

    struct TabEvents;
    macro_rules! converter {
        (enum Event { $(
            #[convert = $convert:ident]
            #[events = [$($events:tt)*]]
            $(#[raw = [$($raw:tt)*]])?
            $group:ident($data:ident),
        )* }) => {
            impl dioxus::html::HtmlEventConverter for TabEvents {
                $(fn $convert(&self, event: &PlatformEventData) -> dioxus::html::$data {
                    converter!(@data $convert, event)
                })*
            }
        };
        (@data convert_mounted_data, $event:ident) => {
            MountedData::new($event.downcast::<Mounted>().unwrap().clone())
        };
        (@data convert_keyboard_data, $event:ident) => {
            KeyboardData::new($event.downcast::<SerializedKeyboardData>().unwrap().clone())
        };
        (@data $other:ident, $event:ident) => {{
            let _ = $event;
            panic!("unexpected fixture event: {}", stringify!($other))
        }};
    }
    dioxus::html::with_html_event_groups!(converter);

    fn scene() -> Element {
        let mut selected = use_signal(|| "Details".to_owned());
        rsx! {
            SettingsEditorTabs {
                labels: vec!["Details".into(), "Activity".into()],
                selected: selected(),
                onchange: move |label| selected.set(label)
            }
            "Retained editor"
        }
    }

    fn dispatch(dom: &VirtualDom, id: ElementId, name: &str, data: impl Any) {
        dom.runtime().handle_event(
            name,
            Event::new(
                Rc::new(PlatformEventData::new(Box::new(data))) as Rc<dyn Any>,
                name != "mounted",
            ),
            id,
        );
    }

    dioxus::html::set_event_converter(Box::new(TabEvents));
    let focus = Rc::new(Cell::new(None));
    let mut dom = VirtualDom::new(scene);
    let initial = dom.rebuild_to_vec();
    let ids: Vec<_> = initial
        .edits
        .iter()
        .filter_map(|edit| match edit {
            Mutation::NewEventListener { name, id } if name == "keydown" => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    for (i, &id) in ids.iter().enumerate() {
        dispatch(&dom, id, "mounted", Mounted(i, focus.clone()));
    }
    let labels = ["Details", "Activity"];
    for (index, key, expected) in [
        (0, Key::ArrowLeft, 1),
        (1, Key::Home, 0),
        (0, Key::End, 1),
        (1, Key::ArrowRight, 0),
    ] {
        dispatch(
            &dom,
            ids[index],
            "keydown",
            SerializedKeyboardData::new(
                key,
                Code::KeyJ,
                Location::Standard,
                false,
                Modifiers::empty(),
                false,
            ),
        );
        for _ in 0..16 {
            dom.render_immediate_to_vec();
        }
        assert_eq!(focus.get(), Some(expected));
        let html = dioxus::ssr::render(&dom);
        let active = html
            .split("<button")
            .find(|tag| tag.contains("aria-selected=\"true\""))
            .expect("selected tab");
        assert!(
            active.contains("tabindex=\"0\"") && active.contains(labels[expected]),
            "{html}"
        );
        assert_eq!(html.matches("tabindex=\"0\"").count(), 1);
        assert_eq!(html.matches("aria-selected=\"true\"").count(), 1);
        assert!(html.contains("Retained editor"));
    }
    assert_eq!(editor_tab_index(0, 2, &Key::Tab), None);
    assert_eq!(editor_tab_index(0, 2, &Key::Escape), None);
    assert_eq!(editor_tab_index(0, 0, &Key::Home), None);
}

#[test]
fn dialog_back_closes_without_unmounting_or_erasing_input_and_releases_back() {
    let state = Rc::new(RefCell::new(State::default()));
    let mut dom = VirtualDom::new_with_props(scene, state.clone());
    dom.rebuild_in_place();
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    let back = state.borrow().back.unwrap();
    let mut input = state.borrow().input.unwrap();
    input.set("日本語\r\n draft 👩‍💻".into());
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    assert!(crate::features::back::press(&back));
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    assert!(!state.borrow().open.unwrap()());
    assert!(!crate::features::back::press(&back));
    assert_eq!(input(), "日本語\r\n draft 👩‍💻");
    state.borrow().open.unwrap().set(true);
    for _ in 0..16 {
        dom.render_immediate_to_vec();
    }
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("role=\"dialog\""));
    assert!(html.contains("aria-modal=\"true\""));
    assert!(html.contains("aria-label=\"Close\""));
    assert_eq!(state.borrow().mounts, 1);
    assert_eq!(input(), "日本語\r\n draft 👩‍💻");
    assert!(crate::features::back::press(&back));
}
