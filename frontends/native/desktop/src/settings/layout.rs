//! The settings kit every page draws with, and the spawn-and-apply helper for daemon calls.
//! Sizes are the desktop kit's: hairline cards, 44px rows (56px with a second line), one switch,
//! and controls 28px high. Focus changes a field's border only; nothing draws a ring.

use crate::composer::input::TextInput;
use crate::theme::{px, Theme, RADIUS, RADIUS_PANEL, ROW, TEXT_BASE, TEXT_SMALL};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FontWeight,
    SharedString, Stateful, Window,
};
use kanto_client::connection::ClientError;
use std::rc::Rc;

/// The width of a row's control: a field or a dropdown, and the narrow one for short values.
pub(crate) const CONTROL: f32 = 260.;
pub(crate) const CONTROL_NARROW: f32 = 120.;

/// A bordered group of settings rows, lifted by a 1px shadow.
pub(crate) fn card(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .rounded(px(RADIUS_PANEL))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.08),
            offset: gpui::point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(0.),
        }])
        .overflow_hidden()
}

/// A row title: 14px medium on 20px lines.
pub(crate) const TITLE: f32 = 14.;
/// A row's second line: 12.5px on 16px lines.
pub(crate) const META: f32 = 12.5;

/// An empty list: one quiet line of text in a row.
pub(super) fn empty(text: &str, theme: Theme) -> Div {
    div()
        .min_h(px(44.))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .text_size(px(TEXT_SMALL))
        .text_color(theme.muted)
        .child(div().w_full().min_w_0().child(text.to_owned()))
}

pub(super) fn compact_row(title: &str, meta: &str, control: impl IntoElement, theme: Theme) -> Div {
    let mut label = div().flex().flex_col().child(
        div()
            .text_size(px(TITLE))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(title.to_owned()),
    );
    if !meta.is_empty() {
        label = label.child(
            note(meta.to_owned(), theme)
                .text_size(px(META))
                .line_height(px(16.)),
        );
    }
    div()
        .min_h(px(if meta.is_empty() { 44. } else { 56. }))
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(label)
        .child(control)
}

pub(super) fn compact_section(
    title: &str,
    action: impl IntoElement,
    body: impl IntoElement,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .min_h(px(20.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(section_title(title.to_owned(), theme))
                .child(action),
        )
        .child(body)
}

/// A row's leading icon: a bare 16px glyph in the secondary colour, in the mock's 16px slot.
pub(super) fn row_icon(icon: &'static str, theme: Theme) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(crate::icons::icon(icon, px(16.), theme.secondary))
}

/// The leading tile used by the settings kit's model and proxy rows.
pub(super) fn row_icon_tile(icon: &'static str, theme: Theme) -> Div {
    div()
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(theme.raised)
        .child(crate::icons::icon(icon, px(16.), theme.text))
}

/// The chevron at the end of a row that opens something.
pub(crate) fn chevron(theme: Theme) -> impl IntoElement {
    crate::icons::icon(crate::icons::KIT_RIGHT, px(15.), theme.muted)
}

/// A list row that opens its item's page: its icon, title, line, an optional control and the
/// chevron. The caller adds the click.
pub(super) fn link_row(
    id: impl Into<ElementId>,
    lead: AnyElement,
    title: impl Into<String>,
    meta: impl Into<String>,
    end: Option<AnyElement>,
    last: bool,
    theme: Theme,
) -> Stateful<Div> {
    row(theme, last)
        .id(id)
        .cursor_pointer()
        .hover(move |style| style.bg(theme.hover))
        .active(move |style| style.bg(theme.hover))
        .child(lead)
        .child(row_text(title, meta, theme))
        .children(end)
        .child(chevron(theme))
}

/// The last row of a card, which adds to it.
pub(super) fn add_row(id: &'static str, label: &'static str, theme: Theme) -> Stateful<Div> {
    row(theme, true)
        .id(id)
        .cursor_pointer()
        .hover(move |row| row.bg(theme.hover))
        .text_size(px(TEXT_BASE))
        .text_color(theme.secondary)
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::icons::icon(
                    crate::icons::KIT_PLUS,
                    px(15.),
                    theme.muted,
                )),
        )
        .child(label)
}

