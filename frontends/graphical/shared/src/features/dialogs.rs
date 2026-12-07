//! Settings dialogs.
use crate::primitives::controls::{Button, Div, Section};
use dioxus::prelude::*;

/// Uses the shared controls' modal focus trap and restores the opening control on close.
#[component]
pub(crate) fn SettingsDialog(
    title: String,
    #[props(default)] blocked: bool,
    #[props(default)] desktop: bool,
    #[props(default)] sheet: bool,
    #[props(default)] subtitle: String,
    #[props(default)] large: bool,
    #[props(default)] footer: Option<Element>,
    #[props(default)] tabs: Option<Element>,
    on_close: EventHandler<()>,
    children: Element,
) -> Element {
    if desktop || sheet {
        return rsx! {
            crate::features::settings_controls::SettingsModal {
                title, subtitle, large, open: true, compact: sheet, close_disabled: blocked, footer, tabs,
                on_close: move |_| if !blocked { on_close.call(()); },
                {children}
            }
        };
    }
    rsx! {
        Div {
            class: "fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4",
            role: "presentation",
            onclick: move |_| if !blocked { on_close.call(()); },
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default(); event.stop_propagation();
                if !blocked { on_close.call(()); }
            },
            Section {
                class: "kanto-dialog grid gap-3",
                role: "dialog", aria_modal: "true", aria_label: title.clone(),
                onclick: move |event: MouseEvent| event.stop_propagation(),
                Div { class: "flex items-center justify-between gap-3",
                    h2 { class: "kanto-dialog-title", "{title}" }
                    Button { class: "kanto-button", aria_label: "Close", disabled: blocked,
                        onclick: move |_| on_close.call(()), crate::components::shared::icons::LineIcon { size: 14, stroke: 1.8, path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } } }
                }
                {children}
            }
        }
    }
}

#[component]
pub(crate) fn ConfirmSettingsActionDialog(
    title: String,
    description: String,
    #[props(default)] multiline: bool,
    action: String,
    on_cancel: EventHandler<()>,
    on_confirm: EventHandler<()>,
) -> Element {
    rsx! {
        Div {
            class: "fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4",
            role: "presentation",
            tabindex: "-1",
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape { event.prevent_default(); event.stop_propagation(); on_cancel.call(()); },
            onclick: move |_| on_cancel.call(()),
            Section {
                class: "kanto-dialog",
                role: "alertdialog",
                aria_modal: "true",
                aria_labelledby: "settings-confirm-title",
                aria_describedby: "settings-confirm-description",
                onclick: move |event: MouseEvent| event.stop_propagation(),
                h2 { id: "settings-confirm-title", class: "m-0 text-base font-semibold text-kanto-primary", "{title}" }
                p { id: "settings-confirm-description",
                    class: "mb-0 mt-2 text-xs leading-5 text-kanto-muted",
                    class: if multiline { "whitespace-pre-wrap break-words" } else { "" },
                    "{description}"
                }
                Div { class: "mt-5 flex justify-end gap-2",
                    Button {
                        class: "min-h-9 cursor-pointer rounded-lg border border-kanto-border bg-transparent px-3.5 text-xs text-kanto-secondary hover:bg-kanto-hover focus-visible:outline-2 focus-visible:outline-kanto-accent max-[760px]:min-h-11 max-[760px]:text-sm",
                        autofocus: true,
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                    Button {
                        class: "min-h-9 cursor-pointer rounded-lg border border-kanto-danger bg-transparent px-3.5 text-xs font-semibold text-kanto-danger hover:bg-kanto-raised focus-visible:outline-2 focus-visible:outline-kanto-accent max-[760px]:min-h-11 max-[760px]:text-sm",
                        onclick: move |_| on_confirm.call(()),
                        "{action}"
                    }
                }
            }
        }
    }
}
#[component]
pub(crate) fn NoSubagentsDialog(
    on_cancel: EventHandler<()>,
    on_confirm: EventHandler<()>,
) -> Element {
    rsx! {
        Div { class: "fixed inset-0 z-[5000] grid place-items-center bg-[var(--kanto-scrim)] p-4", role: "presentation", tabindex: "-1", onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape { event.prevent_default(); event.stop_propagation(); on_cancel.call(()); }, onclick: move |_| on_cancel.call(()),
            Section { class: "kanto-dialog", role: "alertdialog", aria_modal: "true", aria_labelledby: "no-subagents-title", aria_describedby: "no-subagents-description", onclick: move |event: MouseEvent| event.stop_propagation(),
                h2 { id: "no-subagents-title", class: "m-0 text-base font-semibold text-kanto-primary", "Disable subagents?" }
                p { id: "no-subagents-description", class: "mb-0 mt-2 text-[13px] leading-[1.5] text-kanto-secondary", "No subagent will be enabled, so Kanto Bot won't be able to spawn subagents." }
                Div { class: "mt-5 flex justify-end gap-2",
                    Button { class: "min-h-10 cursor-pointer rounded-lg border border-kanto-border bg-transparent px-3 text-xs font-medium text-kanto-primary hover:bg-kanto-raised focus-visible:outline-2 focus-visible:outline-kanto-accent max-[760px]:min-h-11 max-[760px]:text-sm", autofocus: true, onclick: move |_| on_cancel.call(()), "Keep enabled" }
                    Button { class: "min-h-10 cursor-pointer rounded-lg border border-kanto-danger bg-transparent px-3 text-xs font-semibold text-kanto-danger hover:bg-kanto-raised focus-visible:outline-2 focus-visible:outline-kanto-accent max-[760px]:min-h-11 max-[760px]:text-sm", onclick: move |_| on_confirm.call(()), "Disable anyway" }
                }
            }
        }
    }
}
