//! App › General on both layouts: the device, startup and a few app-wide switches.
use crate::{
    features::device_preferences::{
        Change, DeviceConsumers, DeviceExperience, DeviceSetting, StartupChoices,
    },
    models::AppState,
    primitives::controls::{Button, Input, Section},
};
use dioxus::prelude::*;
use kanto_contracts::device_preferences::{GeneralPreferences, StartupMachine};
use kanto_contracts::runs::access::AccessScope;

const ACCESS: [AccessScope; 4] = [
    AccessScope::ReadOnly,
    AccessScope::WorkspaceWrite,
    AccessScope::AutoReview,
    AccessScope::FullAccess,
];
const ACCESS_LABELS: [&str; 4] = ["Read only", "Workspace write", "Auto-review", "Full access"];

#[component]
pub(super) fn GeneralProfilePanel(
    app: Signal<AppState>,
    active: bool,
    #[props(default)] compact: bool,
) -> Element {
    if compact {
        rsx! { PhoneGeneralProfilePanel { app, active } }
    } else {
        rsx! { DesktopGeneralProfilePanel { app, active } }
    }
}

/// Edits one of the app-wide choices through its owner.
fn change_general(
    owner: Option<super::general_preferences::GeneralPreferences>,
    edit: &dyn Fn(&mut super::general_preferences::Choices),
) {
    if let Some(owner) = owner {
        let mut next = *owner.value.peek();
        edit(&mut next);
        owner.change(next);
    }
}

/// Leaves Settings for the chat and opens setup over it.
fn run_setup_again(app: Signal<AppState>) {
    navigator().push(crate::routes::AppRoute::Chat {});
    crate::features::setup::again(app);
}

/// Phone › General: the app, its machines, startup, chat, sounds and confirmations.
#[component]
fn PhoneGeneralProfilePanel(app: Signal<AppState>, active: bool) -> Element {
    use super::general_preferences::{GeneralPreferences, OpenWith};
    use super::kit::{SkRow, SkSeg};
    use crate::components::shared::dropdown::{Dropdown, DropdownOption};
    const OPEN_WITH: [OpenWith; 3] = [OpenWith::LastChat, OpenWith::NewChat, OpenWith::Dashboard];
    let general = try_consume_context::<GeneralPreferences>();
    let choices = general.map(|owner| (owner.value)());
    let busy = general.is_none_or(|owner| !(owner.ready)() || (owner.saving)());
    let access_options: Vec<DropdownOption> = ACCESS
        .iter()
        .zip(ACCESS_LABELS)
        .map(|(scope, label)| DropdownOption {
            value: format!("{scope:?}"),
            label: label.into(),
        })
        .collect();
    rsx! {
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Machines",
            h2 { "Machines" }
            div { class: "phone-settings-card", crate::features::machines::MachinesPanel { compact: true } }
        }
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Startup",
            h2 { "Startup" }
            GeneralLoadFeedback { compact: true }
            if let Some(choices) = choices {
                div { class: "phone-settings-card",
                    SkRow { title: "Open with", icon: "window",
                        end: rsx! { SkSeg { label: "Open with", labels: vec!["Last chat", "New chat", "Dashboard"], disabled: busy,
                            selected: OPEN_WITH.iter().position(|choice| *choice == choices.open_with),
                            on_change: move |index: usize| change_general(general, &|next| next.open_with = OPEN_WITH[index]) } }
                    }
                    Dropdown { value: format!("{:?}", choices.access), options: access_options, aria_label: "Access for new chats", disabled: busy,
                        row: "New chats start with".to_owned(), row_icon: "shield".to_owned(),
                        on_change: move |raw: String| if let Some(scope) = ACCESS.into_iter().find(|scope| format!("{scope:?}") == raw) {
                            change_general(general, &|next| next.access = scope);
                        } }
                    SkRow { title: "Run setup again", icon: "refresh", onclick: move |_| run_setup_again(app) }
                }
            }
        }
        super::chat_input::PhoneChatCard { app }
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Sounds",
            h2 { "Sounds" }
            div { class: "phone-settings-card", super::notifications::PhoneSoundRow {} }
        }
        if let Some(choices) = choices {
            Section { class: "phone-settings-section phone-general-controls", aria_label: "Confirmations",
                h2 { "Confirmations" }
                div { class: "phone-settings-card",
                    SkRow { title: "Ask before deleting a chat", icon: "trash", meta: "Off deletes right away",
                        end: rsx! { super::kit::SkSwitch { label: "Ask before deleting a chat", value: choices.confirm_delete, disabled: busy,
                            on_change: move |confirm: bool| change_general(general, &|next| next.confirm_delete = confirm) } }
                    }
                }
            }
        }
    }
}