/// The one switch: monochrome, 28 by 16, its track filled with the text colour when on.
/// The caller owns its click action.
pub(crate) fn switch(id: impl Into<ElementId>, on: bool, theme: Theme) -> Stateful<Div> {
    #[derive(gpui::IntoElement)]
    struct Thumb {
        id: ElementId,
        on: bool,
        theme: Theme,
    }
    impl RenderOnce for Thumb {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            let state = window.use_keyed_state(self.id, cx, |_, _| {
                crate::motion::Transition::new(if self.on { 12. } else { 0. }, crate::motion::FAST)
                    .with_easing(crate::motion::ease)
            });
            let offset = state.update(cx, |state, _| {
                state.draw(
                    if self.on { 12. } else { 0. },
                    self.theme.motion && !crate::settings::prefs::reduces_motion(),
                    window,
                )
            });
            div()
                .relative()
                .left(px(offset))
                .size(px(12.))
                .rounded_full()
                .bg(if self.on || light(self.theme) {
                    gpui::white()
                } else {
                    self.theme.text
                })
                .when(!self.on && light(self.theme), |thumb| {
                    thumb.shadow(vec![gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.2),
                        offset: gpui::point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                    }])
                })
        }
    }
    let id = id.into();
    div()
        .id(id.clone())
        .w(px(28.))
        .h(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .px(px(2.))
        .rounded_full()
        .bg(if on {
            theme.text
        } else if light(theme) {
            theme.text.opacity(0.22)
        } else {
            theme.line_strong
        })
        .cursor_pointer()
        .child(Thumb { id, on, theme })
}

/// Whether the theme is a light one: light switches and segments draw white thumbs.
pub(crate) fn light(theme: Theme) -> bool {
    theme.bg.l >= 0.5
}

/// The track of a segmented control, 28px high with a hairline inside.
pub(super) fn segments(theme: Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .h(px(ROW))
        .p(px(1.))
        .border_1()
        .border_color(theme.line)
        .rounded(px(RADIUS))
        .bg(if light(theme) {
            theme.row_card
        } else {
            theme.input
        })
}

/// A dialog's or a detail page's confirm button: filled with the text colour.
pub(crate) fn primary_button(
    id: impl Into<ElementId>,
    label: &str,
    theme: Theme,
) -> crate::motion::Feedback {
    crate::motion::feedback(
        bare_button(id, theme),
        theme.text,
        theme.secondary,
        theme.secondary,
        theme.motion,
    )
    .foreground(theme.bg, theme.bg, theme.bg)
    .min_w(px(64.))
    .border_color(theme.text)
    .child(label.to_owned())
}

/// Keep the idle contents in flow so the spinner never changes the button width.
pub(crate) fn pending_content(
    id: impl Into<ElementId>,
    content: impl IntoElement,
    pending: bool,
    ink: gpui::Hsla,
    theme: Theme,
) -> Div {
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .when(pending, |label| label.opacity(0.))
                .child(content),
        )
        .when(pending, |body| {
            body.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::motion::spinner(id, ink, theme.motion)),
            )
        })
}

pub(crate) fn primary_action(
    id: impl Into<ElementId>,
    label: &str,
    pending: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let id = id.into();
    primary_button(id.clone(), "", theme)
        .child(pending_content(
            id,
            label.to_owned(),
            pending,
            theme.bg,
            theme,
        ))
        .when(pending, |button| button.cursor_default())
}

pub(crate) fn outline_action(
    id: impl Into<ElementId>,
    label: &str,
    pending: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let id = id.into();
    outline_button(id.clone(), "", theme)
        .child(pending_content(
            id,
            label.to_owned(),
            pending,
            theme.text,
            theme,
        ))
        .when(pending, |button| button.cursor_default())
}

