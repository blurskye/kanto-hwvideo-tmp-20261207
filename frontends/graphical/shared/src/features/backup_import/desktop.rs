//! Backup on the wide layout: export one kind of data, import a file through a
//! preview. The owner's requests stay in the parent; this only draws them.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings::kit::{SkCard, SkIcon, SkRow, SkSection};

fn option(value: &str, label: &str) -> DropdownOption {
    DropdownOption {
        value: value.into(),
        label: label.into(),
    }
}

#[component]
pub(super) fn DesktopBackup(
    app: Signal<AppState>,
    active: bool,
    bots: Vec<Bot>,
    bots_current: bool,
    scope: Signal<String>,
    export_bot_id: Signal<String>,
    import_bot_id: Signal<String>,
    input: Signal<String>,
    import_open: Signal<bool>,
    input_name: Signal<Option<String>>,
    file_reading: Signal<bool>,
    download: Element,
    show_download: bool,
    preview: Signal<Option<ImportPreview>>,
    decisions: Signal<Vec<ImportDecision>>,
    shortcut_preview: Signal<Option<ShortcutPreview>>,
    result: Signal<Option<String>>,
    generation: Signal<u64>,
    busy: Signal<bool>,
    unknown: Signal<bool>,
    current: bool,
    importing_chats: bool,
    export_current: bool,
    set_input: EventHandler<String>,
    shortcuts: bool,
    shortcut_import_pending: Signal<bool>,
    export: EventHandler<MouseEvent>,
    make_preview: EventHandler<MouseEvent>,
    apply: EventHandler<MouseEvent>,
) -> Element {
    let mut filename = use_signal(String::new);
    let transcripts = scope() == "transcripts";
    // A confirmed import closes the dialog and leaves its result on the page.
    use_effect(move || {
        if result().is_some() {
            import_open.set(false);
            filename.set(String::new());
        }
    });
    let mut kinds = vec![
        option("agents", "Agent profiles"),
        option("transcripts", "Bot chats"),
    ];
    if shortcuts {
        kinds.push(option("shortcuts", "Keyboard shortcuts"));
    }
    let bot_options: Vec<_> = std::iter::once(option("", "Choose a bot"))
        .chain(bots.into_iter().map(|bot| option(&bot.id, &bot.name)))
        .collect();
    let blocked = !active || busy() || unknown();
    let export_button = rsx! {
        Button { r#type: "button", class: "sk-btn", disabled: blocked, onclick: move |e| export.call(e),
            SkIcon { name: "download", size: 14 } "Download" }
    };
    let status = result().filter(|_| current);
    let ready = preview().filter(|_| current);
    let shortcut = shortcut_preview();
    let close = move |_| {
        if !busy() && !file_reading() && !shortcut_import_pending() {
            import_open.set(false);
        }
    };
    rsx! {
        style { dangerous_inner_html: crate::features::settings::MACHINE_DATA_STYLE }
        if unknown() {
            SkCard {
                SkRow { title: "The last import wasn't confirmed", icon: "info",
                    end: rsx! { Button { r#type: "button", class: "sk-btn", disabled: !active || busy(), onclick: move |_| import_open.set(true), "Check status" } } }
            }
        }
        SkSection { title: "Backup",
            SkCard {
                SkRow { title: "Export", icon: "download",
                    end: rsx! {
                        div { class: "sk-control",
                            Dropdown { value: scope(), options: kinds, aria_label: "Data",
                                on_change: move |value: String| scope.set(value) }
                        }
                        if !transcripts { {export_button.clone()} }
                    } }
                if transcripts {
                    SkRow { title: "Bot", icon: "bot",
                        end: rsx! {
                            div { class: "sk-control",
                                Dropdown { value: export_bot_id(), options: bot_options.clone(), aria_label: "Bot",
                                    on_change: move |value: String| if bots_current { export_bot_id.set(value); } }
                            }
                            {export_button}
                        } }
                }
                SkRow { title: "Import", icon: "file", meta: "From a Kanto export file", disabled: !active || file_reading(),
                    onclick: move |_| if active && !file_reading() { import_open.set(true) } }
            }
            if let Some(message) = status { p { role: "status", class: "sk-note", "{message}" } }
            if show_download && cfg!(not(target_arch = "wasm32")) {
                p { class: "sk-note", style: "margin-top:8px", {download} }
            }
        }
        if active && import_open() {
            crate::features::dialogs::SettingsDialog { title: "Import", desktop: true, blocked: busy() || file_reading() || shortcut_import_pending(), on_close: close,
                footer: rsx! {
                    span { class: "grow" }
                    Button { r#type: "button", class: "sk-btn", disabled: busy() || file_reading() || shortcut_import_pending(),
                        onclick: move |_| {
                            if !unknown() {
                                set_input.call(String::new());
                                preview.set(None);
                                shortcut_preview.set(None);
                                decisions.set(Vec::new());
                                filename.set(String::new());
                            }
                            import_open.set(false);
                        },
                        if unknown() { "Close" } else { "Cancel" } }
                    if ready.is_some() || shortcut.is_some() || unknown() {
                        Button { r#type: "button", class: "sk-btn primary sk-busy-control",
                            aria_busy: busy() || shortcut_import_pending(),
                            disabled: busy() || !active || (unknown() && ready.is_none()) || shortcut_import_pending() || ready.as_ref().is_some_and(|p| !p.ready(&decisions())) || shortcut.as_ref().is_some_and(|p| p.text != input()),
                            onclick: move |e| apply.call(e),
                            crate::features::settings::kit::BusyLabel { label: if unknown() { "See what was imported" } else { "Import" }, busy: busy() || shortcut_import_pending() }
                        }
                    } else {
                        Button { r#type: "button", class: "sk-btn primary", disabled: busy() || file_reading() || input().is_empty(),
                            onclick: move |e| make_preview.call(e), "Preview" }
                    }
                },
                div { class: "sk-form",
                    div { class: "sk-field", span { "File" }
                        form { class: "sk-file", onsubmit: move |e: FormEvent| e.prevent_default(),
                            input { r#type: "hidden", name: crate::features::attachments::acquisition::RETURN_TICKET, value: input_name() }
                            label { class: "sk-btn sk-file-button", aria_disabled: (busy() || unknown() || file_reading()).to_string(),
                                "Choose file"
                                Input { class: "sr-only", r#type: "file", name: input_name(), accept: ".json,application/json", aria_label: "Import file",
                                    disabled: !active || busy() || unknown() || file_reading() || input_name().is_none(),
                                    onchange: move |event: FormEvent| {
                                        use crate::features::attachments::acquisition;
                                        if !active || busy() || unknown() || file_reading() { return; }
                                        let Some(name) = input_name() else { return; };
                                        let Some(mut files) = acquisition::returned_files(&event, &name) else { return; };
                                        input_name.set(Some(acquisition::input_name()));
                                        if files.is_empty() { return; }
                                        if files.len() != 1 { crate::features::notice::show(app, "Choose one export file."); return; }
                                        let file = files.remove(0);
                                        if file.size() > MAX_BACKUP_BYTES as u64 { crate::features::notice::show(app, super::BACKUP_TOO_LARGE); return; }
                                        let chosen = file.name();
                                        let stamp = RequestStamp::capture(app, generation());
                                        file_reading.set(true);
                                        spawn(async move {
                                            let read = file.read_string().await;
                                            file_reading.set(false);
                                            if !stamp.current(generation()) { return; }
                                            match read {
                                                Ok(text) if text.len() <= MAX_BACKUP_BYTES => {
                                                    set_input.call(text);
                                                    filename.set(chosen);
                                                    preview.set(None);
                                                    shortcut_preview.set(None);
                                                }
                                                _ => crate::features::notice::show(app, "Couldn't read the file as a Kanto export."),
                                            }
                                        });
                                    } }
                            }
                            span { class: "sk-value", if file_reading() { crate::components::shared::loading::LoadingMark { label: "Reading file" } } else if filename().is_empty() { "None" } else { "{filename}" } }
                        }
                    }
                    if importing_chats {
                        div { class: "sk-field", span { "Add chats to" }
                            if busy() || unknown() || file_reading() || !bots_current {
                                span { class: "sk-value",
                                    {bot_options.iter().find(|row| row.value == import_bot_id()).map(|row| row.label.clone()).unwrap_or_else(|| "Choose a bot".into())}
                                }
                            } else {
                                Dropdown { value: import_bot_id(), options: bot_options.clone(), aria_label: "Bot",
                                    on_change: move |value: String| if !busy() && !unknown() && !file_reading() {
                                        import_bot_id.set(value);
                                        preview.set(None);
                                    } }
                            }
                        }
                    }
                    if let Some(value) = shortcut.clone() {
                        SkCard { SkRow { title: "Keyboard shortcuts", icon: "keyboard", meta: "Replaces yours" } }
                        if value.text != input() { p { role: "status", class: "sk-note", "The file changed. Preview again." } }
                    }
                    if let Some(value) = ready.clone() {
                        SkCard {
                            SkRow { title: super::preview_count(value.items, value.messages), icon: "check" }
                            for collision in value.collisions {
                                ImportConflictChoices { collision, decisions, disabled: !active || busy() || unknown() || !value.can_apply }
                            }
                        }
                        if let Some(reason) = value.blocked_reason { p { role: "alert", class: "sk-alert", "{reason}" } }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_backup_exports_and_imports_from_one_card_without_native_select() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            rsx! { BackupImportSettingsPanel { app, active: false, compact: false } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for text in [
            "Backup",
            "Export",
            "Agent profiles",
            "Download",
            "Import",
            "From a Kanto export file",
        ] {
            assert!(html.contains(text), "missing {text}: {html}");
        }
        assert!(!html.contains("<select"), "{html}");
        assert!(!html.contains("Load bots"), "{html}");
    }
}
