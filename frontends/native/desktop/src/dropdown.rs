//! Floating menus, drawn the way the web app's dropdowns are: over the content,
//! beside their trigger, at their own width. A menu takes no room in the layout,
//! so opening it never moves the composer or the transcript.

use crate::single_line::SingleLine;
use crate::theme::{px, Theme, MENU_RADIUS, ROW, TEXT_BASE, TEXT_SMALL};
use gpui::{
    anchored, canvas, deferred, div, hsla, point, prelude::*, AnchoredPositionMode, AnyElement,
    App, Bounds, BoxShadow, Corner, Div, IntoElement, MouseButton, MouseDownEvent, Pixels,
    RenderOnce, SharedString, Window,
};
use std::{cell::Cell, rc::Rc};

/// Where a menu opens from its trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Above the trigger, lined up with its start edge or, when `end`, its end edge.
    Above { end: bool },
    /// Below the trigger, lined up with its start edge or, when `end`, its end edge.
    Below { end: bool },
}

/// The mock's `--menu-row-radius`.
pub const MENU_ROW_RADIUS: f32 = 7.;

/// Larger than any window, so the backdrop catches every press outside the menu.
const BACKDROP: f32 = 16_384.;

/// Stacking order of a menu's backdrop and the menu over it.
const BACKDROP_LAYER: usize = 1;
const MENU_LAYER: usize = 2;

/// Where a menu that a [`crate::motion::Presence`] drives is in its pop: how far in it is, how far
/// it travels, and whether it is leaving. A leaving menu is still drawn but takes no clicks, and
/// its backdrop is gone, so a click outside reaches the page at once (the mock's
/// `pointer-events: none` while it fades out).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuMotion {
    pub progress: f32,
    pub y: f32,
    pub leaving: bool,
}

/// Draws `trigger`. While `menu` is `Some`, the menu is drawn over the content
/// beside the trigger, above a backdrop. A press on the backdrop calls
/// `dismiss`, including a press on the trigger, which is how the web closes it.
/// It pops in as every overlay does; it disappears at once when closed.
pub fn floating(
    trigger: impl IntoElement,
    menu: Option<AnyElement>,
    placement: Placement,
    gap: Pixels,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    floating_menu(trigger, menu, None, placement, gap, dismiss)
}

/// A menu with its exit too: the owner keeps passing the menu while `motion` says it is leaving.
pub fn floating_with(
    trigger: impl IntoElement,
    menu: Option<AnyElement>,
    motion: Option<MenuMotion>,
    placement: Placement,
    gap: Pixels,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    floating_menu(trigger, menu, motion, placement, gap, dismiss)
}

fn floating_menu(
    trigger: impl IntoElement,
    menu: Option<AnyElement>,
    motion: Option<MenuMotion>,
    placement: Placement,
    gap: Pixels,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let root = div().relative().child(trigger);
    let leaving = motion.is_some_and(|motion| motion.leaving);
    match menu {
        None => root.into_any_element(),
        Some(menu) => root
            .child(
                anchor(placement)
                    .when(!leaving, |anchor| anchor.child(backdrop(dismiss)))
                    .child(deferred(placed(placement, gap, menu, motion)).priority(MENU_LAYER)),
            )
            .into_any_element(),
    }
}

/// A zero-size point on the trigger's edge that the menu is anchored to. It sits
/// in the trigger's own box, so the trigger's size never changes.
fn anchor(placement: Placement) -> Div {
    let anchor = div().absolute().w_0().h_0();
    match placement {
        Placement::Above { end } => {
            let anchor = anchor.top_0();
            if end {
                anchor.right_0()
            } else {
                anchor.left_0()
            }
        }
        Placement::Below { end } => {
            let anchor = anchor.bottom_0();
            if end {
                anchor.right_0()
            } else {
                anchor.left_0()
            }
        }
    }
}

/// The menu itself, placed at the anchor with the web's gap. Corners follow the
/// side the menu opens to, so its near edge touches the gap.
/// Room a scrolling menu's clip leaves around the surface, so its rounded corners and shadow
/// are not cut off. The anchor offset takes it back, so the surface sits where it would without.
const SHADOW_ROOM: f32 = 12.;

fn placed(
    placement: Placement,
    gap: Pixels,
    menu: AnyElement,
    motion: Option<MenuMotion>,
) -> impl IntoElement {
    let room = px(SHADOW_ROOM);
    let (corner, offset) = match placement {
        Placement::Above { end: false } => (Corner::BottomLeft, point(-room, room - gap)),
        Placement::Above { end: true } => (Corner::BottomRight, point(room, room - gap)),
        Placement::Below { end: false } => (Corner::TopLeft, point(-room, gap - room)),
        Placement::Below { end: true } => (Corner::TopRight, point(room, gap - room)),
    };
    let surface = FloatingSurface { menu };
    // The mock's pop: a menu that opens upward rises into place, one that drops down falls.
    let travel = if matches!(placement, Placement::Below { .. }) {
        crate::motion::POP_DROP
    } else {
        crate::motion::POP_RISE
    };
    let menu = match motion {
        None => crate::motion::pop("dropdown-enter", travel, surface),
        Some(motion) => {
            let y = if matches!(placement, Placement::Below { .. }) {
                -motion.y.abs()
            } else {
                motion.y.abs()
            };
            crate::motion::popped(surface, motion.progress, y)
                // A leaving menu takes no clicks: a cover over it catches them.
                .when(motion.leaving, |surface| {
                    surface.child(div().absolute().inset_0().occlude())
                })
                .into_any_element()
        }
    };
    anchored().anchor(corner).offset(offset).child(menu)
}