/// App › General: the profile, how this device starts and a few app-wide switches.
#[component]
fn DesktopGeneralProfilePanel(app: Signal<AppState>, active: bool) -> Element {
    use super::general_preferences::{GeneralPreferences, OpenWith};
    use super::kit::{SkCard, SkField, SkPage, SkRow, SkSection, SkSeg, SkSwitch};
    const OPEN_WITH: [OpenWith; 3] = [OpenWith::LastChat, OpenWith::NewChat, OpenWith::Dashboard];
    let general = try_consume_context::<GeneralPreferences>();
    let startup_device = try_consume_context::<DeviceConsumers>()
        .filter(|consumers| consumers.startup_machine)
        .and_then(|_| try_consume_context::<DeviceExperience>());
    let choices = general.map(|owner| (owner.value)());
    let busy = general.is_none_or(|owner| !(owner.ready)() || (owner.saving)());
    let (username, display_name, name_locked) = {
        let state = app.read();
        let username = state.auth.username.clone().unwrap_or_default();
        let shown = Some(state.preferences.display_name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| username.clone());
        (
            username,
            shown,
            state.configuration.is_none()
                || state.configuration_pending
                || state.settings.original.blocked(),
        )
    };
    let own_name = username.clone();
    rsx! {
        SkPage { label: "General",
            SkSection { title: "Profile",
                crate::features::identity::ThisDeviceRow {}
                div { class: "sk-form",
                    SkField { label: "Your name",
                        Input { class: "sk-input", aria_label: "Your name", placeholder: username, value: display_name, disabled: name_locked,
                            onchange: move |event: FormEvent| {
                                let next = event.value().trim().to_owned();
                                // Your own sign-in name is the default, so it's stored as no name.
                                let next = if next == own_name { String::new() } else { next };
                                crate::features::configuration::set_display_name(app, &next);
                            } }
                    }
                }
            }
            SkSection { title: "Startup",
                GeneralLoadFeedback {}
                if let Some(device) = startup_device { DeviceLoadFeedback { app, device } }
                SkCard {
                    if let Some(choices) = choices {
                        SkRow { title: "Open with",
                            end: rsx! { SkSeg { label: "Open with", labels: vec!["Last chat", "New chat", "Dashboard"], disabled: busy,
                                selected: OPEN_WITH.iter().position(|choice| *choice == choices.open_with),
                                on_change: move |index: usize| change_general(general, &|next| next.open_with = OPEN_WITH[index]) } }
                        }
                    }
                    StartupMachineRow { app }
                    if let Some(choices) = choices {
                        SkRow { title: "New chats start with",
                            end: rsx! { SkSeg { label: "New chats start with", labels: ACCESS_LABELS.to_vec(), disabled: busy,
                                selected: ACCESS.iter().position(|scope| *scope == choices.access),
                                on_change: move |index: usize| change_general(general, &|next| next.access = ACCESS[index]) } }
                        }
                    }
                }
            }
            SkSection { title: "Behaviour",
                SkCard {
                    if let Some(choices) = choices {
                        SkRow { title: "Confirm before delete",
                            end: rsx! { SkSwitch { label: "Confirm before delete", value: choices.confirm_delete, disabled: busy,
                                on_change: move |value: bool| change_general(general, &|next| next.confirm_delete = value) } }
                        }
                    }
                    crate::features::developer::DesktopVisibilityRows {}
                }
            }
        }
    }
}

/// The machine this device opens on. "Default" is this computer when it hosts
/// one, otherwise the saved default machine.
#[component]
fn StartupMachineRow(app: Signal<AppState>) -> Element {
    use super::kit::SkRow;
    use crate::components::shared::dropdown::{Dropdown, DropdownOption};
    let device = try_consume_context::<DeviceExperience>();
    let consumers = try_consume_context::<DeviceConsumers>().unwrap_or_default();
    if !consumers.startup_machine {
        return rsx! {};
    }
    let rows = try_consume_context::<StartupChoices>()
        .map(|choices| choices.0())
        .unwrap_or_default();
    let selected = device
        .map(|d| d.value.read().general.startup_machine.clone())
        .unwrap_or_default();
    let busy = device.is_none_or(|d| !(d.ready)() || (d.saving)());
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: "Default".into(),
    }];
    if let StartupMachine::Pinned(id) = &selected {
        if !rows.iter().any(|(key, _)| key == id) {
            options.push(DropdownOption {
                value: id.clone(),
                label: "Saved machine (unavailable)".into(),
            });
        }
    }
    options.extend(
        rows.into_iter()
            .map(|(value, label)| DropdownOption { value, label }),
    );
    let value = match &selected {
        StartupMachine::PlatformDefault => String::new(),
        StartupMachine::Pinned(id) => id.clone(),
    };
    rsx! {
        SkRow { title: "Startup machine",
            end: rsx! {
                div { class: "sk-control",
                    Dropdown { value, options, aria_label: "Startup machine",
                        on_change: move |id: String| if let Some(d) = device {
                            if busy { return; }
                            let next = if id.is_empty() { GeneralPreferences::default() } else { GeneralPreferences { startup_machine: StartupMachine::Pinned(id) } };
                            d.change(app, d.value.peek().revision, Change::General(next));
                        } }
                }
            }
        }
        if let Some(device) = device {
            DeviceSaveFeedback { app, device, setting: DeviceSetting::StartupMachine }
        }
    }
}

