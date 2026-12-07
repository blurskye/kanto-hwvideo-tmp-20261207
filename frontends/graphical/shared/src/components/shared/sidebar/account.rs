//! Shared account chrome. Root-layer presentation escapes clipped/transformed
//! rails; machine actions retain their native authority and draft switch guard.
use super::*;
use crate::components::shared::icons::IconChevronDown;
use crate::primitives::motion::Rect;
use kanto_contracts::identity::SessionBinding;

#[derive(Clone, PartialEq)]
struct Request {
    owner: ScopeId,
    binding: Option<SessionBinding>,
    mobile: bool,
    // The wide layout's popup sits above the machine row.
    anchor: Option<Rect>,
}
#[derive(Clone, Copy)]
struct AccountSurfaces(Signal<Option<Request>>);

pub(crate) fn provide() {
    use_context_provider(|| AccountSurfaces(Signal::new(None)));
}

fn display_name(saved: Option<String>, username: Option<String>) -> String {
    saved
        .filter(|name| !name.trim().is_empty())
        .or_else(|| username.filter(|name| !name.trim().is_empty()))
        .unwrap_or_else(|| "Account".into())
}
fn account_name(app: Signal<crate::models::AppState>) -> String {
    display_name(
        crate::features::identity::device_name(),
        app.read().auth.username.clone(),
    )
}

/// The sidebar machine switcher; desktop anchors its picker to the named row.
/// `phone`: the drawer's touch-sized row, which opens the phone's machine sheet.
#[component]
pub(crate) fn MachineRow(#[props(default)] phone: bool) -> Element {
    let app = use_context::<Signal<crate::models::AppState>>();
    let surfaces = try_consume_context::<AccountSurfaces>();
    let owner = dioxus::core::current_scope_id();
    let mut opening = use_signal(crate::features::draft::Edit::default);
    use_drop(move || {
        if let Some(mut surfaces) = surfaces {
            if surfaces
                .0
                .try_peek()
                .is_ok_and(|r| r.as_ref().is_some_and(|r| r.owner == owner))
            {
                surfaces.0.set(None);
            }
        }
    });
    let wide = crate::routes::use_wide_layout() && !phone;
    let sheet = phone;
    let expanded = surfaces.is_some_and(|s| s.0.read().as_ref().is_some_and(|r| r.owner == owner));
    let refresh = try_consume_context::<crate::features::bootstrap::notice::RefreshStatus>();
    let offline = refresh.is_some_and(|status| status.error.read().is_some());
    let name = machine_label(&app.read().machine_name);
    let status = if offline { " (offline)" } else { "" };
    rsx! {
        Button { id: "sidebar-machine", class: if phone { "phone-machine" } else { "sidebar-machine" }, r#type: "button",
            aria_haspopup: if wide { "menu" } else { "dialog" }, aria_expanded: expanded,
            aria_controls: "machine-picker", aria_label: "Machine: {name}{status}", title: "{name}",
            disabled: surfaces.is_none(),
            onclick: move |_| {
                // Opening the switcher while offline also reconnects; there is no Refresh button.
                if offline { if let Some(retry) = refresh.and_then(|status| status.retry) { retry.call(()); } }
                let Some(mut surfaces) = surfaces else { return; };
                opening.set(Default::default());
                if expanded { surfaces.0.set(None); return; }
                let binding = app.peek().auth.binding.clone();
                if !wide {
                    surfaces.0.set(Some(Request { owner, binding, mobile: sheet, anchor: None }));
                    return;
                }
                let generation = opening.peek().clone();
                let source = crate::features::run_view::capture(app);
                let focus = crate::primitives::focus::current();
                spawn(async move {
                    let Some(anchor) = focus.rect("sidebar-machine").await else { return; };
                    if source.current() && opening.try_peek().is_ok_and(|edit| *edit == generation) {
                        surfaces.0.set(Some(Request { owner, binding, mobile: false, anchor: Some(anchor) }));
                    }
                });
            },
            crate::components::desktop::sidebar::icons::Icon { name: "laptop" }
            if offline {
                span { class: "sidebar-machine-offline", aria_hidden: "true" }
            }
            span { class: "ellipsis", "{name}" }
            crate::components::desktop::sidebar::icons::Icon { name: "updown" }
        }
    }
}

