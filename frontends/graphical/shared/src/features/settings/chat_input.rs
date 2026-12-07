//! App › Chat on the wide layout, and the phone's chat rows: General's Chat
//! card and Appearance's Tool calls. Device choices use the preference consumers.
use super::general::{DeviceLoadFeedback, DeviceSaveFeedback};
use crate::features::conversations::state::{ToolCallDisplay, ToolStatus};
use crate::{
    features::{
        appearance::{Appearance, Setting},
        device_preferences::{Change, DeviceConsumers, DeviceExperience, DeviceSetting},
    },
    models::AppState,
    primitives::controls::Section,
};
use dioxus::prelude::*;
use kanto_contracts::device_preferences::{
    ChatPreferences, CodemodeCallView, SendShortcut, ThinkingView, ToolCallView,
};
use kanto_contracts::tools::{ToolPresentation, ToolPresentationKind};

const SENDS: [SendShortcut; 2] = [SendShortcut::Enter, SendShortcut::ControlEnter];
/// The views in the order the segments name them: Compact, Minimal, Full.
const TOOLS: [ToolCallView; 3] = [
    ToolCallView::Compressed,
    ToolCallView::Minimal,
    ToolCallView::Full,
];
const THINKING: [ThinkingView; 3] = [
    ThinkingView::Compressed,
    ThinkingView::Compact,
    ThinkingView::Full,
];
const VIEWS: [&str; 3] = ["Compact", "Minimal", "Full"];
const SCRIPTS: [CodemodeCallView; 2] = [CodemodeCallView::Script, CodemodeCallView::Tools];

fn save_chat(app: Signal<AppState>, device: DeviceExperience, edit: &dyn Fn(&mut ChatPreferences)) {
    let mut next = device.value.peek().chat;
    edit(&mut next);
    device.change(app, device.value.peek().revision, Change::Chat(next));
}

/// App › Chat: the composer, then how tool calls read on this device.
#[component]
pub(crate) fn DesktopChatPanel(app: Signal<AppState>) -> Element {
    use super::kit::{SkCard, SkPage, SkRow, SkSection, SkSeg, SkSwitch};
    let device = try_consume_context::<DeviceExperience>();
    let consumers = try_consume_context::<DeviceConsumers>().unwrap_or_default();
    let appearance = try_consume_context::<Appearance>();
    let feedback = crate::features::notice::use_notices();
    let composer = appearance.is_some();
    let bottom = appearance
        .and_then(|a| a.value().composer_bottom)
        .unwrap_or_else(|| app.read().chat.composer_stick_to_bottom);
    let look_busy = appearance.is_none_or(|a| !(a.ready)() || (a.saving)());
    let chat = device.map(|d| d.value().chat);
    let busy = device.is_none_or(|d| !(d.ready)() || (d.saving)());
    let save = move |edit: &dyn Fn(&mut ChatPreferences)| {
        if let Some(device) = device {
            save_chat(app, device, edit);
        }
    };
    let has_composer =
        composer || chat.is_some() && (consumers.send_shortcut || consumers.paste_attachments);
    rsx! {
        SkPage { label: "Chat",
            if let Some(device) = device { DeviceLoadFeedback { app, device } }
            if has_composer {
                SkSection { title: "Composer",
                    SkCard {
                        if let Some(chat) = chat.filter(|_| consumers.send_shortcut) {
                            SkRow { title: "Send with",
                                end: rsx! { SkSeg { label: "Send with", labels: vec!["Enter", "Ctrl+Enter"], disabled: busy,
                                    selected: SENDS.iter().position(|send| *send == chat.send_shortcut),
                                    on_change: move |index: usize| save(&|next| next.send_shortcut = SENDS[index]) } }
                            }
                            if let Some(device) = device { DeviceSaveFeedback { app, device, setting: DeviceSetting::SendShortcut } }
                        }
                        if let Some(chat) = chat.filter(|_| consumers.paste_attachments) {
                            SkRow { title: "Paste files as attachments",
                                end: rsx! { SkSwitch { label: "Paste files as attachments", value: chat.paste_attachments, disabled: busy,
                                    on_change: move |value: bool| save(&|next| next.paste_attachments = value) } }
                            }
                            if let Some(device) = device { DeviceSaveFeedback { app, device, setting: DeviceSetting::PasteAttachments } }
                        }
                        if composer {
                            SkRow { title: "Composer at the bottom",
                                end: rsx! { SkSwitch { label: "Composer at the bottom", value: bottom, disabled: look_busy,
                                    on_change: move |value: bool| if let Some(owner) = appearance {
                                        let mut next = owner.value();
                                        next.composer_bottom = Some(value);
                                        owner.change(next, feedback, Setting::ComposerBottom);
                                    } } }
                            }
                        }
                    }
                }
            }
            if let Some(device) = device {
                if consumers.tool_calls || consumers.thinking || consumers.codemode_calls {
                    ToolViews { app, device, tool_calls: consumers.tool_calls, thinking: consumers.thinking, codemode_calls: consumers.codemode_calls }
                }
            }
        }
    }
}