/// The confirm button while there is nothing to confirm yet: outlined and muted.
pub(crate) fn primary_button_off(
    id: impl Into<ElementId>,
    label: &str,
    theme: Theme,
) -> Stateful<Div> {
    bare_button(id, theme)
        .child(label.to_owned())
        .min_w(px(64.))
        .text_color(theme.muted)
        .cursor_default()
}

/// A quiet action: no border, the secondary colour.
pub(crate) fn ghost_button(
    id: impl Into<ElementId>,
    label: &str,
    theme: Theme,
) -> crate::motion::Feedback {
    button(id, label, theme)
        .border_color(gpui::transparent_black())
        .foreground(theme.secondary, theme.text, theme.text)
}

/// A destructive action: red text, no border. In a dialog's footer it lines up with the body.
pub(crate) fn danger_button(
    id: impl Into<ElementId>,
    label: &str,
    theme: Theme,
) -> crate::motion::Feedback {
    button(id, label, theme)
        .border_color(gpui::transparent_black())
        .foreground(theme.danger, theme.danger, theme.danger)
}

/// A dialog's or a detail page's button row, at the end edge.
pub(crate) fn footer() -> Div {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.))
}

/// A row without an icon in a card whose other rows have one: its title keeps their column.
pub(crate) fn icon_column(row: Div) -> Div {
    row.pl(px(12. + 16. + 12.))
}

/// The common row surface. The last row has no bottom divider.
pub(crate) fn row(theme: Theme, last: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .min_h(px(44.))
        .px(px(12.))
        // The mock's desktop rows: 7px above and below, so a 28px control and the divider
        // fill the 44px row exactly.
        .py(px(7.))
        .when(!last, |s| s.border_b_1().border_color(theme.line))
}

/// A row's title, and its quieter second line when it has one. A second line makes the row
/// 56px high with its padding and divider, as the mock's rows.
pub(crate) fn row_text(title: impl Into<String>, meta: impl Into<String>, theme: Theme) -> Div {
    let meta = meta.into();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .text_size(px(TITLE))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text)
        .child(div().truncate().child(title.into()))
        .when(!meta.is_empty(), |s| {
            s.min_h(px(41.)).child(
                note(meta, theme)
                    .truncate()
                    .text_size(px(META))
                    .line_height(px(16.))
                    .font_weight(FontWeight::NORMAL),
            )
        })
}

/// A section's small label over its card.
pub(super) fn section_title(title: impl Into<SharedString>, theme: Theme) -> Div {
    let title = title.into();
    div()
        .debug_selector({
            let title = title.clone();
            move || format!("settings-section-{title}")
        })
        .text_size(px(TEXT_BASE))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
        .child(title)
}

/// A titled group that follows another one on the page, 32px below it. Pages built with
/// [`page`] use [`titled`] instead and let the page space the groups.
pub(super) fn section(title: &'static str, body: impl IntoElement) -> Div {
    titled(title, None::<Div>, body).mt(px(32.))
}

/// The same group, as the preference pages name it.
/// A titled block of a page laid out with [`page`], which spaces its blocks itself.
pub(super) fn group(title: &'static str, body: impl IntoElement) -> Div {
    titled(title, None::<Div>, body)
}

