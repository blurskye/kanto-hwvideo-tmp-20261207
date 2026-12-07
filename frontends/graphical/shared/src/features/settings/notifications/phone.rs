//! Phone › Notifications: the same choices in phone sections, minus the two
//! wide-only kinds. Sound sits on General › Sounds.
use super::*;

#[component]
pub(super) fn PhoneNotificationsPanel() -> Element {
    use super::super::kit::{SkRow, SkSwitch};
    let device = use_context::<DeviceExperience>();
    let owner = use_context::<Notifications>();
    let app = use_context::<Signal<AppState>>();
    let prefs = device.value().notifications;
    let busy = !(device.ready)() || (device.saving)();
    let (ask, reconnect) = (
        permission_shown(&owner.permission()),
        reconnect_shown(app, &owner),
    );
    rsx! {
        DeviceLoadFeedback { app, device, compact: true }
        if ask || reconnect {
            section { class: "phone-settings-section phone-general-controls", aria_label: "Delivery",
                h2 { "Delivery" }
                if ask { PermissionControl { compact: true } }
                if reconnect { ReconnectControl { compact: true } }
            }
        }
        section { class: "phone-settings-section phone-general-controls", aria_label: "Notify me about",
            h2 { "Notify me about" }
            div { class: "phone-settings-card",
                for (kind, label, icon) in KINDS {
                    SkRow { key: "{label}", title: label, icon,
                        end: rsx! { SkSwitch { label, value: prefs.enabled(kind), disabled: busy,
                            on_change: move |enabled: bool| save_notifications(app, device, &|next| set_kind(next, kind, enabled)) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::Notification(kind), compact: true }
                }
            }
        }
        section { class: "phone-settings-section phone-general-controls", aria_label: "Quiet hours",
            h2 { "Quiet hours" }
            div { class: "phone-settings-card",
                QuietHoursRows { app, device, busy, compact: true }
            }
        }
    }
}
