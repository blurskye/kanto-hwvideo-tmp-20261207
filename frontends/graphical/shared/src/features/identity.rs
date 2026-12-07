//! Device identity and machine naming are separate owners, sharing one root sheet.
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Input, Section},
};
use dioxus::prelude::*;

#[cfg(target_arch = "wasm32")]
pub(crate) enum IdentityFailure {
    Request(kanto_client::connection::ClientError),
    Blocked(String),
}

#[cfg(target_arch = "wasm32")]
impl IdentityFailure {
    pub(crate) fn setup(self) -> kanto_client::connection::ClientError {
        match self {
            Self::Request(error) => error,
            Self::Blocked(_) => kanto_client::connection::ClientError::StaleContext,
        }
    }

    pub(crate) fn message(
        self,
        request_error: impl FnOnce(kanto_client::connection::ClientError) -> String,
    ) -> String {
        match self {
            Self::Request(error) => request_error(error),
            Self::Blocked(message) => message,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    Device,
    Machine,
}
/// This browser's profile, saved on the machine for the signed-in owner.
#[derive(Clone, Debug, Default, PartialEq)]
struct Device {
    name: Option<String>,
    avatar: Option<String>,
    // A successful read may mean no profile exists yet.
    loaded: bool,
    pending: bool,
    error: Option<String>,
    /// The revision a save must name; 0 before the first save.
    revision: i64,
    /// This browser's key, from browser storage.
    key: Option<String>,
}

impl Device {
    fn from_view(view: kanto_contracts::device_profile::BrowserDeviceProfile, key: String) -> Self {
        Self {
            name: Some(view.name).filter(|name| !name.trim().is_empty()),
            avatar: view.picture,
            loaded: true,
            pending: false,
            error: None,
            revision: view.revision,
            key: Some(key),
        }
    }
}
#[derive(Clone, Copy)]
struct Editors {
    owner: ScopeId,
    target: Signal<Option<Target>>,
    device: Signal<Device>,
}
pub(crate) fn provide(app: Signal<AppState>) {
    let device = use_signal(Device::default);
    let owner = dioxus::core::current_scope_id();
    use_context_provider(|| Editors {
        owner,
        target: Signal::new(None),
        device,
    });
    // Read this browser's profile after hydration, again for each sign-in.
    let signed_in = use_memo(move || {
        let state = app.read();
        (
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(move || {
        let (identity, _) = signed_in();
        let mut device = device;
        if identity.is_some() {
            read_device(app, device, owner);
        } else if *device.peek() != Device::default() {
            device.set(Device::default());
        }
    });
    // Companion presentation owner shares this existing root lifetime, not the
    // selected machine or a clipped/sidebar-transformed component lifetime.
    crate::components::shared::sidebar::provide_account();
}

pub(crate) fn device_name() -> Option<String> {
    try_consume_context::<Editors>().and_then(|editors| editors.device.read().name.clone())
}

pub(crate) fn device_avatar() -> Option<String> {
    try_consume_context::<Editors>().and_then(|editors| editors.device.read().avatar.clone())
}

/// This device's picture, else a plain laptop: never initials.
#[component]
pub(crate) fn DeviceImage(avatar: Option<String>) -> Element {
    let mut broken = use_signal(|| false);
    use_effect(use_reactive!(|avatar| {
        let _ = avatar;
        broken.set(false);
    }));
    rsx! {
        if let Some(value) = avatar.filter(|value| kanto_contracts::avatars::raster(value) && !broken()) {
            img { class: "size-full rounded-[inherit] object-cover", src: value, alt: "", draggable: "false", onerror: move |_| broken.set(true) }
        } else { crate::components::shared::icons::MatchIcon { name: "laptop" } }
    }
}

#[component]
pub(crate) fn Profile(
    target: Target,
    name: String,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    let editors = try_consume_context::<Editors>();
    let label = if target == Target::Device {
        "Edit device profile"
    } else {
        "Rename machine"
    };
    let mut sheets = editors.map(|e| e.target);
    use_effect(use_reactive!(|active| {
        if !active {
            if let Some(ref mut sheet) = sheets {
                if *sheet.peek() == Some(target) {
                    sheet.set(None);
                }
            }
        }
    }));
    // The phone's Machines page opens as the mock's: Name is a value row
    // whose sheet holds the field.
    if compact {
        use crate::features::settings::kit::{SkCard, SkRow};
        return rsx! { section { aria_label: "Machines",
            div { class: "sk-section-head", h2 { "Machines" } }
            SkCard {
                SkRow { title: "Name", icon: "monitor", value: name, disabled: !active || editors.is_none(),
                    onclick: move |_| if let Some(ref mut sheet) = sheets { sheet.set(Some(target)); } }
            }
        } };
    }
    rsx! { Section { class: "settings-machine-identity",
        Button { class: "settings-machine-profile", aria_label: label, aria_haspopup: "dialog",
            onclick: move |_| if let Some(ref mut sheet) = sheets { sheet.set(Some(target)); },
            span { class: "settings-machine-avatar", aria_hidden: "true",
                if target == Target::Machine { crate::features::settings_controls::SettingsMenuIcon { name: "server" } }
                else { DeviceImage { avatar: device_avatar() } }
                span { class: "settings-machine-edit",
                    svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                        path { d: "m16 3 5 5-12 12-6 1 1-6L16 3Zm-2 2 5 5" }
                    }
                }
            }
            span { class: "settings-machine-name", "{name}" }
        }
    } }
}
/// Opens this device's profile sheet.
fn open_device() {
    if let Some(mut editors) = try_consume_context::<Editors>() {
        editors.target.set(Some(Target::Device));
    }
}

/// Settings › General: This device, with its picture and name. It opens the
/// profile sheet.
#[component]
pub(crate) fn ThisDeviceRow() -> Element {
    use crate::features::settings::kit::{SkCard, SkRow};
    let missing = try_consume_context::<Editors>().is_none();
    rsx! {
        SkCard {
            SkRow { title: "This device", meta: device_name().unwrap_or_default(), disabled: missing,
                leading: rsx! { span { class: "sk-avatar", aria_hidden: "true", DeviceImage { avatar: device_avatar() } } },
                onclick: move |_| open_device() }
        }
    }
}

/// The phone's settings index leads with this device.
#[component]
pub(crate) fn PhoneDeviceCard() -> Element {
    let missing = try_consume_context::<Editors>().is_none();
    let name = device_name().unwrap_or_else(|| "Name this device".into());
    rsx! {
        Div { class: "phone-settings-card phone-settings-profile",
            Button { class: "phone-settings-link", aria_label: "Edit device profile", aria_haspopup: "dialog", disabled: missing,
                onclick: move |_| open_device(),
                span { class: "sk-avatar", aria_hidden: "true", DeviceImage { avatar: device_avatar() } }
                span { "{name}" }
                crate::features::settings::kit::SkIcon { name: "right", size: 16 }
            }
        }
    }
}
#[component]
pub(crate) fn Host(app: Signal<AppState>) -> Element {
    let editors = use_context::<Editors>();
    let target = (editors.target)();
    let mut previous = use_signal(|| target);
    use_effect(use_reactive!(|target| {
        if target.is_some() {
            previous.set(target);
        }
    }));
    let reduced = try_consume_context::<super::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    use_resource(use_reactive!(|target, reduced| async move {
        if target.is_none() {
            if !reduced {
                futures_timer::Delay::new(std::time::Duration::from_millis(200)).await;
            }
            previous.set(None);
        }
    }));
    rsx! {
        crate::components::shared::sidebar::ShellParityStyle {}
        crate::components::shared::sidebar::AccountHost { app }
        if let Some(kind) = target.or_else(|| previous()) {
            Editor { key: "{kind:?}", app, target: kind, active: target.is_some(), reduced }
        }
    }
}

#[derive(Clone)]
struct DeviceDraft {
    saved: Device,
    name: String,
    avatar: Option<String>,
    ticket: super::draft::Edit,
}
impl DeviceDraft {
    fn new(saved: Device) -> Self {
        Self {
            name: saved.name.clone().unwrap_or_default(),
            avatar: saved.avatar.clone(),
            saved,
            ticket: Default::default(),
        }
    }
    fn changed_name(&self) -> bool {
        self.name.trim() != self.saved.name.as_deref().unwrap_or_default().trim()
    }
    fn changed_avatar(&self) -> bool {
        self.avatar != self.saved.avatar
    }
    fn valid_edit(&self, target: Target) -> bool {
        match target {
            Target::Device => kanto_contracts::machines::parse_device_name(&self.name).is_some(),
            Target::Machine => {
                self.changed_name()
                    && kanto_contracts::configuration::valid_machine_name(&self.name)
            }
        }
    }
    fn select(&mut self, ticket: &super::draft::Edit, value: String, active: bool) -> bool {
        if !active || self.ticket != *ticket {
            return false;
        }
        if kanto_contracts::avatars::raster(&value) {
            self.avatar = Some(value);
        } else if value == "agent" {
            self.avatar = None;
        } else {
            return false;
        }
        true
    }
}

#[component]
fn Editor(mut app: Signal<AppState>, target: Target, active: bool, reduced: bool) -> Element {
    let mut editors = use_context::<Editors>();
    let layout = crate::routes::use_adaptive_layout();
    let mobile = layout() == crate::routes::AdaptiveLayout::Mobile;
    let fresh = move || {
        if target == Target::Device {
            DeviceDraft::new(editors.device.peek().clone())
        } else {
            let state = app.peek();
            let mut draft = DeviceDraft::new(Device {
                name: state
                    .configuration
                    .as_ref()
                    .and_then(|saved| saved.machine_name.clone()),
                ..Default::default()
            });
            // A failed save keeps its draft, but unchanged means the saved name.
            draft.name = state.machine_name.clone();
            draft
        }
    };
    let mut draft = use_signal(fresh);
    let mut edited = use_signal(|| false);
    let mut avatar_busy = use_signal(|| false);
    let mut avatar_epoch = use_signal(|| 0u64);
    let mut composing = use_signal(|| false);
    let mut error = use_signal(|| {
        if target == Target::Device {
            editors.device.peek().error.clone()
        } else {
            None
        }
    });
    use_effect(move || {
        let saved = editors.device.read().clone();
        if target == Target::Device
            && !edited()
            && !avatar_busy()
            && !saved.pending
            && draft.peek().saved != saved
        {
            error.set(saved.error.clone());
            draft.set(DeviceDraft::new(saved));
        }
    });
    let mut drag = use_signal(|| None::<f64>);
    let mut was_active = use_signal(|| active);
    use_effect(use_reactive!(|active| {
        if active != *was_active.peek() {
            // Reset the draft and remount only its picker, never the composer.
            // An exiting sheet may be reused by a rapid Cancel/reopen.
            draft.set(fresh());
            avatar_epoch += 1;
            avatar_busy.set(false);
            edited.set(false);
            composing.set(false);
            drag.set(None);
            error.set(if target == Target::Device {
                editors.device.peek().error.clone()
            } else {
                None
            });
        }
        was_active.set(active);
    }));
    let busy = if target == Target::Device {
        editors.device.read().pending
    } else {
        app.read().configuration_pending
    };
    let device_ready = move || target != Target::Device || draft.read().saved.loaded;
    let machine_blocked = target == Target::Machine
        && (app.read().configuration.is_none() || app.read().configuration_edit.composing);
    let label = if target == Target::Device {
        "Device name"
    } else {
        "Machine name"
    };
    let mut close = move || {
        let pending = if target == Target::Device {
            editors.device.peek().pending
        } else {
            app.peek().configuration_pending
        };
        if !pending {
            // Invalidate synchronously, before an OS dialog can return and before
            // a same-target reopen is coalesced into the next render.
            draft.set(fresh());
            avatar_epoch += 1;
            avatar_busy.set(false);
            edited.set(false);
            composing.set(false);
            drag.set(None);
            error.set(if target == Target::Device {
                editors.device.peek().error.clone()
            } else {
                None
            });
            editors.target.set(None);
        }
    };
    super::back::use_back_handler(move || {
        if !active {
            return false;
        }
        close();
        true
    });
    let selected_ticket = draft.peek().ticket.clone();
    let busy_ticket = selected_ticket.clone();
    rsx! {
        Div { class: if mobile { "identity-sheet-layer mobile-sheet" } else { "identity-sheet-layer" },
            "data-phone": mobile.to_string(), "data-open": active.to_string(), "data-reduced": reduced.to_string(),
            "data-target": if target == Target::Device { "device" } else { "machine" },
            inert: if active { None } else { Some("") }, aria_hidden: (!active).to_string(),
            Button { class: "identity-sheet-backdrop", tabindex: "-1", aria_hidden: "true", onclick: move |_| close() }
            Section { class: "identity-sheet", role: "dialog", tabindex: "-1", aria_modal: active.to_string(), aria_label: if target == Target::Device { "Edit device profile" } else { "Rename machine" },
                onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() { event.prevent_default(); event.stop_propagation(); close(); },
                onpointerup: move |event: PointerEvent| { if drag.take().is_some_and(|y| event.client_coordinates().y - y > 48.0) { close(); } },
                onpointercancel: move |_| drag.set(None),
                if mobile {
                    Div { class: "identity-sheet-grip", aria_hidden: "true", onpointerdown: move |event: PointerEvent| if event.is_primary() && !composing() { drag.set(Some(event.client_coordinates().y)); }, span {} }
                }
                if !mobile || target == Target::Machine {
                    h2 { class: "identity-dialog-title", if target == Target::Device { "Edit device profile" } else { "Rename machine" } }
                }
                if target == Target::Device {
                    Div { class: "identity-device-image", role: "group", aria_label: "Device picture",
                        super::avatars::AvatarEditor { key: "{avatar_epoch}", app, value: draft.read().avatar.clone().unwrap_or_else(|| "agent".into()),
                            icon: "laptop",
                            preview_class: if mobile { "h-[120px]! w-[120px]! text-[42px]" } else { "h-[76px]! w-[76px]! text-[28px]" },
                            disabled: busy || !active || !device_ready(),
                            on_busy: move |pending| {
                                if draft.try_peek().is_ok_and(|draft| draft.ticket == busy_ticket) { avatar_busy.set(pending); }
                            },
                            on_change: move |value| {
                                let active = *editors.target.peek() == Some(Target::Device);
                                if device_ready() && draft.write().select(&selected_ticket, value, active) { edited.set(true); }
                            }
                        }
                        p { class: "identity-image-hint", "Choose a picture with the camera button." }
                    }
                }
                label { class: "identity-name-field", span { "{label}" }
                    Input { value: draft.read().name.clone(), maxlength: 64, disabled: busy || !active || !device_ready(), aria_label: label, autocomplete: "off",
                        oninput: move |event: FormEvent| if device_ready() { edited.set(true); draft.write().name = event.value(); },
                        oncompositionstart: move |_| if device_ready() { edited.set(true); composing.set(true); },
                        oncompositionend: move |_| composing.set(false) }
                }
                if let Some(message) = error() { p { class: "identity-notice", role: "status", "{message}" } }
                Div { class: "identity-actions", role: "group", aria_label: if target == Target::Device { "Profile actions" } else { "Rename actions" },
                    Button { r#type: "button", class: "identity-cancel", disabled: busy || !active, autofocus: true,
                        onmounted: move |event| crate::primitives::focus::current().restore_element(event),
                        onclick: move |_| close(), "Cancel" }
                    Button { r#type: "button", class: "identity-save", aria_busy: busy, disabled: busy || avatar_busy() || composing() || machine_blocked || !active || !device_ready() || !draft.read().valid_edit(target),
                        onclick: move |_| {
                            let pending = if target == Target::Device { editors.device.peek().pending } else { app.peek().configuration_pending };
                            let machine_blocked = target == Target::Machine && (app.peek().configuration.is_none() || app.peek().configuration_edit.composing);
                            if pending || avatar_busy() || composing() || machine_blocked || !active || !device_ready() || !draft.peek().valid_edit(target) { return; }
                            if target == Target::Machine {
                                let submitted = draft.peek().name.clone();
                                app.write().machine_name = submitted.clone();
                                super::configuration::edited(app);
                                let receipt = super::configuration::save_machine_name(app);
                                spawn(async move {
                                    if receipt.await.is_ok() {
                                        if draft.peek().name.trim() == submitted.trim() { editors.target.set(None); }
                                    } else {
                                        let status = app.peek().configuration_status.clone();
                                        crate::features::notice::show(app, status);
                                    }
                                });
                            } else {
                                let submitted = draft.peek().clone();
                                let ticket = submitted.ticket.clone();
                                let source = crate::features::run_view::capture(app);
                                edited.set(true);
                                editors.device.write().pending = true;
                                dioxus::core::Runtime::current().spawn(editors.owner, async move {
                                    let (result, refreshed) = save_device(&source, &submitted).await;
                                    if let Some(saved) = refreshed {
                                        editors.device.set(saved);
                                    } else {
                                        editors.device.write().pending = false;
                                    }
                                    if *editors.target.peek() != Some(Target::Device)
                                        || !draft.try_peek().is_ok_and(|draft| draft.ticket == ticket)
                                    {
                                        return;
                                    }
                                    match result {
                                        Ok(()) => close(),
                                        Err(message) => crate::features::notice::show(app, message),
                                    }
                                });
                            }
                        },
                        if target == Target::Machine { if busy { "Renaming…" } else { "Rename" } }
                        else { if busy { "Saving…" } else { "Save profile" } }
                    }
                }
            }
        }
    }
}
/// This browser's key. Only the web app has one; the server render has none.
fn browser_key() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        kanto_client::device_profile::browser_device_key().ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Reads this browser's profile for the signed-in owner. A failed read keeps
/// the sheet closed to edits and says so there.
fn read_device(app: Signal<AppState>, mut device: Signal<Device>, owner: ScopeId) {
    use kanto_client::device_profile::DeviceProfileConnection;
    let Some(key) = browser_key() else {
        return;
    };
    let source = crate::features::run_view::capture(app);
    dioxus::core::Runtime::current().spawn(owner, async move {
        let result = match source.owner_endpoint() {
            Ok(endpoint) => endpoint.read_browser_device_profile(&key).await,
            Err(error) => Err(error),
        };
        if !source.authority_current() || device.try_peek().is_err() || device.peek().pending {
            return;
        }
        match result {
            Ok(view) => device.set(Device::from_view(view, key)),
            Err(_) => device.set(Device {
                error: Some("Couldn't load this device's profile.".into()),
                key: Some(key),
                ..Default::default()
            }),
        }
    });
}

async fn save_device(
    source: &crate::features::run_view::Source,
    draft: &DeviceDraft,
) -> (Result<(), String>, Option<Device>) {
    use kanto_client::{connection::ClientError, device_profile::DeviceProfileConnection};
    use kanto_contracts::device_profile::SaveBrowserDeviceProfile;
    const FAILED: &str = "Couldn't save the profile.";
    let Some(key) = draft.saved.key.clone() else {
        return (Err(FAILED.into()), None);
    };
    let Ok(endpoint) = source.owner_endpoint() else {
        return (Err(FAILED.into()), None);
    };
    let request = SaveBrowserDeviceProfile {
        device_key: key.clone(),
        expected_revision: draft.saved.revision,
        name: draft.name.trim().to_owned(),
        picture: draft.avatar.clone(),
    };
    match endpoint.save_browser_device_profile(request).await {
        Ok(view) if source.authority_current() => (Ok(()), Some(Device::from_view(view, key))),
        Ok(_) => (Err(FAILED.into()), None),
        // Saved from another tab: show what is saved now and keep this sheet's edits.
        Err(ClientError::Conflict) => match endpoint.read_browser_device_profile(&key).await {
            Ok(view) if source.authority_current() => (
                Err("This profile changed in another tab. Check it and save again.".into()),
                Some(Device::from_view(view, key)),
            ),
            _ => (Err(FAILED.into()), None),
        },
        Err(_) => (Err(FAILED.into()), None),
    }
}

#[cfg(test)]
pub(crate) fn fixture_device(app: Signal<AppState>, name: String, avatar: Option<String>) {
    use_context_provider(|| Signal::new(Device::default()));
    provide(app);
    let mut editors = use_context::<Editors>();
    use_hook(move || {
        editors.device.set(Device {
            name: Some(name),
            avatar,
            loaded: true,
            ..Default::default()
        })
    });
}

#[cfg(test)]
mod tests;