/// A titled group with something on the right of its label, such as a note or an action.
pub(super) fn titled(
    title: &'static str,
    end: Option<impl IntoElement>,
    body: impl IntoElement,
) -> Div {
    let mut head = div()
        .min_h(px(20.))
        .mb(px(8.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(SectionTitle(title));
    if let Some(end) = end {
        head = head.child(end);
    }
    div().flex().flex_col().child(head).child(body)
}

/// The section label, drawn in the window's theme.
#[derive(IntoElement)]
struct SectionTitle(&'static str);

impl gpui::RenderOnce for SectionTitle {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        section_title(self.0, Theme::for_appearance(window.appearance()))
    }
}

/// A page: its groups 32px apart.
pub(super) fn page() -> Div {
    div().flex().flex_col().gap(px(32.))
}

/// One setting in a section: its name and note on the left, its control on the right.
pub(super) fn fact_row(
    title: &'static str,
    note: &'static str,
    control: impl IntoElement,
    theme: Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .min_h(px(56.))
        .px(px(12.))
        .py(px(7.))
        .border_b_1()
        .border_color(theme.line)
        .child(row_text(title, note, theme))
        .child(control)
}

/// A bordered button: every page-level action, and a dialog's other buttons.
pub(crate) fn outline_button(
    id: impl Into<ElementId>,
    label: &str,
    theme: Theme,
) -> crate::motion::Feedback {
    button(id, label, theme)
}

/// A quiet 28px X that removes the row it ends, such as a grant or a memory.
pub(crate) fn remove_button(id: impl Into<ElementId>, theme: Theme) -> crate::motion::Feedback {
    crate::motion::feedback(
        div()
            .id(id)
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer(),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .focus_outline(theme.secondary)
    .focus_outline_style(1., 2., 6.)
    .colored_child(theme.muted, theme.text, theme.text, move |ink| {
        crate::icons::icon(crate::icons::KIT_X, px(14.), ink).into_any_element()
    })
}

/// An outlined button with a leading 14px icon, such as "Add keybinding".
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon: &'static str,
    label: &str,
    theme: Theme,
) -> Stateful<Div> {
    let button = bare_button(id, theme)
        .gap(px(6.))
        .when(!icon.is_empty(), |s| {
            s.child(crate::icons::icon(icon, px(14.), theme.text))
        });
    if label.is_empty() {
        button.w(px(ROW)).px(px(0.))
    } else {
        button.child(label.to_owned())
    }
}

/// A kit button with a plus icon before its label.
pub(super) fn add_button(
    id: impl Into<ElementId>,
    label: &str,
    enabled: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let base = bare_button(id, theme)
        .gap(px(6.))
        .when(!enabled, |button| button.opacity(0.45).cursor_default());
    let label = label.to_owned();
    button_feedback(base, enabled, theme)
        .child(crate::icons::icon(
            crate::icons::KIT_PLUS,
            px(14.),
            theme.text,
        ))
        .child(
            div()
                .child(label.clone())
                .debug_selector(move || label.clone()),
        )
}

fn button(id: impl Into<ElementId>, label: &str, theme: Theme) -> crate::motion::Feedback {
    button_feedback(bare_button(id, theme), true, theme)
        .when(!label.is_empty(), |button| button.child(label.to_owned()))
}

fn button_feedback(base: Stateful<Div>, enabled: bool, theme: Theme) -> crate::motion::Feedback {
    let clear = gpui::transparent_black();
    let hover = if enabled { theme.hover } else { clear };
    crate::motion::feedback(base, clear, hover, hover, enabled && theme.motion)
        .foreground(theme.text, theme.text, theme.text)
}

fn bare_button(id: impl Into<ElementId>, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(ROW))
        .flex_none()
        .px(px(10.))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(theme.line_strong)
        .text_size(px(TEXT_SMALL))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text)
        .whitespace_nowrap()
        .cursor_pointer()
}

pub(super) use crate::net::run;

/// One stepper button: a small bordered square with a sign.
pub(super) fn step_button(
    id: impl Into<ElementId>,
    label: &'static str,
    theme: Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(ROW))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(theme.line_strong)
        .text_size(px(TEXT_BASE))
        .text_color(theme.secondary)
        .hover(move |style| style.bg(theme.hover).text_color(theme.text))
        .cursor_pointer()
        .child(label)
}

