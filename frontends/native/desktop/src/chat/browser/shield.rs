//! The ad blocker's shield at the end of the address box, like Brave's Shields: one switch
//! for this site, and what it blocked on the page. The level and the lists are in
//! Settings › Browser; a site switched here shows there under Sites.
use super::BrowserView;
use crate::{
    icons, net,
    settings::layout,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Global, Hsla, KeyDownEvent, MouseButton,
};
use kanto_client::{browser_sessions::BrowserSessionConnection, native::NativeConnection};
use kanto_contracts::browser::{
    adblock_site, BrowserAdblock, BrowserAdblockChange, BrowserPageShields,
    BrowserPageShieldsRequest, ChangeBrowserAdblock,
};

/// The owner's ad blocking settings, shared by the shield and Settings › Browser so a
/// change in one shows in the other at once.
#[derive(Default)]
pub(crate) struct AdblockStore {
    settings: Option<BrowserAdblock>,
    /// Changes on their way. Their local effect stays until the last one lands.
    waiting: u32,
}

impl Global for AdblockStore {}

impl AdblockStore {
    pub(crate) fn settings(cx: &App) -> Option<&BrowserAdblock> {
        cx.try_global::<Self>()
            .and_then(|store| store.settings.as_ref())
    }

    fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        cx.default_global::<Self>();
        cx.update_global::<Self, _>(|store, _| change(store));
    }

    /// Takes settings read or saved, unless a newer change is still on its way.
    fn take(cx: &mut App, settings: BrowserAdblock) {
        Self::update(cx, |store| {
            let newer = store
                .settings
                .as_ref()
                .is_none_or(|current| settings.revision >= current.revision);
            if store.waiting == 0 && newer {
                store.settings = Some(settings);
            }
        });
    }
}

/// Reads the settings into the store.
pub(crate) fn load(connection: NativeConnection, cx: &mut App) {
    let pending = net::spawn(cx, async move { connection.browser_adblock().await });
    cx.spawn(async move |cx| {
        if let Ok(Ok(settings)) = pending.await {
            cx.update(|cx| AdblockStore::take(cx, settings)).ok();
        }
    })
    .detach();
}

/// Applies one change at once and saves it. A refused change says why in a toast and
/// reads the settings again. A list being added waits for the runtime, which downloads
/// it first. `done` hears whether it saved.
pub(crate) fn change(
    connection: NativeConnection,
    change: BrowserAdblockChange,
    cx: &mut App,
    done: impl FnOnce(bool, &mut App) + 'static,
) {
    let adding = matches!(change, BrowserAdblockChange::AddList { .. });
    let mut refused = false;
    AdblockStore::update(cx, |store| {
        if !adding {
            if let Some(settings) = &mut store.settings {
                refused = settings.apply(&change).is_err();
            }
        }
        if !refused {
            store.waiting += 1;
        }
    });
    if refused {
        done(false, cx);
        return;
    }
    let reload = connection.clone();
    let pending = net::spawn(cx, async move {
        connection
            .change_browser_adblock(ChangeBrowserAdblock { change })
            .await
    });
    cx.spawn(async move |cx| {
        let result = pending.await;
        cx.update(|cx| {
            AdblockStore::update(cx, |store| store.waiting = store.waiting.saturating_sub(1));
            match result {
                Ok(Ok(saved)) => {
                    if saved.rules_rejected {
                        crate::toast::show("Some of your rules aren't valid.", cx);
                    }
                    AdblockStore::take(cx, saved.settings);
                    done(true, cx);
                }
                failed => {
                    let message = match failed {
                        Ok(Err(error)) => error.to_string(),
                        _ => "Couldn't save ad blocking.".to_owned(),
                    };
                    crate::toast::show(message, cx);
                    // Drop the local effect: the saved settings win.
                    AdblockStore::update(cx, |store| {
                        if store.waiting == 0 {
                            if let Some(settings) = &mut store.settings {
                                settings.revision = 0;
                            }
                        }
                    });
                    load(reload, cx);
                    done(false, cx);
                }
            }
        })
        .ok();
    })
    .detach();
}

/// The plain two-tone shield: the accent with its right half 22% darker. Off, it is grey
/// at half strength.
pub(crate) fn mark(on: bool, size: f32, theme: Theme) -> AnyElement {
    let fill = if on { theme.accent } else { theme.muted };
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .when(!on, |mark| mark.opacity(0.5))
        .child(
            div()
                .absolute()
                .inset_0()
                .child(icons::icon(icons::ADBLOCK_SHIELD, px(size), fill)),
        )
        .child(div().absolute().inset_0().child(icons::icon(
            icons::ADBLOCK_SHIELD_HALF,
            px(size),
            Hsla::black().opacity(0.22),
        )))
        .into_any_element()
}

