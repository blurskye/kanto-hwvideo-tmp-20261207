//! Retained explicit media Settings. No chat-account/model substitution.
use crate::{
    features::{
        draft::{Activity, Edit},
        run_view, session,
    },
    models::AppState,
    platform::media_audio,
    primitives::controls::{Button, Input, Section, Select},
};
use dioxus::prelude::*;
use kanto_client::media_settings::MediaSettingsConnection;
use kanto_contracts::media_settings::*;
#[derive(Clone, Copy)]
pub(crate) struct MediaDevicePreferences(pub Signal<media_audio::DevicePreferences>);
#[derive(Clone)]
struct Draft {
    view: MediaSettingsView,
    baseline: MediaSettings,
    source: super::settings_services::RequestOwner,
    activity: Activity,
}
impl Draft {
    fn dirty(&self) -> bool {
        self.view.settings != self.baseline
    }
    fn apply_metadata(&mut self, view: MediaSettingsView) -> bool {
        if self.dirty() || self.activity.composing || !self.source.current() {
            return false;
        }
        self.baseline = view.settings.clone();
        self.view = view;
        true
    }
    fn accepts(&self, edit: &Edit) -> bool {
        self.source.current() && self.activity.accepts(edit)
    }
}
#[component]
pub(crate) fn MediaSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    session::provide();
    let mut draft = use_signal(|| None::<Draft>);
    let mut saved = use_signal(|| None::<MediaSettingsView>);
    let mut choices = use_signal(|| None::<MediaChoices>);
    let mut error = use_signal(|| None::<String>);
    let mut pending = use_signal(|| false);
    let mut options = use_signal(|| None::<MediaKind>);
    let mut options_before = use_signal(|| None::<MediaSettingsView>);
    let cancel_options = EventHandler::new(move |()| {
        let before = options_before.write().take();
        if !pending() {
            if let Some(before) = before.filter(|before| {
                draft.peek().as_ref().is_some_and(|d| {
                    d.source.current()
                        && d.view.revision == before.revision
                        && d.view.settings != before.settings
                })
            }) {
                mutate(draft, |d| d.view.settings = before.settings);
            }
        }
        options.set(None);
    });
    let mut refresh = use_signal(|| 0u64);
    let mut generation = use_signal(Edit::default);
    let mut flight = use_signal(Edit::default);
    let fallback = use_signal(media_audio::DevicePreferences::default);
    let mut device_preferences =
        try_consume_context::<MediaDevicePreferences>().map_or(fallback, |p| p.0);
    let mut inputs = use_signal(Vec::<media_audio::Device>::new);
    let mut web_audio = use_signal(|| (false, false));
    let mut outputs = use_signal(Vec::<media_audio::Device>::new);
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.auth.owner_identity(),
            state.chat_sessions.authority.clone(),
        )
    });
    use_effect(use_reactive!(|active| {
        let _ = refresh();
        let _ = identity.read().clone();
        if !active {
            return;
        }
        let source = super::settings_services::RequestOwner::runtime(run_view::capture(app));
        let token = Edit::default();
        generation.set(token.clone());
        source.clone().spawn(async move {
            let result = async {
                source.revalidate().await?;
                if *generation.peek() != token {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                source.endpoint()?.load_media_settings().await
            }
            .await;
            if source.revalidate().await.is_err()
                || !source.current()
                || *generation.peek() != token
            {
                return;
            }
            match result {
                Ok(view) => {
                    if draft.peek().is_some() {
                        if !pending() {
                            if let Some(current) = draft.write().as_mut() {
                                current.apply_metadata(view.clone());
                            }
                        }
                    } else {
                        draft.set(Some(Draft {
                            baseline: view.settings.clone(),
                            view: view.clone(),
                            source: source.clone(),
                            activity: Default::default(),
                        }));
                    }
                    saved.set(Some(view));
                    if !pending() {
                        error.set(None);
                    }
                }
                Err(e) => error.set(Some(e.to_string())),
            }
            let result = async {
                source.revalidate().await?;
                if *generation.peek() != token {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                source.endpoint()?.media_choices().await
            }
            .await;
            if source.revalidate().await.is_err()
                || !source.current()
                || *generation.peek() != token
            {
                return;
            }
            match result {
                Ok(value) => choices.set(Some(value)),
                Err(e) => {
                    choices.set(None);
                    error.set(Some(format!(
                        "Media route metadata could not be confirmed: {e}"
                    )));
                }
            }
        });
    }));
    // Device enumeration is local metadata only, not capture/permission request.
    use_effect(use_reactive!(|active| {
        if !active {
            return;
        }
        let input_supported = media_audio::device_selection_supported(true);
        let output_supported = media_audio::device_selection_supported(false);
        web_audio.set((input_supported, output_supported));
        spawn(async move {
            if input_supported {
                if let Ok(value) = media_audio::devices(true).await {
                    inputs.set(value);
                }
            }
            if output_supported {
                if let Ok(value) = media_audio::devices(false).await {
                    outputs.set(value);
                }
            }
        });
    }));
    let current = draft.read().clone();
    let stale = current.as_ref().is_some_and(|d| !d.source.current());
    let blocked = pending() || stale;
    let timestamps_supported = current.as_ref().is_some_and(|d| {
        matches!(d.view.settings.selections.get(MediaKind::Transcription),
            Some(kanto_contracts::providers::pools::ModelSelection::Direct { provider_id, model_id, .. })
                if transcription_timestamps_supported(provider_id, model_id))
    });
    let mut save_now = move || {
        let Some(d) = draft.peek().clone() else {
            return;
        };
        if pending() || options.peek().is_some() || !d.dirty() || !d.accepts(&d.activity.edit) {
            return;
        }
        let token = Edit::default();
        flight.set(token.clone());
        pending.set(true);
        let source = d.source.clone();
        let edit = d.activity.edit.clone();
        source.clone().spawn(async move {
            let revision = d.view.revision;
            let unchanged = || {
                *flight.peek() == token
                    && draft
                        .peek()
                        .as_ref()
                        .is_some_and(|d| d.view.revision == revision && d.accepts(&edit))
            };
            if source.revalidate().await.is_err() || !source.current() || !unchanged() {
                // Nothing was sent: release the save for this operation only.
                if *flight.peek() == token {
                    pending.set(false);
                }
                return;
            }
            let result = match source.endpoint() {
                Ok(endpoint) => {
                    endpoint
                        .save_media_settings(SaveMediaSettings {
                            expected_revision: revision,
                            settings: d.view.settings.clone(),
                        })
                        .await
                }
                Err(e) => Err(e),
            };
            let current = source.revalidate().await.is_ok() && source.current();
            if *flight.peek() != token {
                return;
            }
            if super::settings_services::write_settled(&result) {
                pending.set(false);
            }
            if !current {
                return;
            }
            let unchanged = unchanged();
            match result {
                Ok(view) => {
                    saved.set(Some(view.clone()));
                    {
                        let mut app = app;
                        app.write().ui.media_revision += 1;
                    }
                    if let Some(current) = draft.write().as_mut() {
                        if unchanged {
                            current.view = view.clone();
                        } else {
                            current.view.revision = view.revision;
                        }
                        current.baseline = view.settings;
                    }
                    error.set(None);
                }
                Err(e) => crate::features::notice::show(
                    app,
                    format!(
                        "{e} Your changes are kept. Reload the saved settings before saving again."
                    ),
                ),
            }
        });
    };
    let save = move |_: MouseEvent| save_now();
    // Desktop saves as you change a row. Each edit is tried once, so a refused
    // save waits for the next change or a reload instead of retrying in a loop.
    let mut tried = use_signal(|| None::<Edit>);
    let mut autosave = save_now;
    use_effect(move || {
        if compact || pending() || options().is_some() {
            return;
        }
        let edit = draft.read().as_ref().and_then(|d| {
            (d.dirty() && !d.activity.composing && d.source.current())
                .then(|| d.activity.edit.clone())
        });
        if let Some(edit) = edit.filter(|edit| tried.peek().as_ref() != Some(edit)) {
            tried.set(Some(edit));
            autosave();
        }
    });
    if !compact {
        return rsx! {
            style { dangerous_inner_html: include_str!("../../assets/settings-ai-context-media.css") }
            desktop::DesktopMedia {
                active, draft, saved, choices, error, pending, options, options_before, cancel_options,
                device_preferences, inputs, outputs, web_audio: web_audio(), timestamps_supported,
                on_reload: move |_| { if pending() { return; } flight.set(Default::default()); generation.set(Default::default()); draft.set(None); saved.set(None); refresh += 1; },
            }
        };
    }
    rsx! {
        Section { class:"settings-media-page",inert:if active {None} else {Some("")},aria_hidden:(!active).to_string(),
            if let Some(message)=error() { p { role:"alert",class:"text-xs text-kanto-danger","{message}" } }
            if stale { p { role:"alert","These changes were made for another machine. Discard them to edit this one." } }
            if let Some(d)=current {
                if saved().is_some_and(|view|view.revision!=d.view.revision) { p { role:"alert","These settings were changed somewhere else. Reload or discard your changes before saving." } }
                section { class:"settings-release-section", h2 { "Models" }
                div { class:"settings-card",
                for kind in MediaKind::ALL {
                    SelectionRow { key:"{kind:?}",kind,compact,selection:d.view.settings.selections.get(kind).clone(),summary:output_summary(kind, &d.view.settings),choices:choices().map(|v|v.choices).unwrap_or_default(),disabled:blocked,
                        on_options: move |_| {
                            if pending() { return; }
                            if let Some(d) = draft.peek().as_ref().filter(|d| d.source.current()) {
                                options_before.set(Some(d.view.clone()));
                                options.set(Some(kind));
                            }
                        },
                        on_change:move |selection| mutate(draft,|d|d.view.settings.selections.set(kind,selection)) }
                }
                } }
                if choices().is_some_and(|c|c.partial) { p { class:"text-xs text-kanto-muted","Only some accounts are listed. See the rest in Providers & accounts." } }
                crate::features::settings_controls::SettingsModal {
                    title: options().map(|kind| kind.label()).unwrap_or("Media options"),
                    open: active && options().is_some(), compact,
                    on_close: cancel_options,
                    footer: rsx! {
                        Button { class: "settings-release-action", onclick: move |_| cancel_options.call(()), "Cancel" }
                        Button { class: "settings-release-action settings-primary", onclick: move |_| { options_before.set(None); options.set(None); }, "Done" }
                    },
                div { class: "settings-media-options", hidden: options() != Some(MediaKind::Image),
                div { class: "settings-form-grid",
                    ChoiceField { label:"Size".to_owned(),value:d.view.settings.image.size.clone(),values:vec!["auto","1024x1024","1536x1024","1024x1536"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.image.size=v) }
                    ChoiceField { label:"Quality".to_owned(),value:d.view.settings.image.quality.clone(),values:vec!["auto","low","medium","high"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.image.quality=v) }
                    ChoiceField { label:"Background".to_owned(),value:d.view.settings.image.background.clone(),values:vec!["auto","opaque","transparent"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.image.background=v) }
                }
                details { class: "settings-release-more", summary { "Format and limits" }
                    ChoiceField { label:"Format".to_owned(),value:d.view.settings.image.format.clone(),values:vec!["png","jpeg","webp"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.image.format=v) }
                    p { class: "settings-release-help", "JPEG can't be transparent. Editing takes one PNG, JPEG or WebP up to 4096px, with an optional PNG mask." }
                }
                }
                div { class: "settings-media-options", hidden: options() != Some(MediaKind::Video),
                div { class: "settings-form-grid",
                    ChoiceField { label:"Size".to_owned(),value:d.view.settings.video.size.clone(),values:vec!["1280x720","720x1280"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.video.size=v) }
                    ChoiceField { label:"Length (seconds)".to_owned(),value:video_length_label(d.view.settings.video.seconds).to_owned(),values:VIDEO_LENGTHS.iter().map(|(label,_)|*label).collect(),disabled:blocked,on_change:move |v:String|if let Some((_,seconds))=VIDEO_LENGTHS.iter().find(|(label,_)|*label==v) {mutate(draft,|d|d.view.settings.video.seconds=*seconds)} }
                }
                details { class: "settings-release-more", summary { "Provider options" }
                    ChoiceField { label:"People in video".to_owned(),value:video_people_label(d.view.settings.video.people).to_owned(),values:VIDEO_PEOPLE.iter().map(|(label,_)|*label).collect(),disabled:blocked,on_change:move |v:String|if let Some((_,people))=VIDEO_PEOPLE.iter().find(|(label,_)|*label==v) {mutate(draft,|d|d.view.settings.video.people=*people)} }
                    p { class:"settings-release-help","Automatic lets the model pick. Veo needs 4, 6 or 8 seconds." }
                }
                }
                div { class: "settings-media-options", hidden: options() != Some(MediaKind::Transcription),
                label { class:"settings-form-field", span { "Language code" }
                    Input { class:"kanto-input",placeholder:"Detect automatically",value:d.view.settings.transcription.language.clone().unwrap_or_default(),disabled:blocked,
                        oncompositionstart:move |_| {if let Some(d)=draft.write().as_mut(){d.activity.composition(true)}},
                        oncompositionend:move |_| {if let Some(d)=draft.write().as_mut(){d.activity.composition(false)}},
                        oninput:move |event:FormEvent| { let v=event.value(); mutate(draft,|d|d.view.settings.transcription.language=(!v.is_empty()).then_some(v)); } } }
                div { class: "settings-card",
                    Toggle { label:"Include timestamps".to_owned(),value:d.view.settings.transcription.timestamps,disabled:blocked||(!timestamps_supported&&!d.view.settings.transcription.timestamps),on_change:move |v|mutate(draft,|d|d.view.settings.transcription.timestamps=v) }
                }
                if !timestamps_supported { p { class:"settings-release-help","Segment timestamps require OpenAI whisper-1, not GPT transcription models." } }
                details { class: "settings-release-more", summary { "Recording options" }
                    label { class:"settings-media-row","Recording limit (seconds)",Input { class:"kanto-input",r#type:"number",min:"1",max:"300",value:d.view.settings.privacy.capture_limit_seconds.to_string(),disabled:blocked,oninput:move |event:FormEvent|if let Ok(v)=event.value().parse() {mutate(draft,|d|d.view.settings.privacy.capture_limit_seconds=v)} } }
                }
                }
                div { class: "settings-media-options", hidden: options() != Some(MediaKind::Speech),
                div { class: "settings-form-grid",
                    ChoiceField { label:"Voice".to_owned(),value:d.view.settings.speech.voice.clone(),values:vec!["alloy","echo","fable","onyx","nova","shimmer"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.speech.voice=v) }
                }
                label { class:"settings-form-field", span { "Speed (%)" } Input { class:"kanto-input",r#type:"number",min:"25",max:"400",value:d.view.settings.speech.speed_percent.to_string(),disabled:blocked,oninput:move |event:FormEvent|if let Ok(v)=event.value().parse() {mutate(draft,|d|d.view.settings.speech.speed_percent=v)} } }
                details { class: "settings-release-more", summary { "Audio format" }
                    ChoiceField { label:"Format".to_owned(),value:d.view.settings.speech.format.clone(),values:vec!["wav","mp3","opus","aac","flac","pcm"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.speech.format=v) }
                    p { class:"settings-release-help","Spoken replies are AI-generated. Only WAV plays here; other formats are saved as files. Speech uses the language of the text." }
                }
                }
                div { class: "settings-media-options", hidden: options() != Some(MediaKind::Realtime),
                ChoiceField { label:"Voice".to_owned(),value:d.view.settings.realtime.voice.clone(),values:vec!["alloy","ash","ballad","coral","echo","sage","shimmer","verse","marin","cedar"],disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.realtime.voice=v) }
                p { class:"text-xs text-kanto-muted","Calls need a model that supports live voice and count toward your usual limits." }
                }
                }
                section { class:"settings-release-section", h2 { "Privacy" }
                div { class:"settings-card",
                Toggle { label:"Send media to the provider".to_owned(),value:d.view.settings.privacy.allow_provider_upload,disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.privacy.allow_provider_upload=v) }
                Toggle { label:"Use the microphone".to_owned(),value:d.view.settings.privacy.allow_microphone,disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.privacy.allow_microphone=v) }
                Toggle { label:"Play speech automatically".to_owned(),value:d.view.settings.privacy.autoplay_speech,disabled:blocked,on_change:move |v|mutate(draft,|d|d.view.settings.privacy.autoplay_speech=v) }
                } }
                if d.dirty() || pending() || error().is_some() {
                div { class:"settings-savebar",
                    Button { class:"kanto-button",disabled:pending(),onclick:move |_| { if pending() { return; } flight.set(Default::default());generation.set(Default::default());draft.set(None);saved.set(None);refresh+=1; },"Discard changes" }
                    Button { class:"kanto-button settings-primary",disabled:blocked||!d.dirty()||d.activity.composing,onclick:save,"Save" }
                    Button { class:"kanto-button",disabled:stale,onclick:move |_|refresh+=1,"Reload saved settings" }
                }
                }
            } else if error().is_some() { Button { class:"kanto-button",onclick:move |_|refresh+=1,"Try again" } }
            if web_audio().0 || web_audio().1 {
                section { class: "settings-release-section", h2 { "Audio devices" }
                    div { class: "settings-card",
                        if web_audio().0 {
                            DeviceField { label: "Microphone", selected: device_preferences().capture.clone(), devices: inputs(),
                                on_change: move |value| device_preferences.write().capture = value }
                        }
                        if web_audio().1 {
                            DeviceField { label: "Speaker", selected: device_preferences().playback.clone(), devices: outputs(),
                                on_change: move |value| device_preferences.write().playback = value }
                        }
                    }
                }
            }
        }
    }
}
mod desktop;
#[component]
fn SelectionRow(
    kind: MediaKind,
    #[props(default)] compact: bool,
    selection: Option<kanto_contracts::providers::pools::ModelSelection>,
    choices: Vec<MediaChoice>,
    disabled: bool,
    on_change: EventHandler<Option<kanto_contracts::providers::pools::ModelSelection>>,
    #[props(default)] on_options: EventHandler<()>,
    #[props(default)] summary: String,
) -> Element {
    let choices = choices
        .into_iter()
        .filter(|c| c.kind == kind)
        .collect::<Vec<_>>();
    let selected = choices
        .iter()
        .position(|c| Some(&c.selection) == selection.as_ref());
    let value = if let Some(index) = selected {
        index.to_string()
    } else if selection.is_some() {
        "retained".into()
    } else {
        String::new()
    };
    let options = choices.clone();
    let icon = match kind {
        MediaKind::Image => "media",
        MediaKind::Video => "play",
        MediaKind::Transcription => "file",
        MediaKind::Speech => "send",
        MediaKind::Realtime => "mic",
    };
    let title = match kind {
        MediaKind::Image => "Image generation",
        MediaKind::Video => "Video generation",
        MediaKind::Transcription => "Transcription",
        MediaKind::Speech => "Speech",
        MediaKind::Realtime => "Realtime voice",
    };
    rsx! { div { class:"settings-media-row",
        Button { class: "settings-media-title", disabled: disabled || selection.is_none(), onclick: move |_| on_options.call(()),
            span { class: "settings-row-icon", crate::features::settings_controls::SettingsMenuIcon { name: icon } }
            span { class: "settings-row-copy", strong { "{title}" }
                if selection.is_some() && !summary.is_empty() { small { "{summary}" } }
            }
        }
        Select { aria_label: format!("{} model", kind.label()), class:"kanto-input min-h-11",value,disabled,onchange:move |event:FormEvent| { let value=event.value(); if value.is_empty() {on_change.call(None)} else if let Ok(index)=value.parse::<usize>() {if let Some(choice)=options.get(index).filter(|c|c.available) {on_change.call(Some(choice.selection.clone()))}} },
        // The choices can arrive after the saved selection, so each option says whether it is
        // the saved one; a select-level value is lost when its options appear later.
        option { value:"",selected:selection.is_none(),"Off" }
        if selection.is_some()&&selected.is_none() {option { value:"retained",selected:true,disabled:true,"Saved choice (unavailable)" }}
        for (index,choice) in choices.iter().enumerate() {option { value:index.to_string(),selected:selected==Some(index),disabled:!choice.available,"{choice.label}" }}
    } } if let Some(reason)=selected.and_then(|index|choices[index].reason.clone()) { p { class:"text-xs text-kanto-muted","{reason}" } }

    }
}
fn output_summary(kind: MediaKind, settings: &MediaSettings) -> String {
    match kind {
        MediaKind::Image => format!(
            "{} · {}",
            settings.image.size,
            settings.image.format.to_uppercase()
        ),
        MediaKind::Video => format!(
            "{} · {}",
            settings.video.size,
            settings
                .video
                .seconds
                .map(|s| format!("{s}s"))
                .unwrap_or_else(|| "Automatic".into())
        ),
        MediaKind::Transcription => settings
            .transcription
            .language
            .clone()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "Detect language".into()),
        MediaKind::Speech => format!(
            "{} · {}%",
            settings.speech.voice, settings.speech.speed_percent
        ),
        MediaKind::Realtime => settings.realtime.voice.clone(),
    }
}

#[component]
fn ChoiceField(
    label: String,
    value: String,
    values: Vec<&'static str>,
    disabled: bool,
    on_change: EventHandler<String>,
) -> Element {
    rsx! { label { class:"settings-form-field", span { "{label}" } Select { class:"kanto-input",aria_label:label,value:value.clone(),disabled,onchange:move |event:FormEvent|on_change.call(event.value()),for option in values {option {value:option,selected:value==option,"{option}"}} } } }
}
/// The length choices for a video. Automatic sends no length, so the model chooses its own.
const VIDEO_LENGTHS: [(&str, Option<u8>); 4] = [
    ("Automatic", None),
    ("4", Some(4)),
    ("6", Some(6)),
    ("8", Some(8)),
];
fn video_length_label(seconds: Option<u8>) -> &'static str {
    VIDEO_LENGTHS
        .iter()
        .find(|(_, choice)| *choice == seconds)
        .map_or("Automatic", |(label, _)| *label)
}
/// The people choices for a video, in the order shown. "Provider default" sends no
/// choice, so the provider's own rule for the account's region applies.
const VIDEO_PEOPLE: [(&str, VideoPeople); 3] = [
    ("Provider default", VideoPeople::ProviderDefault),
    ("Adults only", VideoPeople::AdultsOnly),
    ("Adults and children", VideoPeople::AdultsAndChildren),
];
fn video_people_label(people: VideoPeople) -> &'static str {
    VIDEO_PEOPLE
        .iter()
        .find(|(_, choice)| *choice == people)
        .map_or("Provider default", |(label, _)| *label)
}
#[component]
fn Toggle(label: String, value: bool, disabled: bool, on_change: EventHandler<bool>) -> Element {
    rsx! { label { class:"settings-release-switch-row",span { "{label}" },Input { r#type:"checkbox",role:"switch",aria_label:label,checked:value,disabled,onchange:move |event:FormEvent|on_change.call(event.checked()) } } }
}
#[component]
fn DeviceField(
    label: String,
    selected: Option<String>,
    devices: Vec<media_audio::Device>,
    on_change: EventHandler<Option<String>>,
) -> Element {
    let missing = selected
        .as_ref()
        .is_some_and(|selected| !devices.iter().any(|d| &d.id == selected));
    let icon = if label == "Microphone" {
        "mic"
    } else {
        "notifications"
    };
    rsx! {label { class:"settings-media-row",span { class: "settings-media-title",
        span { class: "settings-row-icon", crate::features::settings_controls::SettingsMenuIcon { name: icon } }
        span { "{label}" }
    },Select { class:"kanto-input min-h-11",value:selected.clone().unwrap_or_default(),onchange:move |event:FormEvent| {let value=event.value();on_change.call((!value.is_empty()).then_some(value))},
        option { value:"","System default" } if missing {option { value:selected.unwrap_or_default(),disabled:true,"Saved device (not found)" }}
        for device in devices {option {value:device.id,"{device.label}"}}
    } } }
}
fn mutate(mut draft: Signal<Option<Draft>>, update: impl FnOnce(&mut Draft)) {
    if let Some(d) = draft.write().as_mut() {
        update(d);
        d.activity.edited();
    }
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Probe {
        app: Option<Signal<AppState>>,
        scope: Option<ScopeId>,
    }
    impl PartialEq for Probe {
        fn eq(&self, other: &Self) -> bool {
            std::ptr::eq(self, other)
        }
    }
    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        let app = use_signal(AppState::default);
        let scope = dioxus::core::current_scope_id();
        use_context_provider(|| session::Connection {
            endpoint: Err(kanto_client::connection::ClientError::Offline),
            owner: scope,
            run_observer: Default::default(),
        });
        use_hook(|| {
            let mut p = probe.borrow_mut();
            p.app = Some(app);
            p.scope = Some(scope)
        });
        rsx! {}
    }
    fn alias(id: &str) -> kanto_contracts::providers::pools::ModelSelection {
        kanto_contracts::providers::pools::ModelSelection::PoolAlias {
            pool_id: "pool".into(),
            alias_id: id.into(),
            revision: 1,
        }
    }
    fn choice(id: &str) -> MediaChoice {
        MediaChoice {
            supports_image_edit: false,
            kind: MediaKind::Image,
            label: format!("Model {id}"),
            model_name: id.into(),
            selection: alias(id),
            available: true,
            reason: None,
        }
    }
    fn row() -> Element {
        rsx! { SelectionRow { kind: MediaKind::Image, selection: Some(alias("two")), choices: vec![choice("one"), choice("two")], disabled: false, on_change: |_| {} } }
    }
    #[test]
    fn summaries_use_the_actual_output_settings() {
        let mut settings = MediaSettings::default();
        settings.image.size = "1536x1024".into();
        settings.image.format = "webp".into();
        settings.video.seconds = None;
        settings.transcription.language = Some("ja".into());
        settings.speech.voice = "nova".into();
        settings.speech.speed_percent = 125;
        settings.realtime.voice = "cedar".into();
        assert_eq!(
            output_summary(MediaKind::Image, &settings),
            "1536x1024 · WEBP"
        );
        assert!(output_summary(MediaKind::Video, &settings).ends_with(" · Automatic"));
        assert_eq!(output_summary(MediaKind::Transcription, &settings), "ja");
        assert_eq!(output_summary(MediaKind::Speech, &settings), "nova · 125%");
        assert_eq!(output_summary(MediaKind::Realtime, &settings), "cedar");
        settings.video.seconds = Some(6);
        settings.transcription.language = None;
        assert!(output_summary(MediaKind::Video, &settings).ends_with(" · 6s"));
        assert_eq!(
            output_summary(MediaKind::Transcription, &settings),
            "Detect language"
        );
    }
    #[test]
    fn the_saved_media_model_is_the_selected_option() {
        let mut dom = VirtualDom::new(row);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        let two = html.find("Model two").unwrap();
        let before = &html[..two];
        let option = &before[before.rfind("<option").unwrap()..];
        assert!(option.contains("selected"), "{option}");
        let one = html.find("Model one").unwrap();
        let before = &html[..one];
        let option = &before[before.rfind("<option").unwrap()..];
        assert!(!option.contains("selected"), "{option}");
    }
    #[test]
    fn refresh_and_runtime_aba_preserve_independent_selection_and_chat_bytes() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        dom.rebuild_in_place();
        let mut app = probe.borrow().app.unwrap();
        let scope = probe.borrow().scope.unwrap();
        dom.in_scope(scope, || {
            app.write().chat.input = "draft🦀\r\nfinal\n".into();
            let view = MediaSettingsView {
                revision: 0,
                settings: Default::default(),
            };
            let mut d = Draft {
                view: view.clone(),
                baseline: view.settings.clone(),
                source: crate::features::settings_services::RequestOwner::runtime(
                    run_view::capture(app),
                ),
                activity: Default::default(),
            };
            d.view.settings.speech.voice = "echo".into();
            d.activity.edited();
            assert!(!d.apply_metadata(MediaSettingsView {
                revision: 2,
                settings: Default::default()
            }));
            assert_eq!(d.view.settings.speech.voice, "echo");
            let submitted = d.activity.edit.clone();
            d.activity.edited();
            assert!(!d.accepts(&submitted));
            app.write().runtime.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default();
            assert!(!d.source.current());
            assert!(!d.apply_metadata(view));
            assert_eq!(app.peek().chat.input, "draft🦀\r\nfinal\n");
        });
    }
}
