//! The mock's PickerRow: a row naming a setting and showing its value. Tapping
//! it opens what it picks: a popover by the row on wide screens, a sheet
//! titled with the label on the phone.
use super::*;
use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
use crate::components::shared::icons::IconClose;
use crate::features::conversations::composer::restore_mounted_focus;
use crate::features::settings::kit::SkIcon;

#[component]
pub(super) fn PickerRow(
    label: &'static str,
    value: String,
    /// Open while true; what it holds closes it by setting it false.
    mut open: Signal<bool>,
    /// The popover's width on wide screens.
    #[props(default = 300.0)]
    width: f64,
    /// Runs as it opens.
    #[props(default)]
    on_open: EventHandler<()>,
    children: Element,
) -> Element {
    let mut trigger = use_signal(|| None::<MountedEvent>);
    // The popover's place in its containing block; None while it is measured.
    let mut place = use_signal(|| None::<String>);
    let mut was_open = use_signal(|| false);
    let gate = use_sheet_gate();
    let wide = crate::routes::use_wide_layout();
    let appearance = try_use_context::<crate::features::appearance::Appearance>();
    // Focus returns to the row however it closed.
    use_effect(move || {
        let now = open();
        if *was_open.peek() != now {
            if !now {
                restore_mounted_focus((*trigger.peek()).clone());
            }
            was_open.set(now);
        }
    });
    let popup = open().then(|| {
        if wide {
            rsx! {
                // The scrim covers the popover's containing block, so the popover is
                // placed against it even under a transformed ancestor.
                Button { r#type:"button", class:"schedule-pop-scrim", tabindex:"-1", aria_label:"Close",
                    onmounted:move |scrim:MountedEvent| {
                        let row = (*trigger.peek()).clone();
                        let scale = appearance.map(|a| (a.scale)()).unwrap_or(1.0);
                        spawn(async move {
                            let rects = match row {
                                Some(row) => (scrim.get_client_rect().await.ok(), row.get_client_rect().await.ok()),
                                None => (None, None),
                            };
                            let style = match rects {
                                (Some(block), Some(row)) => pop_style(
                                    (
                                        (row.origin.x + row.size.width - block.origin.x) / scale,
                                        (row.origin.y - block.origin.y) / scale,
                                        (row.origin.y + row.size.height - block.origin.y) / scale,
                                    ),
                                    (block.size.width / scale, block.size.height / scale),
                                    width,
                                ),
                                _ => format!("left:50%;top:50%;width:{width}px;transform:translate(-50%,-50%)"),
                            };
                            place.set(Some(style));
                        });
                    },
                    onclick:move |_| open.set(false) }
                div { class:"schedule-pop", role:"dialog", aria_label:label, tabindex:"-1",
                    "data-placed":place.read().is_some().to_string(), style:place(),
                    onmounted:move |node:MountedEvent| { spawn(async move { let _ = node.set_focus(true).await; }); },
                    onkeydown:move |event:KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() {
                        event.prevent_default();
                        event.stop_propagation();
                        open.set(false);
                    },
                    {children}
                }
            }
        } else {
            rsx! {
                div { class:"schedule-sheet-host",
                    Sheet { label, gate, on_close:move |_| open.set(false),
                        header { class:"schedule-sheet-head",
                            h2 { "{label}" }
                            Button { r#type:"button", class:"sk-modal-close", aria_label:"Close", onclick:move |_| open.set(false),
                                IconClose {}
                            }
                        }
                        {children}
                    }
                }
            }
        }
    });
    rsx! {
        Button { r#type:"button", class:"schedule-editor-row schedule-picker-row", aria_label:"{label}: {value}",
            aria_haspopup:"dialog", aria_expanded:open(),
            onmounted:move |node:MountedEvent| trigger.set(Some(node)),
            onclick:move |_| {
                on_open.call(());
                place.set(None);
                open.set(true);
            },
            span { "{label}" }
            span { class:"schedule-picker-value", "{value}" SkIcon { name:"right", size:15 } }
        }
        {popup}
    }
}

/// The popover's place, as the mock's PickerRow: right-aligned to the row (its
/// right, top and bottom) inside the block (its width and height), flipped up
/// when there is no room below.
fn pop_style(
    (right, top, bottom): (f64, f64, f64),
    (block_width, block_height): (f64, f64),
    width: f64,
) -> String {
    let left = (right - width - 6.0)
        .min(block_width - width - 12.0)
        .max(12.0);
    let below = block_height - bottom - 16.0;
    let above = top - 16.0;
    let up = below < 280.0 && above > below;
    let edge = if up {
        format!("bottom:{}px", block_height - top + 4.0)
    } else {
        format!("top:{}px", bottom + 4.0)
    };
    let room = f64::max(if up { above } else { below }, 180.0);
    format!("left:{left}px;width:{width}px;{edge};--se-room:{room}px")
}

#[cfg(test)]
mod tests {
    use super::pop_style;

    #[test]
    fn popover_sits_under_the_row_and_flips_up_near_the_bottom() {
        let block = (1200.0, 800.0);
        assert_eq!(
            pop_style((900.0, 100.0, 140.0), block, 280.0),
            "left:614px;width:280px;top:144px;--se-room:644px"
        );
        assert_eq!(
            pop_style((900.0, 660.0, 700.0), block, 280.0),
            "left:614px;width:280px;bottom:144px;--se-room:644px"
        );
        assert_eq!(
            pop_style((100.0, 100.0, 140.0), block, 300.0),
            "left:12px;width:300px;top:144px;--se-room:644px"
        );
    }
}
