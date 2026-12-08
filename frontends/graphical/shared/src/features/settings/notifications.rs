//! Device preferences and actual native permission/delivery owner.
mod phone;
use super::general::{DeviceLoadFeedback, DeviceSaveFeedback};
use crate::{
    features::{
        device_preferences::{Change, DeviceExperience, DeviceSetting},
        notifications::Notifications,
    },
    models::AppState,
    platform::notifications::{BrowserPermission, Permission},
    primitives::controls::Button,
};
use dioxus::prelude::*;
use kanto_contracts::device_preferences::{NotificationKind, QuietHours};

// This requests the EXISTING reader's fresh committed baseline; it neither
// fetches a second feed nor recovers application/root/native device authority.
pub(super) async fn request_baseline(
    source: &crate::features::run_view::Source,
    owner: &Notifications,
    device: DeviceExperience,
    revision: u64,
) -> Result<(), kanto_client::connection::ClientError> {
    use kanto_client::connection::ClientError;
    if !*owner.ready.peek()
        || !*device.ready.peek()
        || *device.saving.peek()
        || device.value.peek().revision != revision
    {
        return Err(ClientError::InvalidRequest);
    }
    source.revalidate_runtime().await?;
    if !*owner.ready.peek()
        || !*device.ready.peek()
        || *device.saving.peek()
        || device.value.peek().revision != revision
    {
        return Err(ClientError::StaleContext);
    }
    if owner.retired() {
        owner.verified_baseline(source);
    } else {
        owner.resubscribe();
    }
    Ok(())
}

/// Asks the existing reader for a fresh baseline after the feed went stale.
fn reconnect(
    app: Signal<AppState>,
    owner: Notifications,
    device: DeviceExperience,
    mut pending: Signal<bool>,
) {
    if *pending.peek() || !*owner.ready.peek() || !*device.ready.peek() || *device.saving.peek() {
        return;
    }
    let source = crate::features::run_view::capture(app);
    if !source.runtime_current() || source.identity().is_none() {
        return;
    }
    pending.set(true);
    let revision = device.value.peek().revision;
    source.clone().spawn(async move {
        let result = request_baseline(&source, &owner, device, revision).await;
        if let Ok(mut pending) = pending.try_write() {
            *pending = false;
        }
        if source.runtime_current() && result.is_err() {
            crate::features::notice::show(app, "Couldn't reconnect.");
        }
    });
}

fn set_kind(
    next: &mut kanto_contracts::device_preferences::NotificationPreferences,
    kind: NotificationKind,
    enabled: bool,
) {
    match kind {
        NotificationKind::Completion => next.completion = enabled,
        NotificationKind::BotAsk => next.bot_ask = enabled,
        NotificationKind::Question | NotificationKind::SignIn => next.question = enabled,
        NotificationKind::Failure => next.failure = enabled,
        NotificationKind::Schedule => next.schedule = enabled,
        NotificationKind::LowQuota | NotificationKind::ExhaustedQuota => next.quota = enabled,
        NotificationKind::ResetExpiry => next.reset_expiry = enabled,
    }
}

/// Every device shows these, each with its own line icon.
const KINDS: [(NotificationKind, &str, &str); 5] = [
    (NotificationKind::Completion, "Run finished", "check"),
    (NotificationKind::BotAsk, "Approval needed", "shield"),
    (NotificationKind::Question, "Question for you", "help"),
    (NotificationKind::Failure, "Run failed", "x"),
    (NotificationKind::LowQuota, "Quota low", "gauge"),
];
/// The wide layout also lists these two.
const DESKTOP_KINDS: [(NotificationKind, &str, &str); 2] = [
    (NotificationKind::Schedule, "Scheduled results", "calendar"),
    (
        NotificationKind::ResetExpiry,
        "Unused resets expiring",
        "clock",
    ),
];

fn save_notifications(
    app: Signal<AppState>,
    device: DeviceExperience,
    edit: &dyn Fn(&mut kanto_contracts::device_preferences::NotificationPreferences),
) {
    let mut next = device.value.peek().notifications;
    edit(&mut next);
    device.change(
        app,
        device.value.peek().revision,
        Change::Notifications(next),
    );
}