/// The machine's saved name, or a plain fallback before it loads.
fn machine_label(name: &str) -> String {
    if name.trim().is_empty() {
        "This machine".into()
    } else {
        name.to_owned()
    }
}

/// Composed beside the profile editor at its existing root-layer host.
#[component]
pub(crate) fn AccountHost(app: Signal<crate::models::AppState>) -> Element {
    let Some(mut surfaces) = try_consume_context::<AccountSurfaces>() else {
        return rsx! {};
    };
    let request = (surfaces.0)();
    let binding = app.read().auth.binding.clone();
    use_effect(use_reactive!(|binding| {
        if surfaces
            .0
            .peek()
            .as_ref()
            .is_some_and(|r| r.binding != binding)
        {
            surfaces.0.set(None);
        }
    }));
    let request = request.filter(|r| r.binding == app.peek().auth.binding);
    rsx! {
        crate::primitives::motion::Presented { open: request.is_some(),
            if let Some(request) = request { AccountSurface { app, request } }
        }
    }
}

#[component]
fn AccountSurface(app: Signal<crate::models::AppState>, request: Request) -> Element {
    let mut surfaces = use_context::<AccountSurfaces>();
    crate::features::back::use_back_handler(move || {
        if surfaces.0.peek().is_none() {
            return false;
        }
        surfaces.0.set(None);
        true
    });
    let username = account_name(app);
    let mobile = request.mobile;
    match (mobile, request.anchor) {
        (false, Some(anchor)) => rsx! {
            MachinePopup { anchor, on_close: move |_| surfaces.0.set(None) }
        },
        _ => rsx! {
            Div { class: "account-machine-layer fixed inset-0 z-[6900]", "data-phone": mobile.to_string(),
                Button { class: "account-machine-backdrop absolute inset-0 size-full cursor-default border-0 bg-[var(--kanto-scrim)]", r#type: "button", tabindex: "-1", aria_hidden: "true",
                    aria_label: "Close machine picker", onclick: move |_| surfaces.0.set(None) }
                Div { id: "machine-picker", class: "account-machine-surface absolute m-auto box-border h-fit overflow-auto rounded-[16px] border border-kanto-border bg-kanto-raised p-[16px] text-kanto-primary", role: "dialog", tabindex: "-1", aria_label: "Choose a machine", aria_modal: "true",
                    onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() {
                        event.prevent_default(); event.stop_propagation(); surfaces.0.set(None);
                    },
                    Div { class: "account-menu-header mx-[8px] mb-[4px] flex min-h-[34px] items-center gap-[8px] border-b border-kanto-border pb-[8px] pt-[4px] text-[13px]",
                        AccountAvatar {}
                        span { class: "min-w-0 flex-1 truncate", title: username.clone(), "{username}" }
                        Button { class: "account-settings-button grid size-[44px] shrink-0 cursor-pointer place-items-center rounded-full border-0 bg-transparent text-kanto-secondary hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-kanto-primary [&_svg]:size-[20px]", aria_label: "Close machine picker", autofocus: true,
                            onclick: move |_| surfaces.0.set(None), IconChevronDown {} }
                    }
                    crate::features::machines::MachinesPanel {}
                    {sign_out()}
                }
            }
        },
    }
}