/// One button of a segmented control. The chosen one is raised with a hairline ring.
pub(super) fn segment(
    id: impl Into<ElementId>,
    label: &str,
    selected: bool,
    theme: Theme,
) -> Stateful<Div> {
    segment_base(id, label, selected, theme)
        .when(!selected, |s| {
            s.hover(move |style| style.text_color(theme.text))
        })
        .cursor_pointer()
}

pub(super) fn segment_base(
    id: impl Into<ElementId>,
    label: &str,
    selected: bool,
    theme: Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if selected && !light(theme) {
            theme.line_strong
        } else {
            gpui::transparent_black()
        })
        .when(selected && !light(theme), |s| s.bg(theme.raised))
        // In light, the chosen one is a white thumb with a soft shadow and a faint ring.
        .when(selected && light(theme), |s| {
            s.bg(gpui::white()).shadow(vec![
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.14),
                    offset: gpui::point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                },
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.06),
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                },
            ])
        })
        .text_size(px(TEXT_SMALL))
        .text_color(if selected {
            theme.text
        } else {
            theme.secondary
        })
        .whitespace_nowrap()
        .child(label.to_owned())
}

/// A segmented control from its labels. `choose` gets the index of the button chosen.
pub(super) fn seg<T: 'static>(
    id: &'static str,
    labels: &[&str],
    selected: Option<usize>,
    theme: Theme,
    cx: &mut Context<T>,
    choose: impl Fn(&mut T, usize, &mut Context<T>) + 'static,
) -> Div {
    let choose = Rc::new(choose);
    let mut track = segments(theme);
    for (index, label) in labels.iter().enumerate() {
        let choose = choose.clone();
        track = track.child(
            segment((id, index), label, selected == Some(index), theme)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| choose(this, index, cx))),
        );
    }
    track
}

fn select_chevron_turn(open: bool) -> f32 {
    if open {
        0.5
    } else {
        0.
    }
}

#[derive(IntoElement)]
struct SelectChevron {
    id: &'static str,
    open: bool,
    theme: Theme,
}

impl RenderOnce for SelectChevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let target = select_chevron_turn(self.open);
        let state = window.use_keyed_state((ElementId::from(self.id), "chevron"), cx, |_, _| {
            crate::motion::Transition::new(target, crate::motion::FAST)
                .with_easing(crate::motion::ease)
        });
        let motion = self.theme.motion && !super::prefs::reduces_motion();
        let turn = state.update(cx, |state, _| {
            state.draw(if motion { target } else { 0. }, motion, window)
        });
        gpui::svg()
            .path(crate::icons::KIT_CHEVRON)
            .size(px(14.))
            .flex_none()
            .text_color(self.theme.muted)
            .with_transformation(gpui::Transformation::rotate(gpui::percentage(turn)))
    }
}

/// A dropdown field: the chosen value and a chevron, 28px high, at `width`. While `open`, its
/// options float below it; `choose` gets the index of the one picked, and `toggle` opens or
/// closes the list (a press outside closes it too).
#[allow(clippy::too_many_arguments)]
pub(super) fn select<T: 'static>(
    id: &'static str,
    width: f32,
    options: &[SharedString],
    selected: Option<usize>,
    open: bool,
    disabled: bool,
    theme: Theme,
    cx: &mut Context<T>,
    toggle: impl Fn(&mut T, bool, &mut Context<T>) + Copy + 'static,
    choose: impl Fn(&mut T, usize, &mut Context<T>) + 'static,
) -> AnyElement {
    select_with_hint(
        id,
        width,
        options,
        selected,
        open,
        disabled,
        "",
        None,
        SelectMenu::Floating,
        theme,
        cx,
        toggle,
        choose,
    )
}

pub(super) enum SelectMenu {
    Floating,
    /// A row's fixed-width control, as the mock's 260 px `.sk-control`: the pill is `width`
    /// wide with its chevron at the end.
    Control,
    /// A settings dialog is already deferred; GPUI cannot defer its children again.
    Inline,
    /// A dialog row's picker: the row's grey pill, as wide as its value up to `width`, with
    /// its list in place under it, as `Inline`.
    InlinePill,
}