/// Show tool calls, thinking and scripts, over a live preview of the choice.
#[component]
fn ToolViews(
    app: Signal<AppState>,
    device: DeviceExperience,
    tool_calls: bool,
    thinking: bool,
    codemode_calls: bool,
) -> Element {
    use super::kit::{SkRow, SkSection, SkSeg};
    let chat = device.value().chat;
    let busy = !(device.ready)() || (device.saving)();
    rsx! {
        SkSection { title: "Tool calls",
            div { class: "sk-card",
                if tool_calls {
                    SkRow { title: "Show tool calls",
                        end: rsx! { SkSeg { label: "Tool calls", labels: VIEWS.to_vec(), disabled: busy,
                            selected: TOOLS.iter().position(|view| *view == chat.tool_calls),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.tool_calls = TOOLS[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::ToolCalls }
                }
                if thinking {
                    SkRow { title: "Show thinking",
                        end: rsx! { SkSeg { label: "Thinking", labels: VIEWS.to_vec(), disabled: busy,
                            selected: THINKING.iter().position(|view| *view == chat.thinking),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.thinking = THINKING[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::Thinking }
                }
                if codemode_calls {
                    SkRow { title: "Show scripts as",
                        end: rsx! { SkSeg { label: "Show scripts as", labels: vec!["Script", "Tools"], disabled: busy,
                            selected: SCRIPTS.iter().position(|view| *view == chat.codemode_calls),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.codemode_calls = SCRIPTS[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::CodemodeCalls }
                }
                if tool_calls {
                    div { class: "sk-tool-preview settings-tool-preview", aria_label: "Tool calls preview", inert: "true",
                        crate::features::conversations::transcript::ToolViewPreview { app, calls: preview_calls(), script: preview_script() }
                    }
                }
            }
        }
    }
}

/// Phone › General › Chat: pasting files and what the transcript shows.
/// A touch keyboard's Enter adds a line, so the send shortcut is wide only.
#[component]
pub(super) fn PhoneChatCard(app: Signal<AppState>) -> Element {
    use super::kit::{SkRow, SkSwitch};
    let device = try_consume_context::<DeviceExperience>();
    let consumers = try_consume_context::<DeviceConsumers>().unwrap_or_default();
    let chat = device.map(|d| d.value().chat);
    let busy = device.is_none_or(|d| !(d.ready)() || (d.saving)());
    rsx! {
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Chat",
            h2 { "Chat" }
            if let Some(device) = device { DeviceLoadFeedback { app, device, compact: true } }
            div { class: "phone-settings-card",
                if let (Some(device), Some(chat)) = (device, chat.filter(|_| consumers.paste_attachments)) {
                    SkRow { title: "Paste files as attachments", icon: "attach",
                        end: rsx! { SkSwitch { label: "Paste files as attachments", value: chat.paste_attachments, disabled: busy,
                            on_change: move |value: bool| save_chat(app, device, &|next| next.paste_attachments = value) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::PasteAttachments, compact: true }
                }
                crate::features::developer::PhoneVisibilityRows {}
            }
        }
    }
}

/// Phone › Appearance › Tool calls: the same three choices and preview.
#[component]
pub(super) fn PhoneToolViews(app: Signal<AppState>) -> Element {
    use super::kit::{SkRow, SkSeg};
    let Some(device) = try_consume_context::<DeviceExperience>() else {
        return rsx! {};
    };
    let consumers = try_consume_context::<DeviceConsumers>().unwrap_or_default();
    if !(consumers.tool_calls || consumers.thinking || consumers.codemode_calls) {
        return rsx! {};
    }
    let chat = device.value().chat;
    let busy = !(device.ready)() || (device.saving)();
    rsx! {
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Tool calls",
            h2 { "Tool calls" }
            div { class: "phone-settings-card",
                if consumers.tool_calls {
                    SkRow { title: "Show tool calls",
                        end: rsx! { SkSeg { label: "Tool calls", labels: VIEWS.to_vec(), disabled: busy,
                            selected: TOOLS.iter().position(|view| *view == chat.tool_calls),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.tool_calls = TOOLS[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::ToolCalls, compact: true }
                }
                if consumers.thinking {
                    SkRow { title: "Show thinking",
                        end: rsx! { SkSeg { label: "Thinking", labels: VIEWS.to_vec(), disabled: busy,
                            selected: THINKING.iter().position(|view| *view == chat.thinking),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.thinking = THINKING[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::Thinking, compact: true }
                }
                if consumers.codemode_calls {
                    SkRow { title: "Show scripts as",
                        end: rsx! { SkSeg { label: "Show scripts as", labels: vec!["Script", "Tools"], disabled: busy,
                            selected: SCRIPTS.iter().position(|view| *view == chat.codemode_calls),
                            on_change: move |index: usize| save_chat(app, device, &|next| next.codemode_calls = SCRIPTS[index]) } }
                    }
                    DeviceSaveFeedback { app, device, setting: DeviceSetting::CodemodeCalls, compact: true }
                }
                if consumers.tool_calls {
                    div { class: "sk-tool-preview", aria_label: "Tool calls preview", inert: "true",
                        crate::features::conversations::transcript::ToolViewPreview { app, calls: preview_calls(), script: preview_script() }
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
    fn phone_chat_card_lists_the_mock_rows_only() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            crate::features::device_preferences::provide(app);
            use_context_provider(|| DeviceConsumers {
                paste_attachments: true,
                ..Default::default()
            });
            rsx! { PhoneChatCard { app } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let order = [
            "Paste files as attachments",
            "Response stats",
            "Context sent to the model",
        ];
        let at: Vec<_> = order
            .iter()
            .map(|label| {
                html.find(label)
                    .unwrap_or_else(|| panic!("{label}: {html}"))
            })
            .collect();
        assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{html}");
        for gone in [
            "Send with",
            "Expand reasoning",
            "Allow app copy actions",
            "Developer mode",
        ] {
            assert!(!html.contains(gone), "{gone}: {html}");
        }
    }

    #[test]
    fn only_the_changed_view_offers_to_check_an_unconfirmed_save() {
        fn scene() -> Element {
            let app = use_signal(AppState::default);
            let mut device = crate::features::device_preferences::provide(app);
            device.failed_setting.set(Some(DeviceSetting::Thinking));
            rsx! { ToolViews { app, device, tool_calls: false, thinking: true, codemode_calls: true } }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(!html.contains("role=\"alert\""), "{html}");
        assert_eq!(html.matches("Check again").count(), 1, "{html}");
        let check = html.find("Check again").unwrap();
        assert!(
            html.find("Show thinking").unwrap() < check
                && check < html.find("Show scripts as").unwrap()
        );
    }

    #[test]
    fn wide_tool_views_sit_over_a_live_preview_of_the_chosen_views() {
        fn scene(view: (ToolCallView, CodemodeCallView)) -> Element {
            let app = use_signal(move || {
                let mut state = AppState::default();
                state.chat.tool_calls = view.0;
                state.chat.codemode_calls = view.1;
                state
            });
            use_context_provider(crate::platform::clipboard::Clipboard::default);
            use_context_provider(|| app);
            crate::features::device_preferences::provide(app);
            use_context_provider(|| DeviceConsumers {
                tool_calls: true,
                thinking: true,
                codemode_calls: true,
                ..Default::default()
            });
            rsx! { DesktopChatPanel { app } }
        }
        let render = |view| {
            let mut dom = VirtualDom::new_with_props(scene, view);
            dom.rebuild_in_place();
            dioxus::ssr::render(&dom)
        };
        let full = render((ToolCallView::Full, CodemodeCallView::Tools));
        assert!(full.contains(">Tool calls</h2>"), "{full}");
        assert_eq!(full.matches("class=\"sk-seg\"").count(), 3, "{full}");
        // Nothing reads the composer choices in this scene, so that section stays out.
        assert!(!full.contains(">Composer</h2>"), "{full}");
        for label in [
            "Show tool calls",
            "Show thinking",
            "Show scripts as",
            "Tool calls preview",
        ] {
            assert!(full.contains(label), "{label}: {full}");
        }
        let (compact, minimal, wide) = (
            full.find(">Compact<").unwrap(),
            full.find(">Minimal<").unwrap(),
            full.find(">Full<").unwrap(),
        );
        assert!(compact < minimal && minimal < wide, "{full}");
        assert!(
            full.find(">Script<").unwrap() < full.find(">Tools<").unwrap(),
            "{full}"
        );
        assert!(
            full.contains("research/pipeline.py") && full.contains("bun test"),
            "{full}"
        );
        assert!(
            full.contains("4 pass"),
            "the run's output shows in Full: {full}"
        );
        let minimal = render((ToolCallView::Minimal, CodemodeCallView::Tools));
        assert_eq!(
            minimal.matches("transcript-tool minimal").count(),
            3,
            "{minimal}"
        );
        let compressed = render((ToolCallView::Compressed, CodemodeCallView::Tools));
        assert!(
            compressed.contains("Read 1 file, edited 1 file, ran 1 shell command"),
            "{compressed}"
        );
        let script = render((ToolCallView::Full, CodemodeCallView::Script));
        assert!(
            script.contains("Ran a script") && script.contains("3 calls"),
            "{script}"
        );
        assert!(
            script.contains("4 pass, 0 fail") && script.contains("command_run"),
            "{script}"
        );
    }
}

// Preview samples for Settings only: a read, a patch and a test run, and the script that made them.
const PREVIEW_PATH: &str = "research/pipeline.py";
const PREVIEW_BEFORE: &str = "def window(rows):\n    return rows[-7:]\n";
const PREVIEW_AFTER: &str = "def window(rows):\n    if len(rows) < 7:\n        raise ValueError(\"incomplete window\")\n    return rows[-7:]\n";
const PREVIEW_TEST: &str = "bun test v1.3.4\n\ntests/pipeline.test.ts:\n✓ keeps the last seven rows\n✓ rejects an incomplete window\n✓ keeps citations with each claim\n✓ lists both sources when they disagree\n\n 4 pass\n 0 fail\nRan 4 tests across 1 file. [182ms]";
const PREVIEW_SCRIPT: &str = "const source = await file.read(\"research/pipeline.py\");\nawait file.patch(\"research/pipeline.py\", guard(source));\nreturn (await shell.execute(\"bun test\")).summary;";

fn preview_call(
    id: &str,
    name: &str,
    presentation: ToolPresentation,
    details: &str,
    duration_ms: u64,
) -> ToolCallDisplay {
    ToolCallDisplay {
        id: id.into(),
        name: name.into(),
        title: presentation.title.clone(),
        target: presentation.target.clone(),
        presentation_json: serde_json::to_string(&ToolPresentation {
            duration_ms: Some(duration_ms),
            ..presentation
        })
        .ok(),
        arguments_json: "{}".into(),
        details: details.into(),
        status: ToolStatus::Succeeded,
        duration_ms: Some(duration_ms),
    }
}

fn preview_calls() -> Vec<ToolCallDisplay> {
    let at = |kind, title: &str, target: &str| ToolPresentation {
        kind,
        title: title.into(),
        target: Some(target.into()),
        ..Default::default()
    };
    vec![
        preview_call(
            "preview:js:1",
            "file_read",
            at(ToolPresentationKind::Read, "Read", PREVIEW_PATH),
            PREVIEW_BEFORE,
            100,
        ),
        preview_call(
            "preview:js:2",
            "file_patch",
            ToolPresentation {
                before: Some(PREVIEW_BEFORE.into()),
                after: Some(PREVIEW_AFTER.into()),
                ..at(ToolPresentationKind::Edit, "Edit", PREVIEW_PATH)
            },
            "",
            200,
        ),
        preview_call(
            "preview:js:3",
            "command_run",
            at(ToolPresentationKind::Command, "Run", "bun test"),
            PREVIEW_TEST,
            1400,
        ),
    ]
}

fn preview_script() -> ToolCallDisplay {
    let audit = serde_json::json!({
        "version": 1,
        "code": PREVIEW_SCRIPT,
        "model": { "text": "4 pass, 0 fail", "host_calls": 3, "failed_calls": 0 },
        "calls": [],
    });
    preview_call(
        "preview",
        "exec",
        ToolPresentation {
            kind: ToolPresentationKind::Command,
            title: "Run code".into(),
            target: PREVIEW_SCRIPT.lines().next().map(str::to_owned),
            ..Default::default()
        },
        &audit.to_string(),
        1800,
    )
}
