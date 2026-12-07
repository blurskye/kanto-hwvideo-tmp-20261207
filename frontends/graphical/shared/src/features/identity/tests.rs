use super::*;
#[test]
fn device_names_are_not_machine_or_account_identity() {
    assert_eq!(
        kanto_contracts::machines::parse_device_name("\nMy phone "),
        Some("My phone")
    );
    assert!(kanto_contracts::machines::parse_device_name("My\nphone").is_none());
}
fn fixture() -> Element {
    let app = use_signal(AppState::default);
    use_context_provider(|| Signal::new(Device::default()));
    provide(app);
    rsx! { ThisDeviceRow {} Editor { app, target: Target::Device, active: true, reduced: false } }
}
#[test]
fn saved_profile_updates_machine_dialog_and_settings_without_rebinding_the_principal() {
    use crate::components::shared::sidebar::{OpenMachineDialog, CAN_RENDER_MACHINE_DIALOG};

    type Output = std::rc::Rc<std::cell::RefCell<Option<(Signal<AppState>, Signal<Device>)>>>;
    fn view(output: Output) -> Element {
        let app = use_signal(|| {
            let mut app = AppState::default();
            app.auth.username = Some("account-id-not-a-label".into());
            app
        });
        use_context_provider(|| app);
        use_context_provider(|| Signal::new(Device::default()));
        provide(app);
        let mut device = use_context::<Editors>().device;
        use_hook(move || {
            device.write().name = Some("My computer".into());
            device.write().avatar = Some(crate::platform::avatar::svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><rect width="128" height="128" fill="red"/></svg>"#).unwrap());
            *output.borrow_mut() = Some((app, device));
        });
        rsx! {
            ThisDeviceRow {}
            OpenMachineDialog { app }
        }
    }
    let output = Output::default();
    let mut dom = VirtualDom::new_with_props(view, output.clone());
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("sk-row-meta\">My computer"), "{html}");
    if CAN_RENDER_MACHINE_DIALOG {
        assert!(html.contains("aria-label=\"Choose a machine\""));
        assert!(html.contains("title=\"My computer\">My computer"));
    }
    let (app, mut device) = output.borrow().unwrap();
    let image = device.peek().avatar.clone().unwrap();
    assert_eq!(
        html.matches(&format!("src=\"{image}\"")).count(),
        if CAN_RENDER_MACHINE_DIALOG { 2 } else { 1 },
        "every open profile surface uses the same saved avatar"
    );
    device.write().name = Some("猫 手机".into());
    device.write().avatar = None;
    dom.render_immediate_to_vec();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("sk-row-meta\">猫 手机"));
    if CAN_RENDER_MACHINE_DIALOG {
        assert!(html.contains("title=\"猫 手机\">猫 手机"));
    }
    assert!(!html.contains("account-id-not-a-label"));
    assert!(!html.contains(&format!("src=\"{image}\"")));
    // Without a picture the device shows a laptop, never initials.
    assert!(!html.contains("猫手"));
    assert!(html.contains("M20.054 15.987H3.946"), "{html}");
    assert_eq!(
        app.peek().auth.username.as_deref(),
        Some("account-id-not-a-label")
    );
}

#[test]
fn cancel_reopen_and_stale_selection_never_mutate_the_saved_device() {
    let saved = Device {
        name: Some("My phone".into()),
        ..Default::default()
    };
    let mut draft = DeviceDraft::new(saved.clone());
    let old_ticket = draft.ticket.clone();
    let image = crate::platform::avatar::svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#).unwrap();
    draft.name = "Unsaved rename".into();
    assert!(draft.select(&old_ticket, image.clone(), true));
    assert!(draft.changed_name());
    assert!(draft.changed_avatar());
    assert_eq!(saved.name.as_deref(), Some("My phone"));
    assert_eq!(saved.avatar, None);
    // Cancel/Back/Escape all use this same replacement, including fast reopen.
    draft = DeviceDraft::new(saved.clone());
    assert!(!draft.select(&old_ticket, image.clone(), true));
    let reopened = draft.ticket.clone();
    assert!(!draft.select(&reopened, image.clone(), false));
    assert!(!draft.changed_name());
    assert!(!draft.changed_avatar());
    assert!(draft.select(&reopened, image, true));
    assert!(draft.select(&reopened, "agent".into(), true));
    assert!(!draft.changed_avatar());
    assert!(!draft.select(&reopened, "https://invalid/avatar.svg".into(), true));
    assert_eq!(draft.saved, saved);
}

#[test]
fn device_preview_rejects_non_raster_sources_and_shows_a_laptop() {
    fn fixture(value: Option<String>) -> Element {
        rsx! { DeviceImage { avatar: value } }
    }
    for value in [
        None,
        Some("https://invalid/photo.png".into()),
        Some("data:image/svg+xml;base64,PHN2Zy8+".into()),
    ] {
        let mut dom = VirtualDom::new_with_props(fixture, value);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(
            html.contains("M20.054 15.987H3.946"),
            "a laptop, not initials: {html}"
        );
        assert!(!html.contains("<img"));
    }
}