#[derive(IntoElement)]
struct FloatingSurface {
    menu: AnyElement,
}

impl RenderOnce for FloatingSurface {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let viewport = window.viewport_size();
        let room = px(SHADOW_ROOM * 2.);
        div()
            .id("floating-surface")
            .max_w((viewport.width - px(8.) + room).max(px(1.)))
            .max_h((viewport.height - px(8.) + room).max(px(1.)))
            .p(px(SHADOW_ROOM))
            .overflow_x_scroll()
            .overflow_y_scroll()
            .child(self.menu)
    }
}

/// The window-sized layer under a menu. It is transparent and blocks the press
/// from reaching whatever is underneath.
fn backdrop(
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    deferred(
        anchored()
            .position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.), px(0.)))
            .child(
                div()
                    .w(px(BACKDROP))
                    .h(px(BACKDROP))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, dismiss),
            ),
    )
    .priority(BACKDROP_LAYER)
}

/// Records where an element was painted, in window pixels. A trigger uses it to
/// decide whether its menu fits below it or has to open above.
pub fn measure(cell: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h_full()
        .child(canvas(
            |_, _, _| {},
            move |bounds, _, _, _| cell.set(Some(bounds)),
        ))
}

/// The surface every menu, popover and picker sits on: the mock's `--menu-bg` (the raised fill)
/// with a hairline, the menu radius and a soft two-layer shadow, 4px inside.
pub fn surface(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(px(MENU_RADIUS))
        .border_1()
        .border_color(theme.line)
        .bg(theme.raised)
        .text_color(theme.text)
        .text_size(px(TEXT_BASE))
        .shadow(vec![
            BoxShadow {
                color: hsla(0., 0., 0., 0.12),
                offset: point(px(0.), px(1.)),
                blur_radius: px(2.),
                spread_radius: px(0.),
            },
            // Offset plus blur stays within SHADOW_ROOM: a scrolling menu clips at that margin,
            // and a wider shadow showed as a hard grey box around the menu.
            BoxShadow {
                color: hsla(0., 0., 0., 0.16),
                offset: point(px(0.), px(3.)),
                blur_radius: px(9.),
                spread_radius: px(0.),
            },
        ])
        .occlude()
}

/// One 28px menu row: icon, label, then a check or value at the right. It lights on hover.
pub fn row(id: impl Into<gpui::ElementId>, theme: Theme) -> crate::motion::Feedback {
    crate::motion::feedback(
        div().id(id),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .foreground(theme.text, theme.text, theme.text)
    .debug_selector(|| "menu-row".into())
    .flex_none()
    .w_full()
    .h(px(ROW))
    .flex()
    .flex_row()
    .items_center()
    .gap(px(8.))
    .px(px(8.))
    .rounded(px(MENU_ROW_RADIUS))
    .text_color(theme.text)
    .text_size(px(TEXT_BASE))
    .whitespace_nowrap()
    .cursor_pointer()
    .focus_hover()
}

/// A row that shows something without acting on it: the menu row's size and spacing, no hover.
pub fn item(theme: Theme) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(ROW))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .text_color(theme.text)
        .text_size(px(TEXT_BASE))
        .whitespace_nowrap()
}

/// A small mono caps label over a group of rows.
pub fn section(title: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .pt(px(8.))
        .px(px(8.))
        .pb(px(4.))
        .font_family(theme.mono)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_size(px(10.))
        .line_height(px(16.))
        .text_color(theme.muted)
        .child(title.to_uppercase())
}

/// A row's leading 14px icon, in the muted colour.
pub fn row_icon(path: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .child(crate::icons::icon(path, px(14.), theme.muted))
}

/// The check at the right of the chosen row.
pub fn row_check(theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .ml_auto()
        .child(crate::icons::icon(crate::icons::CHECK, px(14.), theme.text))
}

/// The name and a quieter hint on one line. The hint gives way first.
pub fn label(name: impl Into<SharedString>, hint: Option<SharedString>, theme: Theme) -> Div {
    let label = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_row()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .max_w_full()
                .single_line()
                .child(name.into()),
        );
    match hint {
        None => label,
        Some(hint) => label.child(
            div()
                .flex_1()
                .min_w_0()
                .single_line()
                .text_size(px(TEXT_SMALL))
                .text_color(theme.muted)
                .child(hint),
        ),
    }
}

/// A hairline between groups of rows, edge to edge across the surface.
pub fn separator(theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .h(px(1.))
        .my(px(4.))
        .mx(px(-4.))
        .bg(theme.line)
}

/// The search field at the top of a menu: a row-high strip with a hairline under it.
pub fn search(field: impl IntoElement, theme: Theme) -> impl IntoElement {
    div()
        .flex_none()
        .h(px(ROW))
        .mt(px(-4.))
        .mx(px(-4.))
        .mb(px(4.))
        .px(px(12.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.line)
        .text_color(theme.muted)
        .child(crate::icons::icon(
            crate::icons::SEARCH,
            px(14.),
            theme.muted,
        ))
        .child(div().flex_1().min_w_0().text_color(theme.text).child(field))
}