/// A picker can keep one saved, unselectable value and show a muted empty label.
#[allow(clippy::too_many_arguments)]
pub(super) fn select_with_hint<T: 'static>(
    id: &'static str,
    width: f32,
    options: &[SharedString],
    selected: Option<usize>,
    open: bool,
    disabled: bool,
    placeholder: &str,
    unavailable: Option<usize>,
    presentation: SelectMenu,
    theme: Theme,
    cx: &mut Context<T>,
    toggle: impl Fn(&mut T, bool, &mut Context<T>) + Copy + 'static,
    choose: impl Fn(&mut T, usize, &mut Context<T>) + 'static,
) -> AnyElement {
    let open = open && !disabled;
    let current = selected
        .and_then(|index| options.get(index))
        .cloned()
        .unwrap_or_else(|| placeholder.to_owned().into());
    let normal = if open {
        theme.hover
    } else {
        gpui::transparent_black()
    };
    // In a row the picker is a compact grey pill as wide as its value; in a dialog's form it is
    // a bordered field at `width`.
    let field = matches!(presentation, SelectMenu::Inline);
    let control = matches!(presentation, SelectMenu::Control);
    let pill = theme.text.opacity(0.045);
    let normal = if field {
        normal
    } else if open {
        theme.text.opacity(0.08)
    } else {
        pill
    };
    let hover = if disabled {
        normal
    } else if field {
        theme.hover
    } else {
        theme.text.opacity(0.08)
    };
    let trigger = crate::motion::feedback(
        div()
            .id(id)
            .when(field, |s| {
                s.w(px(width))
                    .h(px(36.))
                    .justify_between()
                    .gap(px(8.))
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(theme.line_strong)
            })
            .when(!field, |s| {
                s.flex_none()
                    .when(control, |s| s.w(px(width)).justify_between())
                    .when(!control, |s| s.max_w(px(width)))
                    .h(px(ROW))
                    .gap(px(6.))
                    .rounded(px(7.))
            })
            .pl(px(10.))
            .pr(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .text_size(px(TEXT_BASE))
            .text_color(theme.text)
            .when(disabled, |s| {
                s.opacity(0.45)
                    .cursor(gpui::CursorStyle::OperationNotAllowed)
            })
            .when(!disabled, |s| s.cursor_pointer()),
        normal,
        hover,
        hover,
        theme.motion,
    )
    .when(!disabled, |s| s.focus_border(theme.secondary))
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        if !disabled {
            toggle(this, !open, cx);
        }
    }))
    .child(
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .when(selected.is_none(), |s| s.text_color(theme.muted))
            .child(current),
    )
    .child(SelectChevron { id, open, theme });
    let menu = open.then(|| {
        let choose = Rc::new(choose);
        let mut menu = crate::dropdown::surface(theme)
            .id((id, usize::MAX))
            .min_w(px(width))
            .max_h(px(240.))
            .overflow_y_scroll();
        for (index, label) in options.iter().enumerate() {
            if unavailable == Some(index) {
                menu = menu.child(
                    crate::dropdown::item(theme)
                        .opacity(0.45)
                        .cursor_default()
                        .child(crate::dropdown::label(label.clone(), None, theme))
                        .when(selected == Some(index), |s| {
                            s.child(crate::dropdown::row_check(theme))
                        }),
                );
                continue;
            }
            let choose = choose.clone();
            let mut item = crate::dropdown::row((id, index), theme)
                .child(crate::dropdown::label(label.clone(), None, theme))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    toggle(this, false, cx);
                    choose(this, index, cx);
                }));
            if selected == Some(index) {
                item = item.child(crate::dropdown::row_check(theme));
            }
            menu = menu.child(item);
        }
        menu.into_any_element()
    });
    let pill = matches!(presentation, SelectMenu::InlinePill);
    match presentation {
        SelectMenu::Floating | SelectMenu::Control => crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(move |this, _, _, cx| toggle(this, false, cx)),
        ),
        SelectMenu::Inline | SelectMenu::InlinePill => div()
            .id((id, 0_u32))
            .flex()
            .flex_col()
            .when(pill, |root| root.items_end())
            .gap(px(4.))
            .child(trigger)
            .when_some(menu, |root, menu| {
                root.child(menu)
                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| toggle(this, false, cx)))
            })
            .into_any_element(),
    }
}