#[test]
fn profile_uses_a_dialog_not_an_expanding_machine_editor() {
    let mut dom = VirtualDom::new(fixture);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("identity-sheet"));
    assert!(html.contains("role=\"dialog\""));
    assert!(html.contains("Device name"));
    assert!(html.contains("Save profile"));
    assert!(html.contains("Cancel"));
    assert!(!html.contains("Selected machine"));
    assert!(!html.contains("settings-identity-editor"));
}

#[derive(Clone)]
struct EditorFixture {
    target: Target,
    phone: bool,
    name: String,
    pending: bool,
    loaded: bool,
    composing: bool,
    active: bool,
    avatar: Option<String>,
}
impl Default for EditorFixture {
    fn default() -> Self {
        Self {
            target: Target::Machine,
            phone: false,
            name: "Remote workstation".into(),
            pending: false,
            loaded: true,
            composing: false,
            active: true,
            avatar: None,
        }
    }
}
fn editor_fixture(fixture: EditorFixture) -> Element {
    let EditorFixture {
        target,
        phone,
        name,
        pending,
        loaded,
        composing,
        active,
        avatar,
    } = fixture;
    use_context_provider(|| {
        crate::Viewport(
            Signal::new(if phone {
                (390.0, 844.0)
            } else {
                (1200.0, 800.0)
            })
            .into(),
        )
    });
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.machine_name = name;
        state.configuration_pending = pending;
        state.configuration_edit.composing = composing;
        state.configuration = loaded.then(|| kanto_contracts::configuration::Configuration {
            revision: 3,
            machine_name: Some("Remote workstation".into()),
            ..Default::default()
        });
        state
    });
    fixture_device(app, "Native device".into(), avatar);
    let mut editors = use_context::<Editors>();
    use_hook(move || {
        if active {
            editors.target.set(Some(target));
        }
    });
    rsx! { Editor { app, target, active, reduced: true } }
}
fn editor_html(fixture: EditorFixture) -> String {
    let mut dom = VirtualDom::new_with_props(editor_fixture, fixture);
    dom.rebuild_in_place();
    dioxus::ssr::render(&dom)
}
fn button_tag<'a>(html: &'a str, class: &str) -> &'a str {
    html.split("<button")
        .filter_map(|element| element.split_once('>').map(|(tag, _)| tag))
        .find(|tag| tag.contains(&format!("class=\"{class}\"")))
        .unwrap()
}

#[test]
fn machine_rename_is_a_name_form_with_safe_cancel_and_no_profile_photo() {
    let html = editor_html(EditorFixture::default());
    assert!(html.contains("data-phone=\"false\""));
    assert!(html.contains("data-target=\"machine\""));
    assert!(html.contains("role=\"dialog\""));
    assert!(html.contains("aria-modal=\"true\""));
    assert!(html.contains("aria-label=\"Rename machine\""));
    assert!(html.contains("aria-label=\"Machine name\""));
    assert!(html.contains("identity-dialog-title"));
    assert!(html.contains("identity-actions") && html.contains("Rename actions"));
    let submit = html
        .split("class=\"identity-save\"")
        .nth(1)
        .unwrap()
        .split("</button>")
        .next()
        .unwrap();
    assert!(submit.contains("Rename"));
    assert!(html.find("identity-cancel").unwrap() < html.find("identity-save").unwrap());
    assert!(button_tag(&html, "identity-cancel").contains("autofocus"));
    assert!(!button_tag(&html, "identity-cancel").contains("disabled"));
    assert!(button_tag(&html, "identity-save").contains("disabled"));
    for misleading in [
        "Save profile",
        "Change avatar",
        "avatar-editor",
        "identity-sheet-avatar",
        "<img",
        "type=\"file\"",
        "photo",
        "Native device",
    ] {
        assert!(!html.contains(misleading), "{misleading}: {html}");
    }
}

#[test]
fn rename_remains_disabled_for_unchanged_pending_composition_invalid_or_inactive_forms() {
    for (fixture, disabled) in [
        (EditorFixture::default(), true),
        (
            EditorFixture {
                name: "Remote workstation ".into(),
                ..Default::default()
            },
            true,
        ),
        (
            EditorFixture {
                name: "猫 工作站".into(),
                ..Default::default()
            },
            false,
        ),
        (
            EditorFixture {
                name: "Renamed".into(),
                pending: true,
                ..Default::default()
            },
            true,
        ),
        (
            EditorFixture {
                name: "Renamed".into(),
                composing: true,
                ..Default::default()
            },
            true,
        ),
        (
            EditorFixture {
                name: "Renamed".into(),
                loaded: false,
                ..Default::default()
            },
            true,
        ),
        (
            EditorFixture {
                name: "Renamed".into(),
                active: false,
                ..Default::default()
            },
            true,
        ),
        (
            EditorFixture {
                name: "\r\ninvalid".into(),
                ..Default::default()
            },
            true,
        ),
    ] {
        let html = editor_html(fixture);
        assert_eq!(
            button_tag(&html, "identity-save").contains("disabled"),
            disabled,
            "{html}"
        );
    }
}