impl BrowserView {
    /// The site the bound tab shows, as the ad blocker names it.
    pub(super) fn shield_site(&self) -> Option<String> {
        let tab = self.tab?;
        let url = &self
            .view
            .as_ref()?
            .tabs
            .iter()
            .find(|entry| entry.id == tab)?
            .url;
        adblock_site(url)
    }

    fn open_shield(&mut self, cx: &mut Context<Self>) {
        // The press that closed the panel from outside lands here too; it only closes.
        if self
            .shield_dismissed
            .take()
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(400))
        {
            return;
        }
        self.shield_open = !self.shield_open;
        self.shield_blocked = None;
        if !self.shield_open {
            cx.notify();
            return;
        }
        load(self.session.connection.clone(), cx);
        let (Some(view), Some(tab)) = (self.view.as_ref(), self.tab) else {
            cx.notify();
            return;
        };
        let request = BrowserPageShieldsRequest {
            profile: view.profile.clone(),
            session: view.session,
            tab,
        };
        let connection = self.session.connection.clone();
        net::run_owned(
            cx,
            async move { connection.browser_page_shields(request).await },
            |this: &mut Self, result, cx| {
                // A count that can't be read is left out; the switch still works.
                if let Ok(Ok(BrowserPageShields { blocked })) = result {
                    this.shield_blocked = Some(blocked);
                    cx.notify();
                }
            },
        )
        .detach();
        cx.notify();
    }

    fn set_site_blocking(&mut self, site: String, on: bool, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        change(
            self.session.connection.clone(),
            BrowserAdblockChange::Site { site, on },
            cx,
            move |_, cx| {
                this.update(cx, |_, cx| cx.notify()).ok();
            },
        );
        cx.notify();
    }

    /// The shield button, and its panel while open. Escape or a click outside closes it.
    pub(super) fn shield(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let site = self.shield_site()?;
        let on = AdblockStore::settings(cx).is_none_or(|settings| settings.blocks_on(&site));
        let label = if on {
            format!("Ad blocking on for {site}")
        } else {
            format!("Ad blocking off for {site}")
        };
        let button = div()
            .id("browser-shield")
            .size(px(24.))
            .mr(px(-6.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |button| button.bg(theme.hover))
            .tooltip(crate::tooltip::text(label))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                // Keep the address field's focus, as the mock's button does.
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_shield(cx);
            }))
            .child(mark(on, 16., theme));
        let panel = self.shield_open.then(|| {
            let toggle_site = site.clone();
            gpui::deferred(
                div()
                    .id("browser-shield-panel")
                    .occlude()
                    .absolute()
                    .top(px(24. + 8.))
                    .right(px(-6.))
                    .w(px(248.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.raised)
                    .shadow(vec![gpui::BoxShadow {
                        color: Hsla::black().opacity(0.28),
                        offset: gpui::point(px(0.), px(10.)),
                        blur_radius: px(30.),
                        spread_radius: px(0.),
                    }])
                    .text_size(px(13.))
                    .text_color(theme.text)
                    .cursor_default()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.shield_open = false;
                        this.shield_dismissed = Some(std::time::Instant::now());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .mb(px(10.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(site.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .text_color(theme.secondary)
                            .child("Block ads and trackers")
                            .child(layout::switch("browser-shield-switch", on, theme).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.set_site_blocking(toggle_site.clone(), !on, cx);
                                }),
                            )),
                    )
                    .children(on.then(|| {
                        div()
                            .mt(px(10.))
                            .text_size(px(12.))
                            .text_color(theme.muted)
                            .flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_color(theme.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(
                                        self.shield_blocked.map_or_else(
                                            || "–".to_owned(),
                                            |count| count.to_string(),
                                        ),
                                    ),
                            )
                            .child("blocked on this page")
                    })),
            )
            .with_priority(2)
        });
        Some(
            div()
                .relative()
                .flex_none()
                .flex()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if this.shield_open && event.keystroke.key == "escape" {
                        this.shield_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(button)
                .children(panel)
                .into_any_element(),
        )
    }

    /// Escape closes the shield's panel first.
    pub(crate) fn dismiss_shield(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.shield_open {
            return false;
        }
        self.shield_open = false;
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_matching_the_level_stops_being_an_exception() {
        let mut settings = BrowserAdblock::default();
        settings
            .apply(&BrowserAdblockChange::Site {
                site: "news.example".into(),
                on: false,
            })
            .unwrap();
        assert!(!settings.blocks_on("news.example"));
        settings
            .apply(&BrowserAdblockChange::Site {
                site: "news.example".into(),
                on: true,
            })
            .unwrap();
        assert!(settings.sites.is_empty() && settings.blocks_on("news.example"));
        assert_eq!(
            adblock_site("https://www.News.example/a").as_deref(),
            Some("news.example")
        );
    }
}