#[component]
pub(super) fn DeviceLoadFeedback(
    app: Signal<AppState>,
    device: DeviceExperience,
    #[props(default)] compact: bool,
) -> Element {
    use crate::features::device_preferences::LoadFailure;
    let failure = device.load_failure.read();
    let invalid = matches!(&*failure, Some(LoadFailure::Invalid(_)));
    let show = invalid || (failure.is_some() && (device.failed_setting)().is_none());
    let view = use_signal(|| ());
    let button = if compact {
        "settings-release-action"
    } else {
        "sk-btn"
    };
    rsx! {
        if show {
            div { class: "sk-device-save-feedback",
                p { role: "alert", class: if compact { "settings-release-error" } else { "sk-alert" },
                    if invalid { "Saved device settings are damaged. Resetting restores the defaults for startup, chat and notifications." }
                    else { "Couldn't read device settings." }
                }
                Button { r#type: "button", class: button, disabled: (device.saving)(),
                    onclick: move |_| device.reconcile(app, Some(view)), "Retry" }
                if invalid {
                    Button { r#type: "button", class: button, disabled: (device.saving)(),
                        onclick: move |_| device.reset_invalid(app), "Reset device settings" }
                }
            }
        }
    }
}

#[component]
pub(super) fn DeviceSaveFeedback(
    app: Signal<AppState>,
    device: DeviceExperience,
    setting: DeviceSetting,
    #[props(default)] compact: bool,
) -> Element {
    // The failure itself is a notice; an unconfirmed save keeps a way to check it.
    let unconfirmed = (device.failed_setting)() == Some(setting)
        && !(device.ready)()
        && device.load_failure.read().is_none();
    let view = use_signal(|| ());
    rsx! {
        if unconfirmed {
            div { class: "sk-device-save-feedback",
                Button { r#type: "button", class: if compact { "settings-release-action sk-device-check" } else { "sk-btn sk-device-check" },
                    disabled: (device.saving)(), onclick: move |_| device.reconcile(app, Some(view)), "Check again" }
            }
        }
    }
}

#[component]
fn GeneralLoadFeedback(#[props(default)] compact: bool) -> Element {
    let Some(mut owner) = try_consume_context::<super::general_preferences::GeneralPreferences>()
    else {
        return rsx! {};
    };
    rsx! {
        if (owner.load_failed)() {
            p { role: "alert", class: if compact { "settings-release-error" } else { "sk-alert" }, "Couldn't read general settings." }
            Button { r#type: "button", class: if compact { "settings-release-action" } else { "sk-btn" },
                onclick: move |_| owner.retry.set(crate::features::draft::Edit::default()), "Retry" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone-sized scene with the owners the phone General page reads.
    fn phone_scene() -> Element {
        let app = use_signal(AppState::default);
        use_context_provider(|| app);
        let size = use_signal(|| (390.0, 844.0));
        use_context_provider(|| crate::Viewport(size.into()));
        crate::components::shared::dropdown::mobile::provide();
        crate::features::device_preferences::provide(app);
        use_context_provider(|| DeviceConsumers {
            paste_attachments: true,
            ..Default::default()
        });
        super::super::general_preferences::provide_for_test(Default::default());
        crate::features::notifications::retained_state_for_test();
        rsx! { PhoneGeneralProfilePanel { app, active: true } }
    }

    #[test]
    fn phone_general_follows_the_mock() {
        let mut dom = VirtualDom::new(phone_scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let order = [
            ">Machines</h2>",
            ">Startup</h2>",
            "Open with",
            "New chats start with",
            ">Chat</h2>",
            "Paste files as attachments",
            "Response stats",
            ">Sounds</h2>",
            "Sound when a chat ends",
            ">Confirmations</h2>",
            "Ask before deleting a chat",
            "Off deletes right away",
        ];
        let at: Vec<_> = order
            .iter()
            .map(|label| {
                html.find(label)
                    .unwrap_or_else(|| panic!("{label}: {html}"))
            })
            .collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{html}");
        // Access is a value row naming its choice, not a native select.
        assert!(
            html.contains("Workspace write") && !html.contains("<select"),
            "{html}"
        );
        for gone in [
            "More settings",
            "Developer mode",
            "Platform default",
            "Startup machine",
            "Send with",
            "›",
        ] {
            assert!(!html.contains(gone), "{gone}: {html}");
        }
    }
}