#[cfg(test)]
mod select_tests {
    use super::*;

    #[test]
    fn chevron_turn_is_zero_closed_and_half_a_turn_open() {
        assert_eq!(select_chevron_turn(false), 0.);
        assert_eq!(select_chevron_turn(true), 0.5);
    }

    #[gpui::test]
    fn disabled_select_does_not_open_on_click(cx: &mut gpui::TestAppContext) {
        struct Picker(bool);
        impl Render for Picker {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                select(
                    "disabled-select",
                    120.,
                    &["One".into()],
                    Some(0),
                    self.0,
                    true,
                    Theme::for_appearance(window.appearance()),
                    cx,
                    |this, open, cx| {
                        this.0 = open;
                        cx.notify();
                    },
                    |_, _, _| {},
                )
            }
        }
        let (picker, cx) = cx.add_window_view(|_, _| Picker(false));
        cx.simulate_click(gpui::point(px(60.), px(14.)), gpui::Modifiers::default());
        picker.read_with(cx, |picker, _| assert!(!picker.0));
    }
}

/// A single-line field: 36px high in a hairline border, the text at the base size.
pub(crate) fn input_box(input: Entity<TextInput>, theme: Theme) -> Div {
    div()
        .h(px(36.))
        .px(px(10.))
        .flex()
        .items_center()
        .overflow_hidden()
        .border_1()
        .border_color(theme.line_strong)
        .rounded(px(RADIUS))
        .text_size(px(TEXT_BASE))
        .child(input)
}

/// A settings search: a 32px box with the search icon before the text, like the mock's SearchField.
pub(crate) fn search_box(input: Entity<TextInput>, theme: Theme) -> Div {
    div()
        .h(px(32.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(theme.line_strong)
        .rounded(px(RADIUS))
        .text_size(px(TEXT_BASE))
        .child(crate::icons::icon(
            crate::icons::KIT_SEARCH,
            px(14.),
            theme.muted,
        ))
        .child(div().flex_1().min_w_0().child(input))
}

/// A taller field for longer text. The text component fills the box, so a click anywhere in it
/// focuses the text.
pub(super) fn tall_box(input: Entity<TextInput>, theme: Theme) -> Div {
    div()
        .min_h(px(96.))
        .h(px(140.))
        .px(px(10.))
        .py(px(6.))
        .border_1()
        .border_color(theme.line_strong)
        .rounded(px(RADIUS))
        .text_size(px(TEXT_BASE))
        .child(input)
}

/// A single-line field at a fixed width, inside a form's border.
pub(super) fn input_at(input: Entity<TextInput>, theme: Theme, width: f32) -> Div {
    div().w(px(width)).child(input_box(input, theme))
}

/// What a failed change says, in words the person can act on.
pub(super) fn change_failure(error: ClientError) -> String {
    match error {
        ClientError::Conflict => "the item changed elsewhere. Reload and try again".to_owned(),
        ClientError::InvalidRequest => "the change was not accepted".to_owned(),
        other => other.to_string(),
    }
}

/// The label above a Field: 13px medium in the muted colour, 6px over its input.
pub(crate) fn field_label(label: impl Into<SharedString>, theme: Theme) -> Div {
    div()
        .text_size(px(TEXT_BASE))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.muted)
        .child(label.into())
}

/// A line of small text in the muted colour.
pub(super) fn note(text: impl IntoElement, theme: Theme) -> Div {
    div()
        .text_size(px(TEXT_SMALL))
        .line_height(px(18.))
        .text_color(theme.muted)
        .child(text)
}

/// A line that reports a failure, in the danger colour.
pub(super) fn alert(text: String, theme: Theme) -> Div {
    div()
        .text_size(px(TEXT_SMALL))
        .text_color(theme.danger)
        .child(text)
}

/// A name on the left and its control on the right.
pub(super) fn labelled(name: impl IntoElement, control: impl IntoElement, theme: Theme) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .min_h(px(ROW))
        .gap(px(12.))
        .child(
            div()
                .text_size(px(TEXT_BASE))
                .text_color(theme.text)
                .child(name),
        )
        .child(control)
}

