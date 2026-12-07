//! Wide Media & voice page: the voice rows, then one model per kind with its
//! options. Changes save as they are made; the options dialog saves on Save.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings::kit::{SkCard, SkRow, SkSection, SkSwitch};
use crate::primitives::controls::Div;
use kanto_contracts::providers::pools::ModelSelection;

#[component]
pub(super) fn DesktopMedia(
    active: bool,
    draft: Signal<Option<Draft>>,
    saved: Signal<Option<MediaSettingsView>>,
    choices: Signal<Option<MediaChoices>>,
    error: Signal<Option<String>>,
    pending: Signal<bool>,
    options: Signal<Option<MediaKind>>,
    options_before: Signal<Option<MediaSettingsView>>,
    cancel_options: EventHandler<()>,
    device_preferences: Signal<media_audio::DevicePreferences>,
    inputs: Signal<Vec<media_audio::Device>>,
    outputs: Signal<Vec<media_audio::Device>>,
    #[props(default)] web_audio: (bool, bool),
    timestamps_supported: bool,
    on_reload: EventHandler<()>,
) -> Element {
    let mut options = options;
    let mut options_before = options_before;
    let mut device_preferences = device_preferences;
    let current = draft.read().clone();
    let stale = current.as_ref().is_some_and(|d| !d.source.current());
    let blocked = pending() || stale;
    let changed_elsewhere = current
        .as_ref()
        .is_some_and(|d| saved().is_some_and(|view| view.revision != d.view.revision));
    let microphone = current
        .as_ref()
        .is_some_and(|d| d.view.settings.privacy.allow_microphone);
    rsx! {
        section { class: "sk-page sk-media", aria_label: "Media and voice", inert: if active { None } else { Some("") },
            if let Some(message) = error() {
                Div { class: "sk-media-alert",
                    p { role: "alert", class: "sk-alert", "{message}" }
                    Button { r#type: "button", class: "sk-btn", disabled: pending(), onclick: move |_| on_reload.call(()), "Reload" }
                }
            } else if stale || changed_elsewhere {
                Div { class: "sk-media-alert",
                    p { role: "alert", class: "sk-alert",
                        if stale { "These changes were for another machine." } else { "These settings changed somewhere else." }
                    }
                    Button { r#type: "button", class: "sk-btn", disabled: pending(), onclick: move |_| on_reload.call(()), "Reload" }
                }
            }
            section { aria_label: "Voice",
                SkCard {
                    SkRow { title: "Microphone",
                        end: rsx! {
                            if web_audio.0 { div { class: if microphone { "sk-control" } else { "sk-control sk-off" }, inert: (!microphone).then_some(""),
                                DeviceDropdown { label: "Microphone", selected: device_preferences().capture.clone(), devices: inputs(),
                                    on_change: move |value| device_preferences.write().capture = value }
                            }
                            }
                            if current.is_some() {
                                SkSwitch { label: "Use the microphone", value: microphone, disabled: blocked,
                                    on_change: move |value| mutate(draft, |d| d.view.settings.privacy.allow_microphone = value) }
                            }
                        },
                    }
                    if web_audio.1 { SkRow { title: "Speaker",
                        end: rsx! {
                            div { class: "sk-control",
                                DeviceDropdown { label: "Speaker", selected: device_preferences().playback.clone(), devices: outputs(),
                                    on_change: move |value| device_preferences.write().playback = value }
                            }
                        },
                    }
                    }
                    if let Some(d) = current.as_ref() {
                        SkRow { title: "Read replies aloud",
                            end: rsx! { SkSwitch { label: "Read replies aloud", value: d.view.settings.privacy.autoplay_speech, disabled: blocked,
                                on_change: move |value| mutate(draft, |d| d.view.settings.privacy.autoplay_speech = value) } },
                        }
                    }
                }
            }
            if let Some(d) = current.clone() {
                SkSection { title: "Media",
                    SkCard {
                        for kind in MediaKind::ALL {
                            ModelRow { key: "{kind:?}", kind,
                                selection: d.view.settings.selections.get(kind).clone(),
                                summary: output_summary(kind, &d.view.settings),
                                choices: choices().map(|value| value.choices).unwrap_or_default(),
                                disabled: blocked,
                                on_options: move |_| {
                                    if pending() { return; }
                                    if let Some(d) = draft.peek().as_ref().filter(|d| d.source.current()) {
                                        options_before.set(Some(d.view.clone()));
                                        options.set(Some(kind));
                                    }
                                },
                                on_change: move |selection| mutate(draft, |d| d.view.settings.selections.set(kind, selection)),
                            }
                        }
                        SkRow { title: "Send media to the provider",
                            end: rsx! { SkSwitch { label: "Send media to the provider", value: d.view.settings.privacy.allow_provider_upload, disabled: blocked,
                                on_change: move |value| mutate(draft, |d| d.view.settings.privacy.allow_provider_upload = value) } },
                        }
                    }
                    if choices().is_some_and(|c| c.partial) { p { class: "sk-note sk-media-note", "Only some accounts are listed. See the rest in Providers." } }
                }
                crate::features::settings_controls::SettingsModal {
                    title: options().map(|kind| kind_title(kind)).unwrap_or("Media options"),
                    open: active && options().is_some(),
                    on_close: cancel_options,
                    footer: rsx! {
                        Button { r#type: "button", class: "sk-btn", onclick: move |_| cancel_options.call(()), "Cancel" }
                        Button { r#type: "button", class: "sk-btn primary", onclick: move |_| { options_before.set(None); options.set(None); }, "Save" }
                    },
                    div { class: "sk-form", inert: blocked.then_some(""),
                        match options() {
                            Some(MediaKind::Image) => rsx! {
                                div { class: "sk-grid",
                                    Choice { label: "Size", value: d.view.settings.image.size.clone(), values: vec!["auto","1024x1024","1536x1024","1024x1536"], on_change: move |v| mutate(draft, |d| d.view.settings.image.size = v) }
                                    Choice { label: "Quality", value: d.view.settings.image.quality.clone(), values: vec!["auto","low","medium","high"], on_change: move |v| mutate(draft, |d| d.view.settings.image.quality = v) }
                                    Choice { label: "Background", value: d.view.settings.image.background.clone(), values: vec!["auto","opaque","transparent"], on_change: move |v| mutate(draft, |d| d.view.settings.image.background = v) }
                                    Choice { label: "Format", value: d.view.settings.image.format.clone(), values: vec!["png","jpeg","webp"], on_change: move |v| mutate(draft, |d| d.view.settings.image.format = v) }
                                }
                                if d.view.settings.image.format == "jpeg" && d.view.settings.image.background == "transparent" {
                                    p { class: "sk-note", "JPEG can't be transparent." }
                                }
                            },
                            Some(MediaKind::Video) => rsx! {
                                div { class: "sk-grid",
                                    Choice { label: "Size", value: d.view.settings.video.size.clone(), values: vec!["1280x720","720x1280"], on_change: move |v| mutate(draft, |d| d.view.settings.video.size = v) }
                                    Choice { label: "Length", value: video_length_label(d.view.settings.video.seconds).to_owned(), values: VIDEO_LENGTHS.iter().map(|(label, _)| *label).collect(),
                                        on_change: move |v: String| if let Some((_, seconds)) = VIDEO_LENGTHS.iter().find(|(label, _)| *label == v) { mutate(draft, |d| d.view.settings.video.seconds = *seconds) } }
                                    Choice { label: "People in video", value: video_people_label(d.view.settings.video.people).to_owned(), values: VIDEO_PEOPLE.iter().map(|(label, _)| *label).collect(),
                                        on_change: move |v: String| if let Some((_, people)) = VIDEO_PEOPLE.iter().find(|(label, _)| *label == v) { mutate(draft, |d| d.view.settings.video.people = *people) } }
                                }
                            },
                            Some(MediaKind::Transcription) => rsx! {
                                label { class: "sk-field", span { "Language code" }
                                    Input { class: "sk-input", placeholder: "Detect automatically", value: d.view.settings.transcription.language.clone().unwrap_or_default(),
                                        oncompositionstart: move |_| { if let Some(d) = draft.write().as_mut() { d.activity.composition(true) } },
                                        oncompositionend: move |_| { if let Some(d) = draft.write().as_mut() { d.activity.composition(false) } },
                                        oninput: move |event: FormEvent| { let v = event.value(); mutate(draft, |d| d.view.settings.transcription.language = (!v.is_empty()).then_some(v)); } }
                                }
                                label { class: "sk-field", span { "Recording limit" }
                                    span { class: "sk-suffix",
                                        Input { class: "sk-input", r#type: "number", min: "1", max: "300", value: d.view.settings.privacy.capture_limit_seconds.to_string(),
                                            oninput: move |event: FormEvent| if let Ok(v) = event.value().parse() { mutate(draft, |d| d.view.settings.privacy.capture_limit_seconds = v) } }
                                        small { "seconds" }
                                    }
                                }
                                SkCard {
                                    SkRow { title: "Include timestamps",
                                        end: rsx! { SkSwitch { label: "Include timestamps", value: d.view.settings.transcription.timestamps,
                                            disabled: !timestamps_supported && !d.view.settings.transcription.timestamps,
                                            on_change: move |v| mutate(draft, |d| d.view.settings.transcription.timestamps = v) } },
                                    }
                                }
                                if !timestamps_supported { p { class: "sk-note", "Timestamps need OpenAI whisper-1." } }
                            },
                            Some(MediaKind::Speech) => rsx! {
                                div { class: "sk-grid",
                                    Choice { label: "Voice", value: d.view.settings.speech.voice.clone(), values: vec!["alloy","echo","fable","onyx","nova","shimmer"], on_change: move |v| mutate(draft, |d| d.view.settings.speech.voice = v) }
                                    Choice { label: "Format", value: d.view.settings.speech.format.clone(), values: vec!["wav","mp3","opus","aac","flac","pcm"], on_change: move |v| mutate(draft, |d| d.view.settings.speech.format = v) }
                                }
                                label { class: "sk-field", span { "Speed" }
                                    span { class: "sk-suffix",
                                        Input { class: "sk-input", r#type: "number", min: "25", max: "400", value: d.view.settings.speech.speed_percent.to_string(),
                                            oninput: move |event: FormEvent| if let Ok(v) = event.value().parse() { mutate(draft, |d| d.view.settings.speech.speed_percent = v) } }
                                        small { "%" }
                                    }
                                }
                                if d.view.settings.speech.format != "wav" { p { class: "sk-note", "Only WAV plays here; other formats are saved as files." } }
                            },
                            Some(MediaKind::Realtime) => rsx! {
                                Choice { label: "Voice", value: d.view.settings.realtime.voice.clone(), values: vec!["alloy","ash","ballad","coral","echo","sage","shimmer","verse","marin","cedar"], on_change: move |v| mutate(draft, |d| d.view.settings.realtime.voice = v) }
                            },
                            None => rsx! {},
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn kind_title(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "Image generation",
        MediaKind::Video => "Video generation",
        MediaKind::Transcription => "Transcription",
        MediaKind::Speech => "Speech",
        MediaKind::Realtime => "Realtime voice",
    }
}

/// One media kind: its model on the right; a chosen model opens its options.
#[component]
fn ModelRow(
    kind: MediaKind,
    selection: Option<ModelSelection>,
    choices: Vec<MediaChoice>,
    summary: String,
    disabled: bool,
    on_change: EventHandler<Option<ModelSelection>>,
    on_options: EventHandler<()>,
) -> Element {
    let choices = choices
        .into_iter()
        .filter(|c| c.kind == kind)
        .collect::<Vec<_>>();
    let selected = choices
        .iter()
        .position(|c| Some(&c.selection) == selection.as_ref());
    let value = match (selected, &selection) {
        (Some(index), _) => index.to_string(),
        (None, Some(_)) => "retained".to_owned(),
        (None, None) => String::new(),
    };
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: "Off".into(),
    }];
    if selection.is_some() && selected.is_none() {
        options.push(DropdownOption {
            value: "retained".into(),
            label: "Saved choice (unavailable)".into(),
        });
    }
    options.extend(
        choices
            .iter()
            .enumerate()
            .map(|(index, choice)| DropdownOption {
                value: index.to_string(),
                label: if choice.available {
                    choice.label.clone()
                } else {
                    format!("{} (unavailable)", choice.label)
                },
            }),
    );
    // A reason only shows when the chosen model can't run as set.
    let meta = match selected.and_then(|index| choices[index].reason.clone()) {
        Some(reason) => reason,
        None if selection.is_some() => summary,
        None => String::new(),
    };
    let title = kind_title(kind);
    rsx! {
        SkRow { title, meta,
            onclick: (!disabled && selection.is_some()).then(|| EventHandler::new(move |_| on_options.call(()))),
            end: rsx! {
                div { class: "sk-control", inert: disabled.then_some(""),
                    Dropdown { value, options, aria_label: format!("{} model", kind.label()),
                        on_change: move |value: String| {
                            if value.is_empty() {
                                on_change.call(None);
                            } else if let Some(choice) = value.parse::<usize>().ok().and_then(|index| choices.get(index)).filter(|c| c.available) {
                                on_change.call(Some(choice.selection.clone()));
                            }
                        },
                    }
                }
            },
        }
    }
}

#[component]
fn Choice(
    label: &'static str,
    value: String,
    values: Vec<&'static str>,
    on_change: EventHandler<String>,
) -> Element {
    let options = values
        .into_iter()
        .map(|value| DropdownOption {
            value: value.into(),
            label: value.into(),
        })
        .collect::<Vec<_>>();
    rsx! {
        div { class: "sk-field", span { "{label}" }
            Dropdown { value, options, aria_label: label.to_owned(), on_change: move |value: String| on_change.call(value) }
        }
    }
}

#[component]
fn DeviceDropdown(
    label: &'static str,
    selected: Option<String>,
    devices: Vec<media_audio::Device>,
    on_change: EventHandler<Option<String>>,
) -> Element {
    let value = selected.clone().unwrap_or_default();
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: "System default".into(),
    }];
    if selected
        .as_ref()
        .is_some_and(|selected| !devices.iter().any(|d| &d.id == selected))
    {
        options.push(DropdownOption {
            value: value.clone(),
            label: "Saved device (not found)".into(),
        });
    }
    options.extend(devices.into_iter().map(|device| DropdownOption {
        value: device.id,
        label: device.label,
    }));
    rsx! {
        Dropdown { value, options, aria_label: label.to_owned(),
            on_change: move |value: String| on_change.call((!value.is_empty()).then_some(value)) }
    }
}
