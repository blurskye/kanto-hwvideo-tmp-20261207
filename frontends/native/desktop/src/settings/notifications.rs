//! Notifications on this device: the kinds that notify and quiet hours.
//! Saved choices stay separate from whether this device can deliver them.
use super::{
    layout::{
        card, group, outline_button, page, row, row_icon, row_text, select, switch, CONTROL_NARROW,
    },
    prefs, Menu, Settings,
};
use crate::icons;
use crate::theme::{px, Theme};
use gpui::{prelude::*, ClickEvent, Context, Div, SharedString};
use kanto_contracts::device_preferences::{NotificationPreferences, QuietHours};

const ALLOW: &str = "allow-notifications";
const ALLOW_ERROR: &str = "Couldn't turn on notifications.";
const SOUND: &str = "sound-notifications";

impl Settings {
    /// Allow: asks the device whether it can show notifications, then turns them on.
    pub(super) fn request_notifications(&mut self, cx: &mut Context<Self>) {
        if self.notification_request_pending {
            return;
        }
        self.notification_request_pending = true;
        let request = crate::net::spawn(cx, crate::live::notifications::capabilities());
        cx.spawn(async move |this, cx| {
            let capability = request.await;
            let _ = this.update(cx, |settings, cx| {
                settings.notification_request_pending = false;
                if capability.is_some() {
                    settings.save_preference(
                        ALLOW_ERROR,
                        |prefs| prefs.notifications_allowed = true,
                        cx,
                    );
                } else {
                    crate::toast::show(ALLOW_ERROR, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

const SAVE_ERROR: &str = "Couldn't save the notifications.";

pub fn render(settings: &Settings, theme: Theme, cx: &mut Context<Settings>) -> impl IntoElement {
    let saved = prefs::current();
    let current = saved.notifications;
    let checking = settings.notification_request_pending;
    let mut kinds = card(theme);
    for (index, icon, label, enabled) in [
        (0, icons::KIT_CHECK, "Run finished", current.completion),
        (1, icons::SHIELD, "Approval needed", current.bot_ask),
        (2, icons::KIT_HELP, "Question for you", current.question),
        (3, icons::KIT_X, "Run failed", current.failure),
        (4, icons::KIT_GAUGE, "Quota low", current.quota),
        (
            5,
            icons::KIT_CALENDAR,
            "Scheduled results",
            current.schedule,
        ),
        (
            6,
            icons::KIT_CLOCK,
            "Unused resets expiring",
            current.reset_expiry,
        ),
    ] {
        kinds = kinds.child(notification_row(index, icon, label, enabled, theme, cx));
    }
    // Like the mock, the sound switch always ends the list on a desktop.
    kinds = kinds.child(
        row(theme, true)
            .child(row_icon(icons::KIT_VOLUME, theme))
            .child(row_text("Sound when a chat ends", "", theme))
            .child(switch(SOUND, current.sound, theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.save_preference(
                        SAVE_ERROR,
                        move |prefs| prefs.notifications.sound = !current.sound,
                        cx,
                    );
                },
            ))),
    );
    let mut quiet = card(theme).child(
        row(theme, current.quiet_hours.is_none())
            .child(row_icon(icons::KIT_MOON, theme))
            .child(row_text("Mute on a schedule", "", theme))
            .child(
                switch("quiet-hours", current.quiet_hours.is_some(), theme).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| {
                                let hours = &mut prefs.notifications.quiet_hours;
                                if current.quiet_hours.is_some() {
                                    *hours = None;
                                } else {
                                    hours.get_or_insert(QuietHours {
                                        start_minute: 1320,
                                        end_minute: 420,
                                    });
                                }
                            },
                            cx,
                        );
                    },
                )),
            ),
    );
    if let Some(hours) = current.quiet_hours {
        quiet = quiet
            .child(time_row(true, hours.start_minute, settings, theme, cx))
            .child(time_row(false, hours.end_minute, settings, theme, cx));
    }
    // Allow asks the device first; once notifications are allowed the Delivery section goes away.
    let delivery = (!saved.notifications_allowed).then(|| {
        let allow = outline_button(ALLOW, "Allow", theme);
        let allow = if checking {
            allow.opacity(0.5).into_any_element()
        } else {
            allow
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.request_notifications(cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        group(
            "Delivery",
            card(theme).child(
                row(theme, true)
                    .child(row_icon(icons::KIT_BELL, theme))
                    .child(
                        row_text("Allow notifications", "", theme).when(checking, |text| {
                            text.min_h(px(40.))
                                .child(crate::motion::loading_mark("Checking availability", theme))
                        }),
                    )
                    .child(allow),
            ),
        )
    });
    page()
        .children(delivery)
        .child(group("Notify me about", kinds))
        .child(group("Quiet hours", quiet))
}

fn notification_row(
    index: usize,
    icon: &'static str,
    label: &'static str,
    enabled: bool,
    theme: Theme,
    cx: &mut Context<Settings>,
) -> Div {
    row(theme, false)
        .child(row_icon(icon, theme))
        .child(row_text(label, "", theme))
        .child(
            switch(("notify-kind", index), enabled, theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.save_preference(
                        SAVE_ERROR,
                        move |prefs| {
                            set_notification(&mut prefs.notifications, index, !enabled);
                        },
                        cx,
                    );
                },
            )),
        )
}

fn set_notification(next: &mut NotificationPreferences, index: usize, enabled: bool) {
    let field = match index {
        0 => &mut next.completion,
        1 => &mut next.bot_ask,
        2 => &mut next.question,
        3 => &mut next.failure,
        4 => &mut next.quota,
        5 => &mut next.schedule,
        _ => &mut next.reset_expiry,
    };
    *field = enabled;
}
/// The half-hour steps, plus the saved time when it falls between them.
fn minutes(saved: u16) -> Vec<u16> {
    let mut minutes: Vec<_> = (0..1440u16).step_by(30).collect();
    if !minutes.contains(&saved) {
        minutes.push(saved);
        minutes.sort_unstable();
    }
    minutes
}

fn time_row(
    start: bool,
    minute: u16,
    settings: &Settings,
    theme: Theme,
    cx: &mut Context<Settings>,
) -> Div {
    let minutes = minutes(minute);
    let options: Vec<SharedString> = minutes.iter().map(|m| clock(*m).into()).collect();
    let selected = minutes.iter().position(|m| *m == minute);
    let menu = if start {
        Menu::QuietFrom
    } else {
        Menu::QuietUntil
    };
    let toggle: fn(&mut Settings, bool, &mut Context<Settings>) = if start {
        |this, open, cx| this.toggle_menu(Menu::QuietFrom, open, cx)
    } else {
        |this, open, cx| this.toggle_menu(Menu::QuietUntil, open, cx)
    };
    let action = if start { "quiet-from" } else { "quiet-until" };
    row(theme, !start)
        .child(row_text(if start { "From" } else { "Until" }, "", theme))
        .child(select(
            action,
            CONTROL_NARROW,
            &options,
            selected,
            settings.menu == Some(menu),
            false,
            theme,
            cx,
            toggle,
            move |this, index, cx| {
                let Some(minute) = minutes.get(index).copied() else {
                    return;
                };
                this.save_preference(
                    SAVE_ERROR,
                    move |prefs| {
                        if let Some(hours) = prefs.notifications.quiet_hours.as_mut() {
                            if start {
                                hours.start_minute = minute;
                            } else {
                                hours.end_minute = minute;
                            }
                        }
                    },
                    cx,
                );
            },
        ))
}

fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn categories_change_independently() {
        let mut value = NotificationPreferences {
            bot_ask: false,
            ..Default::default()
        };
        for index in 0..7 {
            set_notification(&mut value, index, true);
        }
        assert!(
            value.completion
                && value.bot_ask
                && value.question
                && value.failure
                && value.quota
                && value.schedule
                && value.reset_expiry
        );
        assert!(!value.sound);
        assert_eq!(value.quiet_hours, None);
        for index in 0..7 {
            set_notification(&mut value, index, false);
        }
        assert_eq!(
            value,
            NotificationPreferences {
                bot_ask: false,
                ..Default::default()
            }
        );
    }
}