/// An On and an Off choice, the current one filled.
pub(super) fn on_off(
    id: (&'static str, usize),
    current: bool,
    theme: Theme,
    on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    off: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    segments(theme)
        .child(segment((id.0, id.1 * 2), "On", current, theme).on_click(on))
        .child(segment((id.0, id.1 * 2 + 1), "Off", !current, theme).on_click(off))
}

/// The shortcut controls inherit the mock's 120ms CSS ease colour transition.
#[derive(IntoElement)]
pub(super) struct ShortcutFeedback {
    element: Stateful<Div>,
    normal: gpui::Hsla,
    hover: gpui::Hsla,
    foreground: Option<(gpui::Hsla, gpui::Hsla)>,
}
impl ShortcutFeedback {
    pub(super) fn foreground(mut self, normal: gpui::Hsla, hover: gpui::Hsla) -> Self {
        self.foreground = Some((normal, hover));
        self
    }
    pub(super) fn disabled(mut self) -> Self {
        self.hover = self.normal;
        self.element = self.element.tab_stop(false).cursor_default();
        self
    }
}
pub(super) fn shortcut_feedback(
    element: Stateful<Div>,
    normal: gpui::Hsla,
    hover: gpui::Hsla,
) -> ShortcutFeedback {
    // The mock has no distinct pressed colour: a press keeps its hover look.
    ShortcutFeedback {
        element: element.hover(|s| s).active(|s| s).cursor_pointer(),
        normal,
        hover,
        foreground: None,
    }
}
impl gpui::InteractiveElement for ShortcutFeedback {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.element.interactivity()
    }
}
impl gpui::StatefulInteractiveElement for ShortcutFeedback {}
impl gpui::Styled for ShortcutFeedback {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.element.style()
    }
}
impl gpui::ParentElement for ShortcutFeedback {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.element.extend(elements);
    }
}
impl gpui::RenderOnce for ShortcutFeedback {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        struct State {
            hovered: bool,
            color: crate::motion::ColorTransition,
            foreground: crate::motion::ColorTransition,
        }
        let id = gpui::Element::id(&self.element).unwrap();
        let state = window.use_keyed_state(id, cx, |_, _| State {
            hovered: false,
            foreground: crate::motion::ColorTransition::new(
                std::time::Duration::from_millis(120),
                crate::motion::ease,
            ),
            color: crate::motion::ColorTransition::new(
                std::time::Duration::from_millis(120),
                crate::motion::ease,
            ),
        });
        let color = state.update(cx, |state, _| {
            state.color.draw(
                if state.hovered {
                    self.hover
                } else {
                    self.normal
                },
                !super::prefs::reduces_motion(),
                window,
            )
        });
        if let Some((normal, hover)) = self.foreground {
            let color = state.update(cx, |state, _| {
                state.foreground.draw(
                    if state.hovered { hover } else { normal },
                    !super::prefs::reduces_motion(),
                    window,
                )
            });
            self.element = self.element.text_color(color);
        }
        self.element.bg(color).on_hover(move |hovered, _, cx| {
            state.update(cx, |state, cx| {
                state.hovered = *hovered;
                cx.notify();
            });
        })
    }
}