/// Moves one end of the saved quiet hours. Equal ends are refused with a notice.
fn set_quiet(
    app: Signal<AppState>,
    device: DeviceExperience,
    start: Option<u16>,
    end: Option<u16>,
) {
    let Some(mut hours) = device.value.peek().notifications.quiet_hours else {
        return;
    };
    hours.start_minute = start.unwrap_or(hours.start_minute);
    hours.end_minute = end.unwrap_or(hours.end_minute);
    if !hours.valid() {
        crate::features::notice::show(app, "Start and end can't be the same.");
        return;
    }
    save_notifications(app, device, &|next| next.quiet_hours = Some(hours));
}

/// Half-hour steps, plus the saved minute when it falls between them.
fn time_options(minute: u16) -> Vec<crate::components::shared::dropdown::DropdownOption> {
    let mut minutes: Vec<u16> = (0..1440).step_by(30).collect();
    if !minutes.contains(&minute) {
        minutes.push(minute);
        minutes.sort_unstable();
    }
    minutes
        .into_iter()
        .map(|m| crate::components::shared::dropdown::DropdownOption {
            value: time_string(m),
            label: time_string(m),
        })
        .collect()
}

/// Whether the permission card has anything to show for this permission.
fn permission_shown(permission: &Permission) -> bool {
    matches!(permission, Permission::Browser(BrowserPermission::Denied)) || permission.requestable()
}

/// Whether the feed went stale in a way Reconnect can fix.
fn reconnect_shown(app: Signal<AppState>, owner: &Notifications) -> bool {
    !owner.feed_current()
        && (owner.retired() || (owner.stream_refusal)().is_some())
        && crate::features::run_view::capture(app).runtime_current()
}

#[component]
fn PermissionControl(#[props(default)] compact: bool) -> Element {
    let owner = use_context::<Notifications>();
    use super::kit::SkRow;
    let permission = owner.permission();
    if matches!(permission, Permission::Browser(BrowserPermission::Denied)) {
        return rsx! {
            div { class: if compact { "sk-card sk-notification-action phone-settings-card" } else { "sk-card sk-notification-action" },
                SkRow { title: permission.description(), meta: "Allow notifications in your browser's site settings.", icon: "bell" }
            }
        };
    }
    if !permission.requestable() {
        return rsx! {};
    }
    let action = rsx! {
        Button {
            r#type: "button",
            class: "sk-btn primary",
            disabled: (owner.permission_pending)(),
            onclick: move |_| owner.refresh_permission(true),
            "Allow"
        }
    };
    rsx! {
        div { class: if compact { "sk-card sk-notification-action phone-settings-card" } else { "sk-card sk-notification-action" },
            SkRow { title: "Allow notifications", icon: "bell", end: action }
        }
    }
}

#[component]
fn ReconnectControl(#[props(default)] compact: bool) -> Element {
    use super::kit::SkRow;
    let owner = use_context::<Notifications>();
    let device = use_context::<DeviceExperience>();
    let app = use_context::<Signal<AppState>>();
    let pending = use_signal(|| false);
    let busy = pending() || !(owner.ready)() || !(device.ready)() || (device.saving)();
    let title = (owner.stream_refusal)().unwrap_or("Notifications are disconnected");

    rsx! {
        div { class: if compact { "sk-card sk-notification-action phone-settings-card" } else { "sk-card sk-notification-action" },
            SkRow { title, icon: "error",
                end: rsx! {
                    Button { r#type: "button", class: "sk-btn", disabled: busy,
                        onclick: move |_| reconnect(app, owner.clone(), device, pending),
                        "Reconnect" }
                }
            }
        }
    }
}