/// The wide layout's machine menu: a popover above the machine row, the
/// machines first and their actions after a hairline. No title or close button.
#[component]
fn MachinePopup(anchor: Rect, on_close: EventHandler<()>) -> Element {
    let viewport = try_consume_context::<crate::platform::viewport::Viewport>();
    let appearance = try_consume_context::<crate::features::appearance::Appearance>();
    let dimensions = viewport.map(|v| v.0()).unwrap_or((1280.0, 800.0));
    let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
    rsx! {
        Div { class: "account-machine-layer fixed inset-0 z-[6900]", "data-phone": "false",
            Button { class: "account-machine-dismiss absolute inset-0 size-full cursor-default border-0 bg-transparent", r#type: "button", tabindex: "-1", aria_hidden: "true",
                aria_label: "Close machine menu", onclick: move |_| on_close.call(()) }
            Div { id: "machine-picker", class: "machine-popup", role: "menu", tabindex: "-1", aria_label: "Machines",
                style: popup_style(anchor, dimensions, scale),
                onmounted: move |event: MountedEvent| async move { let _ = event.set_focus(true).await; },
                onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() {
                    event.prevent_default(); event.stop_propagation(); on_close.call(());
                },
                crate::features::machines::MachinesPanel { menu: true, on_close }
                Div { class: "popup-separator", role: "separator" }
                {sign_out()}
            }
        }
    }
}

/// Above the anchor, as wide as it (at least 220px), clamped to the window.
fn popup_style(anchor: Rect, viewport: (f64, f64), scale: f64) -> String {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let width = (anchor.w / scale)
        .max(220.0)
        .min((viewport.0 - 16.0).max(0.0));
    let left = (anchor.x / scale).clamp(8.0, (viewport.0 - width - 8.0).max(8.0));
    let top = anchor.y / scale;
    let bottom = (viewport.1 - top + 4.0).max(8.0);
    let room = (top - 12.0).max(0.0);
    format!("left:{left}px;bottom:{bottom}px;width:{width}px;max-height:{room}px")
}

#[component]
fn AccountAvatar() -> Element {
    rsx! { span { class: "account-avatar grid size-[18px] shrink-0 place-items-center overflow-hidden rounded-full bg-kanto-switch text-kanto-secondary [&_svg]:size-[12px]", aria_hidden: "true",
        crate::features::identity::DeviceImage { avatar: crate::features::identity::device_avatar() }
    } }
}

fn sign_out() -> Element {
    #[cfg(target_arch = "wasm32")]
    {
        rsx! { crate::features::browser_identity::SignOut {} }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        rsx! {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // The standalone SSR fixture has no platform sign-out owner.
    pub(crate) const CAN_RENDER_MACHINE_DIALOG: bool = !cfg!(target_arch = "wasm32");

    #[component]
    pub(crate) fn OpenMachineDialog(app: Signal<crate::models::AppState>) -> Element {
        if !CAN_RENDER_MACHINE_DIALOG {
            return rsx! {};
        }
        let owner = dioxus::core::current_scope_id();
        let binding = app.peek().auth.binding.clone();
        use_context_provider(|| {
            AccountSurfaces(Signal::new(Some(Request {
                owner,
                binding,
                mobile: false,
                anchor: None,
            })))
        });
        rsx! { AccountHost { app } }
    }

    #[test]
    fn device_label_wins_then_the_username() {
        assert_eq!(
            display_name(Some("猫 手机".into()), Some("owner-id".into())),
            "猫 手机"
        );
        assert_eq!(
            display_name(Some(" ".into()), Some("alice".into())),
            "alice"
        );
        assert_eq!(display_name(None, None), "Account");
    }

    #[test]
    fn wide_machine_menu_is_a_popover_above_the_row_without_a_title_or_close() {
        fn fixture() -> Element {
            let app = use_signal(crate::models::AppState::default);
            use_context_provider(|| app);
            rsx! { MachinePopup { anchor: Rect { x: 8.0, y: 760.0, w: 280.0, h: 28.0 }, on_close: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("class=\"machine-popup\""));
        assert!(html.contains("left:8px;bottom:44px;width:280px;max-height:748px"));
        assert!(html.contains("role=\"menuitemradio\""));
        assert!(html.contains("This machine"));
        assert!(
            html.contains("quota</button>"),
            "the usage row closes the menu"
        );
        assert!(!html.contains("account-menu-header"));
        assert!(!html.contains("Close machine picker"));
        assert!(!html.contains("Connected machines"));
    }
}