#[test]
fn native_device_editor_retains_real_image_picker_camera_and_local_only_copy() {
    let image = crate::platform::avatar::svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#).unwrap();
    for phone in [false, true] {
        let html = editor_html(EditorFixture {
            target: Target::Device,
            phone,
            avatar: Some(image.clone()),
            ..Default::default()
        });
        assert!(html.contains("data-target=\"device\""));
        assert!(html.contains(&format!("data-phone=\"{phone}\"")));
        assert!(html.contains("Device picture"));
        assert!(html.contains("Change avatar"));
        assert!(html.contains("avatar-camera"));
        assert!(html.contains(&format!("src=\"{image}\"")));
        assert!(html.contains("Remove avatar"));
        assert!(html.contains("Choose a picture with the camera button."));
        assert!(html.contains("Save profile"));
        assert!(html.contains("Profile actions"));
        assert!(html.contains("Device name"));
        assert!(!html.contains("Rename machine"));
        assert!(!html.contains("Remote workstation"));
        assert!(html.contains("accept=\"image/*,.svg\""));
        assert!(button_tag(&html, "identity-cancel").contains("autofocus"));
    }
}

#[test]
fn unchanged_device_name_does_not_block_image_only_edits_but_rename_requires_a_change() {
    let mut draft = DeviceDraft::new(Device {
        name: Some("Native device".into()),
        ..Default::default()
    });
    assert!(draft.valid_edit(Target::Device));
    assert!(!draft.valid_edit(Target::Machine));
    draft.name = " Native device ".into();
    assert!(!draft.valid_edit(Target::Machine));
    draft.name = "猫 手机".into();
    assert!(draft.valid_edit(Target::Machine));
    for name in [" ", "bad\r\nname", "bad\u{0}name"] {
        draft.name = name.into();
        assert!(!draft.valid_edit(Target::Machine));
        assert!(!draft.valid_edit(Target::Device));
    }
    draft.name = "猫".repeat(65);
    assert!(!draft.valid_edit(Target::Machine));
}

#[test]
fn identity_css_keeps_desktop_compact_and_phone_actions_touch_sized() {
    // Source/layout contract checks; not computed CSS or native acceptance.
    let desktop = include_str!("../../../assets/shell-parity.css");
    assert!(desktop.contains("width: min(440px, calc(100% - 24px));"));
    assert!(desktop.contains("padding: 16px;"));
    assert!(desktop.contains(".identity-sheet-layer[data-phone=\"false\"] .identity-actions { flex-direction: row; justify-content: flex-end; gap: 8px; }"));
    assert!(desktop.contains(".identity-name-field input { height: 34px; min-height: 34px;"));
    let base = include_str!("../../../input.css");
    assert!(base.contains(".identity-actions { display:flex; flex-direction:column-reverse;"));
    assert!(base.contains(".identity-save { min-height:48px;"));
    assert!(base.contains(".identity-cancel { min-height:44px;"));
    assert!(base.contains("background:var(--kanto-scrim); opacity:.5;"));
}

#[test]
fn a_read_profile_names_this_browser_and_keeps_the_revision_to_save_with() {
    use kanto_contracts::device_profile::BrowserDeviceProfile;
    let unsaved = Device::from_view(BrowserDeviceProfile::default(), "a".repeat(32));
    assert!(unsaved.loaded && unsaved.name.is_none() && unsaved.avatar.is_none());
    assert_eq!(
        (unsaved.revision, unsaved.key.as_deref()),
        (0, Some("a".repeat(32).as_str()))
    );
    let saved = Device::from_view(
        BrowserDeviceProfile {
            revision: 4,
            name: "Work laptop".into(),
            picture: None,
        },
        "b".repeat(32),
    );
    assert_eq!(saved.name.as_deref(), Some("Work laptop"));
    assert_eq!(saved.revision, 4);
    // The sheet starts from what is saved.
    let draft = DeviceDraft::new(saved);
    assert_eq!(draft.name, "Work laptop");
    assert!(draft.valid_edit(Target::Device));
}

#[test]
fn general_and_the_phone_index_lead_with_this_device() {
    fn scene() -> Element {
        let app = use_signal(AppState::default);
        use_context_provider(|| Signal::new(Device::default()));
        provide(app);
        rsx! { ThisDeviceRow {} PhoneDeviceCard {} }
    }
    let mut dom = VirtualDom::new(scene);
    dom.rebuild_in_place();
    let html = dioxus::ssr::render(&dom);
    assert!(html.contains("This device"), "{html}");
    assert!(html.contains("aria-label=\"Edit device profile\""));
    assert!(html.contains("Name this device"));
    assert!(
        html.contains("M20.054 15.987H3.946"),
        "a laptop until a picture is saved: {html}"
    );
}