/// App › Notifications on the wide layout: delivery problems, what to hear
/// about, then quiet hours.
#[component]
fn DesktopNotificationsPanel() -> Element {
    let device = use_context::<DeviceExperience>();
    let owner = use_context::<Notifications>();
    let app = use_context::<Signal<AppState>>();
    use super::kit::{SkCard, SkPage, SkRow, SkSection, SkSwitch};
    let prefs = device.value().notifications;
    let permission = owner.permission();
    let busy = !(device.ready)() || (device.saving)();
    let (ask, reconnect) = (permission_shown(&permission), reconnect_shown(app, &owner));
    rsx! {
        SkPage { label: "Notifications",
            DeviceLoadFeedback { app, device }
            if ask || reconnect {
                SkSection { title: "Delivery",
                    if ask { PermissionControl {} }
                    if reconnect { ReconnectControl {} }
                }
            }
            SkSection { title: "Notify me about",
                SkCard {
                    for (kind, label, icon) in KINDS.into_iter().chain(DESKTOP_KINDS) {
                        SkRow { key: "{label}", title: label, icon,
                            end: rsx! { SkSwitch { label, value: prefs.enabled(kind), disabled: busy,
                                on_change: move |enabled: bool| save_notifications(app, device, &|next| set_kind(next, kind, enabled)) } }
                        }
                        DeviceSaveFeedback { app, device, setting: DeviceSetting::Notification(kind) }
                    }
                    SkRow { title: "Sound when a chat ends", icon: "volume",
                        end: rsx! { SkSwitch { label: "Sound when a chat ends", value: prefs.sound, disabled: busy || !permission.sound_supported(),
                            on_change: move |enabled: bool| save_notifications(app, device, &|next| set_sound(next, enabled)) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::Sound }
                }
            }
            SkSection { title: "Quiet hours",
                SkCard {
                    QuietHoursRows { app, device, busy }
                }
            }
        }
    }
}

/// The quiet hours switch and, while it's on, its From and Until rows.
#[component]
fn QuietHoursRows(
    app: Signal<AppState>,
    device: DeviceExperience,
    busy: bool,
    #[props(default)] compact: bool,
) -> Element {
    use super::kit::{SkRow, SkSwitch};
    use crate::components::shared::dropdown::Dropdown;
    let quiet = device.value().notifications.quiet_hours;
    let title = if compact {
        "Mute notifications at set times"
    } else {
        "Mute on a schedule"
    };
    let ends = quiet.map(|hours| {
        [
            ("From", "Quiet hours start", hours.start_minute, true),
            ("Until", "Quiet hours end", hours.end_minute, false),
        ]
    });
    let pick = move |start: bool, raw: String| {
        if busy {
            return;
        }
        if let Some(minute) = parse_time(&raw) {
            if start {
                set_quiet(app, device, Some(minute), None)
            } else {
                set_quiet(app, device, None, Some(minute))
            }
        }
    };
    rsx! {
        SkRow { title, icon: "moon",
            end: rsx! { SkSwitch { label: "Quiet hours", value: quiet.is_some(), disabled: busy,
                on_change: move |on: bool| { save_notifications(app, device, &|next| next.quiet_hours = on.then_some(DEFAULT_QUIET_HOURS)) } } }
        }
        DeviceSaveFeedback { app, device, setting: DeviceSetting::QuietSchedule, compact }
        if let Some(ends) = ends {
            for (title, aria, minute, start) in ends {
                if compact {
                    Dropdown { key: "{title}", value: time_string(minute), options: time_options(minute), aria_label: aria, disabled: busy,
                        row: title.to_owned(), row_icon: "clock".to_owned(),
                        on_change: move |raw: String| pick(start, raw) }
                } else {
                    SkRow { key: "{title}", title, icon: "clock",
                        end: rsx! { div { class: "sk-control-narrow",
                            Dropdown { value: time_string(minute), options: time_options(minute), aria_label: aria, disabled: busy,
                                on_change: move |raw: String| pick(start, raw) }
                        } }
                    }
                }
                DeviceSaveFeedback { app, device, setting: if start { DeviceSetting::QuietStart } else { DeviceSetting::QuietEnd }, compact }
            }
        }
    }
}

#[component]
pub(super) fn NotificationsPanel(#[props(default)] compact: bool) -> Element {
    let device = try_consume_context::<DeviceExperience>();
    let owner = try_consume_context::<Notifications>();
    let app = try_consume_context::<Signal<AppState>>();
    if device.is_none() || owner.is_none() || app.is_none() {
        return rsx! {};
    }
    if compact {
        rsx! { phone::PhoneNotificationsPanel {} }
    } else {
        rsx! { DesktopNotificationsPanel {} }
    }
}

/// Sound when a chat ends, for the phone's General › Sounds card.
#[component]
pub(super) fn PhoneSoundRow() -> Element {
    use super::kit::{SkRow, SkSwitch};
    let (Some(device), Some(owner), Some(app)) = (
        try_consume_context::<DeviceExperience>(),
        try_consume_context::<Notifications>(),
        try_consume_context::<Signal<AppState>>(),
    ) else {
        return rsx! {};
    };
    let busy = !(device.ready)() || (device.saving)();
    rsx! {
        SkRow { title: "Sound when a chat ends", icon: "volume",
            end: rsx! { SkSwitch { label: "Sound when a chat ends", value: device.value().notifications.sound,
                disabled: busy || !owner.permission().sound_supported(),
                on_change: move |enabled: bool| save_notifications(app, device, &|next| set_sound(next, enabled)) } }
        }
        DeviceSaveFeedback { app, device, setting: DeviceSetting::Sound, compact: true }
    }
}

fn set_sound(
    prefs: &mut kanto_contracts::device_preferences::NotificationPreferences,
    enabled: bool,
) {
    #[cfg(target_arch = "wasm32")]
    if enabled {
        crate::platform::notifications::prepare_chat_end_sound();
    }
    prefs.sound = enabled;
}

const DEFAULT_QUIET_HOURS: QuietHours = QuietHours {
    start_minute: 1320,
    end_minute: 420,
};

fn time_string(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}
fn parse_time(raw: &str) -> Option<u16> {
    let (h, m) = raw.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let h: u16 = h.parse().ok()?;
    let m: u16 = m.parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_delivery_and_read_failures_have_no_alert() {
        fn scene(delivery: crate::platform::notifications::Delivery) -> Element {
            let app = use_signal(AppState::default);
            use_context_provider(|| app);
            crate::features::device_preferences::provide(app);
            let mut owner = crate::features::notifications::retained_state_for_test();
            owner.last_delivery.set(Some(delivery));
            owner.error.set(Some("storage detail".into()));
            rsx! { DesktopNotificationsPanel {} }
        }
        use crate::platform::notifications::Delivery;
        for delivery in [Delivery::Suppressed, Delivery::Unknown] {
            let mut dom = VirtualDom::new_with_props(scene, delivery);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            assert!(!html.contains("role=\"status\"") && !html.contains("role=\"alert\""));
            assert!(!html.contains("Check notification status"));
            assert!(!html.contains("Check permission"));
        }
    }

    #[test]
    fn each_layout_lists_its_kinds_with_icons_and_quiet_hours_rows() {
        fn scene(compact: bool) -> Element {
            let app = use_signal(AppState::default);
            use_context_provider(|| app);
            let size = use_signal(move || {
                if compact {
                    (390.0, 844.0)
                } else {
                    (1440.0, 900.0)
                }
            });
            use_context_provider(|| crate::Viewport(size.into()));
            crate::components::shared::dropdown::mobile::provide();
            let device = crate::features::device_preferences::provide(app);
            let mut value = device.value;
            value.with_mut(|v| v.notifications.quiet_hours = Some(DEFAULT_QUIET_HOURS));
            crate::features::notifications::retained_state_for_test();
            rsx! { NotificationsPanel { compact } }
        }
        for compact in [false, true] {
            let mut dom = VirtualDom::new_with_props(scene, compact);
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            let mut order = vec![
                "Run finished",
                "Approval needed",
                "Question for you",
                "Run failed",
                "Quota low",
            ];
            if !compact {
                order.extend([
                    "Scheduled results",
                    "Unused resets expiring",
                    "Sound when a chat ends",
                ]);
            }
            order.extend([
                if compact {
                    "Mute notifications at set times"
                } else {
                    "Mute on a schedule"
                },
                "From",
                "22:00",
                "Until",
                "07:00",
            ]);
            let at: Vec<_> = order
                .iter()
                .map(|label| {
                    html.find(label)
                        .unwrap_or_else(|| panic!("{label}: {html}"))
                })
                .collect();
            assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{html}");
            assert!(html.matches("class=\"sk-row-icon\"").count() >= 7, "{html}");
            for gone in [
                "A bot needs your OK",
                "More notifications",
                "Save quiet hours",
                "type=\"time\"",
            ] {
                assert!(!html.contains(gone), "{gone}: {html}");
            }
            // Every checkbox is the shared switch, never a bare checkbox.
            assert_eq!(
                html.matches("type=\"checkbox\"").count(),
                html.matches("role=\"switch\" type=\"checkbox\"").count(),
                "{html}"
            );
            if compact {
                assert!(
                    !html.contains("Scheduled results") && !html.contains("Sound when a chat ends"),
                    "{html}"
                );
            }
        }
    }

    #[test]
    fn clock_editor_preserves_valid_minutes_and_rejects_invalid_times() {
        for minute in [0, 1, 419, 1320, 1439] {
            assert_eq!(parse_time(&time_string(minute)), Some(minute));
        }
        for invalid in ["", "24:00", "12:60", "1:00", "12:00:00", "Ω:00"] {
            assert_eq!(parse_time(invalid), None);
        }
    }
}
