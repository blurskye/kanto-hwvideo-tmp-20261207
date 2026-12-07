//! Media & voice: the models that make images, video, transcripts, spoken replies and calls, and how
//! their output looks. Changes apply to new work only.

use super::layout::{
    alert, card, chevron, input_at, labelled, note, outline_button, primary_button, row, row_icon,
    row_text, section, segment, switch,
};
use super::modal;
use super::models::retry_read;

#[cfg(test)]
mod tests;
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Div, Entity, Render, Subscription, Window};
use kanto_client::connection::ClientError;
use kanto_client::media_settings::MediaSettingsConnection;
use kanto_contracts::media_settings::{
    transcription_timestamps_supported, MediaChoice, MediaChoices, MediaKind, MediaSettings,
    MediaSettingsView, SaveMediaSettings, VideoPeople, CALL_VOICES, CAPTURE_LIMIT_SECONDS,
    IMAGE_BACKGROUNDS, IMAGE_FORMATS, IMAGE_QUALITIES, IMAGE_SIZES, SPEECH_FORMATS,
    SPEECH_SPEED_PERCENT, SPEECH_VOICES, VIDEO_SECONDS, VIDEO_SIZES,
};
use kanto_contracts::providers::pools::ModelSelection;

const SAVE_ERROR: &str = "Couldn't save the media settings.";
const CONFLICT: &str = "These settings changed elsewhere. Reload or discard your changes.";
const TIMESTAMPS: &str = "Segment timestamps require Whisper. Choose Whisper or turn them off.";
const AUTOMATIC: &str = "Automatic";

/// The people choices for a video, in the order shown.
const VIDEO_PEOPLE: [(&str, VideoPeople); 3] = [
    ("Provider default", VideoPeople::ProviderDefault),
    ("Adults only", VideoPeople::AdultsOnly),
    ("Adults and children", VideoPeople::AdultsAndChildren),
];

/// A choice field whose value the settings hold as text.
#[derive(Clone, Copy)]
enum Field {
    ImageSize,
    ImageQuality,
    ImageFormat,
    ImageBackground,
    VideoSize,
    VideoLength,
    VideoPeople,
    SpeechVoice,
    SpeechFormat,
    CallVoice,
}

/// A yes-or-no setting.
#[derive(Clone, Copy)]
enum Flag {
    Timestamps,
    ProviderUpload,
    Microphone,
    Autoplay,
}

fn timestamps_incompatible(draft: &MediaSettings) -> bool {
    draft.transcription.timestamps
        && matches!(
            &draft.selections.transcription,
            Some(ModelSelection::Direct { provider_id, model_id, .. })
                if !transcription_timestamps_supported(provider_id, model_id)
        )
}

/// The label a video's people choice shows.
fn video_people_label(people: VideoPeople) -> &'static str {
    VIDEO_PEOPLE
        .iter()
        .find(|(_, choice)| *choice == people)
        .map_or("Provider default", |(label, _)| *label)
}

/// The media settings page.
pub struct MediaPage {
    session: Session,
    /// The settings as last read or saved, with the revision a save must name.
    saved: Option<MediaSettingsView>,
    /// The revision the draft was made from. It differs from the saved one when someone else saved.
    base_revision: i64,
    /// The settings being edited. Changes stay here until a save or a discard.
    draft: Option<MediaSettings>,
    choices: Option<MediaChoices>,
    language: Entity<TextInput>,
    speed: Entity<TextInput>,
    capture: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
    reading: bool,
    saving: bool,
    read_failed: bool,
    choices_failed: bool,
    conflict: bool,
    message: Option<String>,
    choosing: Option<MediaKind>,
    inspecting: Option<MediaKind>,
    /// The open device picker: 0 the microphone, 1 the speaker.
    device_open: Option<usize>,
}

impl MediaPage {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let language = cx.new(|cx| {
            TextInput::new(cx, "Language code, like en", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        let speed = cx.new(|cx| {
            TextInput::new(cx, "100", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        let capture = cx.new(|cx| {
            TextInput::new(cx, "60", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        let subscriptions = [language.clone(), speed.clone(), capture.clone()]
            .into_iter()
            .map(|input| {
                cx.subscribe(&input, |this: &mut Self, _input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Changed) {
                        this.sync_text(cx);
                    }
                })
            })
            .collect();
        Self {
            session,
            saved: None,
            base_revision: 0,
            draft: None,
            choices: None,
            language,
            speed,
            capture,
            _subscriptions: subscriptions,
            reading: false,
            saving: false,
            read_failed: false,
            choices_failed: false,
            conflict: false,
            message: None,
            choosing: None,
            inspecting: None,
            device_open: None,
        }
    }

    /// Reads the saved settings and the model choices each time the page opens. Unsaved edits stay.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(false, cx);
    }

    fn reload(&mut self, discard_draft: bool, cx: &mut Context<Self>) {
        if self.reading || self.saving {
            return;
        }
        self.reading = true;
        self.read_failed = false;
        cx.notify();
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move {
            futures_util::join!(
                retry_read(|| connection.load_media_settings()),
                retry_read(|| connection.media_choices()),
            )
        });
        cx.spawn(async move |this, cx| {
            let (view, choices) = read.await;
            this.update(cx, |page, cx| {
                page.finish_read(view, choices, discard_draft, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_read(
        &mut self,
        view: Result<MediaSettingsView, ClientError>,
        choices: Result<MediaChoices, ClientError>,
        discard_draft: bool,
        cx: &mut Context<Self>,
    ) {
        self.reading = false;
        self.read_failed = view.is_err();
        self.choices_failed = choices.is_err();
        if let Ok(choices) = choices {
            self.choices = Some(choices);
        }
        if let Ok(view) = view {
            self.accept(view, cx);
            if discard_draft {
                self.reset_draft(cx);
            }
        }
        cx.notify();
    }

    /// Keep a dirty draft (including raw text) and its original revision.
    fn accept(&mut self, view: MediaSettingsView, cx: &mut Context<Self>) {
        if !self.conflict && !self.dirty(cx) {
            self.draft = Some(view.settings.clone());
            self.base_revision = view.revision;
            self.show_text(&view.settings, cx);
        }
        self.saved = Some(view);
        cx.notify();
    }

    fn raw_text(&self, cx: &gpui::App) -> [String; 3] {
        [&self.language, &self.speed, &self.capture].map(|input| input.read(cx).text().to_owned())
    }

    fn settings_text(settings: &MediaSettings) -> [String; 3] {
        [
            settings.transcription.language.clone().unwrap_or_default(),
            settings.speech.speed_percent.to_string(),
            settings.privacy.capture_limit_seconds.to_string(),
        ]
    }

    pub(super) fn dirty(&self, cx: &gpui::App) -> bool {
        match (&self.saved, &self.draft) {
            (Some(saved), Some(draft)) => {
                draft != &saved.settings
                    || self.raw_text(cx) != Self::settings_text(&saved.settings)
            }
            _ => false,
        }
    }

    /// Puts the settings' text values into the three text fields.
    fn show_text(&self, settings: &MediaSettings, cx: &mut Context<Self>) {
        let [language, speed, capture] = Self::settings_text(settings);
        self.language
            .update(cx, |input, cx| input.set_text(&language, cx));
        self.speed
            .update(cx, |input, cx| input.set_text(&speed, cx));
        self.capture
            .update(cx, |input, cx| input.set_text(&capture, cx));
    }

    /// Copies what the text fields hold into the draft. A number that does not parse keeps the
    /// value it had, as the web app does.
    fn sync_text(&mut self, cx: &mut Context<Self>) {
        let language = self.language.read(cx).text().to_owned();
        let speed = self.speed.read(cx).text().trim().parse::<u16>().ok();
        let capture = self.capture.read(cx).text().trim().parse::<u16>().ok();
        if let Some(draft) = self.draft.as_mut() {
            draft.transcription.language = (!language.is_empty()).then_some(language);
            if let Some(speed) = speed {
                draft.speech.speed_percent = speed;
            }
            if let Some(capture) = capture {
                draft.privacy.capture_limit_seconds = capture;
            }
        }
        self.message = None;
        cx.notify();
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut MediaSettings)) {
        if let Some(draft) = self.draft.as_mut() {
            change(draft);
            self.message = None;
            cx.notify();
        }
    }

    fn set_choice(&mut self, field: Field, value: String, cx: &mut Context<Self>) {
        self.edit(cx, move |draft| match field {
            Field::ImageSize => draft.image.size = value,
            Field::ImageQuality => draft.image.quality = value,
            Field::ImageFormat => draft.image.format = value,
            Field::ImageBackground => draft.image.background = value,
            Field::VideoSize => draft.video.size = value,
            Field::VideoLength => draft.video.seconds = value.parse().ok(),
            Field::VideoPeople => {
                if let Some((_, people)) = VIDEO_PEOPLE.iter().find(|(label, _)| *label == value) {
                    draft.video.people = *people;
                }
            }
            Field::SpeechVoice => draft.speech.voice = value,
            Field::SpeechFormat => draft.speech.format = value,
            Field::CallVoice => draft.realtime.voice = value,
        });
    }

    fn set_flag(&mut self, flag: Flag, on: bool, cx: &mut Context<Self>) {
        self.edit(cx, move |draft| match flag {
            Flag::Timestamps => draft.transcription.timestamps = on,
            Flag::ProviderUpload => draft.privacy.allow_provider_upload = on,
            Flag::Microphone => draft.privacy.allow_microphone = on,
            Flag::Autoplay => draft.privacy.autoplay_speech = on,
        });
    }

    fn set_selection(
        &mut self,
        kind: MediaKind,
        selection: Option<ModelSelection>,
        cx: &mut Context<Self>,
    ) {
        self.edit(cx, move |draft| draft.selections.set(kind, selection));
    }

    /// Discards the draft and takes the saved settings.
    fn discard(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.saving {
            return;
        }
        if self.conflict
            && self
                .saved
                .as_ref()
                .is_some_and(|saved| saved.revision == self.base_revision)
        {
            self.reload_saved(cx);
        } else {
            self.reset_draft(cx);
        }
    }

    fn reset_draft(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.saved.clone() else {
            return;
        };
        self.draft = Some(saved.settings.clone());
        self.base_revision = saved.revision;
        self.conflict = false;
        self.show_text(&saved.settings, cx);
        self.message = None;
        cx.notify();
    }

    /// Reads the saved settings again. Unlike a reopen, this drops the draft.
    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        self.reload(true, cx);
    }

    /// Publishes the whole draft under the revision it was read at. A save made elsewhere blocks
    /// it until the draft is reloaded or discarded.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.reading || self.saving || self.conflict {
            return;
        }
        let (Some(saved), Some(draft)) = (self.saved.as_ref(), self.draft.as_ref()) else {
            return;
        };
        if !self.dirty(cx) || self.base_revision != saved.revision {
            return;
        }
        let raw = self.raw_text(cx);
        let changed_transcription = draft.transcription.timestamps
            != saved.settings.transcription.timestamps
            || draft.selections.transcription != saved.settings.selections.transcription;
        let message = if changed_transcription && timestamps_incompatible(draft) {
            Some(TIMESTAMPS.to_owned())
        } else if !raw[1]
            .trim()
            .parse::<u16>()
            .is_ok_and(|speed| SPEECH_SPEED_PERCENT.contains(&speed))
        {
            Some(format!(
                "Enter a speech speed from {} to {}%.",
                SPEECH_SPEED_PERCENT.start(),
                SPEECH_SPEED_PERCENT.end()
            ))
        } else if !raw[2]
            .trim()
            .parse::<u16>()
            .is_ok_and(|limit| CAPTURE_LIMIT_SECONDS.contains(&limit))
        {
            Some(format!(
                "Enter a recording limit from {} to {} seconds.",
                CAPTURE_LIMIT_SECONDS.start(),
                CAPTURE_LIMIT_SECONDS.end()
            ))
        } else {
            None
        };
        self.message = message;
        cx.notify();
        if self.message.is_some() {
            return;
        }
        self.saving = true;
        let request = SaveMediaSettings {
            expected_revision: saved.revision,
            settings: draft.clone(),
        };
        let submitted = draft.clone();
        let connection = self.session.connection.clone();
        let save = crate::net::spawn(cx, async move {
            if super::capture_settings_failures() {
                return Err(ClientError::Forbidden);
            }
            connection.save_media_settings(request).await
        });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |page, cx| {
                page.finish_save(result, &submitted, &raw, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_save(
        &mut self,
        result: Result<MediaSettingsView, ClientError>,
        submitted: &MediaSettings,
        raw: &[String; 3],
        cx: &mut Context<Self>,
    ) {
        self.saving = false;
        match result {
            Ok(view) => {
                self.base_revision = view.revision;
                if self.draft.as_ref() == Some(submitted) && &self.raw_text(cx) == raw {
                    self.draft = Some(view.settings.clone());
                    self.show_text(&view.settings, cx);
                }
                self.saved = Some(view);
                self.message = None;
            }
            Err(ClientError::Conflict) => {
                self.conflict = true;
                self.reload(false, cx);
            }
            Err(_) => crate::toast::show(SAVE_ERROR, cx),
        }
        cx.notify();
    }

    /// One row of segments for a choice field. The selected value is filled.
    fn choice_field(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        title: &'static str,
        field: Field,
        values: &[&str],
        current: &str,
    ) -> Div {
        let mut row = div().flex().flex_row().flex_wrap().gap(px(6.));
        for (index, value) in values.iter().enumerate() {
            let value = (*value).to_owned();
            let selected = value == current;
            let label = value.clone();
            let pick = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_choice(field, value.clone(), cx)
            });
            row = row.child(
                segment((title, index), &label, selected, theme)
                    .tab_index(0)
                    .focus(move |style| style.border_color(theme.secondary))
                    .on_click(pick),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.secondary)
                    .child(title),
            )
            .child(row)
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.choosing.take().is_some()
            || self.device_open.take().is_some()
            || self.inspecting.take().is_some()
        {
            cx.notify();
            true
        } else {
            false
        }
    }

    /// One media job, as the mock's row: its icon, its title and a summary of its options, and
    /// while it is on its model and a chevron to the options. The switch turns it on with the
    /// first model that can do it, or off.
    #[allow(clippy::too_many_arguments)]
    fn job_row(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        kind: MediaKind,
        choices: &[MediaChoice],
        selection: Option<&ModelSelection>,
        summary: String,
    ) -> Div {
        let offered: Vec<&MediaChoice> = choices
            .iter()
            .filter(|choice| choice.kind == kind)
            .collect();
        let on = selection.is_some();
        let first = offered
            .iter()
            .find_map(|choice| model_option(choice).1.cloned());
        let unavailable = !on && first.is_none();
        let (title, icon) = job_title(kind);
        let meta = if on {
            summary
        } else if unavailable && self.choices.is_some() {
            "No account can do this yet".to_owned()
        } else {
            String::new()
        };
        let toggle = switch(("media-job", kind as usize), on, theme)
            .when(unavailable, |switch| {
                switch
                    .opacity(0.45)
                    .cursor(gpui::CursorStyle::OperationNotAllowed)
            })
            .when(!unavailable, |switch| {
                switch.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.choosing = None;
                    let next = if on { None } else { first.clone() };
                    this.set_selection(kind, next, cx);
                }))
            });
        let open_options =
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.inspecting = Some(kind);
                cx.notify();
            };
        row(theme, false)
            .child(row_icon(icon, theme))
            .child(
                div()
                    .id(("media-output-options", kind as usize))
                    .flex_1()
                    .min_w_0()
                    .when(on, |title| {
                        title.cursor_pointer().on_click(cx.listener(open_options))
                    })
                    .child(row_text(title, meta, theme)),
            )
            .when(on, |row| {
                row.child(self.model_select(cx, theme, kind, &offered, selection))
            })
            .child(toggle)
            .when(on, |row| {
                row.child(
                    div()
                        .id(("media-job-open", kind as usize))
                        .cursor_pointer()
                        .on_click(cx.listener(open_options))
                        .child(chevron(theme)),
                )
            })
    }

    /// The model a job uses: the grey picker of the models that can do it. A saved model that is
    /// no longer offered stays listed, greyed out.
    fn model_select(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        kind: MediaKind,
        offered: &[&MediaChoice],
        selection: Option<&ModelSelection>,
    ) -> gpui::AnyElement {
        let mut labels: Vec<gpui::SharedString> = Vec::new();
        let mut selections: Vec<ModelSelection> = Vec::new();
        for choice in offered {
            if let (_, Some(model)) = model_option(choice) {
                // The model's own name, as the mock, unless two accounts offer the same one.
                let shared = offered
                    .iter()
                    .filter(|other| other.model_name == choice.model_name)
                    .count()
                    > 1;
                labels.push(if shared || choice.model_name.is_empty() {
                    choice.label.clone().into()
                } else {
                    choice.model_name.clone().into()
                });
                selections.push(model.clone());
            }
        }
        let mut selected =
            selection.and_then(|saved| selections.iter().position(|model| model == saved));
        let mut unavailable = None;
        if let (None, Some(saved)) = (selected, selection) {
            let name = match offered.iter().find(|choice| &choice.selection == saved) {
                Some(choice) if !choice.model_name.is_empty() => choice.model_name.clone(),
                Some(choice) => choice.label.clone(),
                None => match saved {
                    ModelSelection::Direct { model_id, .. } => model_id.clone(),
                    ModelSelection::PoolAlias { .. } => "Saved model".to_owned(),
                },
            };
            labels.insert(0, name.into());
            selections.insert(0, saved.clone());
            selected = Some(0);
            unavailable = Some(0);
        }
        let id = match kind {
            MediaKind::Image => "media-model-image",
            MediaKind::Video => "media-model-video",
            MediaKind::Transcription => "media-model-transcription",
            MediaKind::Speech => "media-model-speech",
            MediaKind::Realtime => "media-model-realtime",
        };
        super::layout::select_with_hint(
            id,
            200.,
            &labels,
            selected,
            self.choosing == Some(kind),
            false,
            "",
            unavailable,
            super::layout::SelectMenu::Floating,
            theme,
            cx,
            move |this: &mut Self, open, cx| {
                this.choosing = open.then_some(kind);
                cx.notify();
            },
            move |this: &mut Self, index, cx| {
                if let Some(model) = selections.get(index).cloned() {
                    this.set_selection(kind, Some(model), cx);
                }
            },
        )
    }

    /// A device picker. Kanto plays and records through the system's devices; the microphone can
    /// also be turned off.
    fn device_row(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        device: usize,
        microphone_on: bool,
    ) -> Div {
        let (title, icon, id): (&str, &'static str, &'static str) = if device == 0 {
            ("Microphone", icons::KIT_MIC, "media-microphone")
        } else {
            ("Speaker", icons::KIT_VOLUME, "media-speaker")
        };
        let options: Vec<gpui::SharedString> = if device == 0 {
            vec!["System default".into(), "Off".into()]
        } else {
            vec!["System default".into()]
        };
        let selected = Some(usize::from(device == 0 && !microphone_on));
        row(theme, false)
            .child(row_icon(icon, theme))
            .child(row_text(title, "", theme))
            .child(super::layout::select(
                id,
                200.,
                &options,
                selected,
                self.device_open == Some(device),
                false,
                theme,
                cx,
                move |this: &mut Self, open, cx| {
                    this.device_open = open.then_some(device);
                    cx.notify();
                },
                move |this: &mut Self, index, cx| {
                    if device == 0 {
                        this.set_flag(Flag::Microphone, index == 0, cx);
                    }
                },
            ))
    }

    fn flag(
        &self,
        cx: &mut Context<Self>,
        theme: Theme,
        id: usize,
        current: bool,
        flag: Flag,
        label: &'static str,
    ) -> Div {
        row(theme, matches!(flag, Flag::Autoplay | Flag::ProviderUpload))
            .child(row_text(label, "", theme))
            .child(
                switch(("media-flag", id), current, theme)
                    .when(matches!(flag, Flag::Timestamps), |switch| {
                        switch
                            .tab_index(0)
                            .focus(move |style| style.border_1().border_color(theme.secondary))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_flag(flag, !current, cx)
                    })),
            )
    }
}

/// A job's title and icon, as the mock lists them.
fn job_title(kind: MediaKind) -> (&'static str, &'static str) {
    match kind {
        MediaKind::Image => ("Image generation", icons::KIT_IMAGE),
        MediaKind::Video => ("Video generation", icons::KIT_PLAY),
        MediaKind::Transcription => ("Transcription", icons::LU_FILE_TEXT),
        MediaKind::Speech => ("Speech", icons::KIT_AUDIO),
        MediaKind::Realtime => ("Realtime voice", icons::KIT_MIC),
    }
}

/// The line under a job that is on: its main options, as the mock sums them up.
fn job_summary(kind: MediaKind, draft: &MediaSettings) -> String {
    match kind {
        MediaKind::Image => format!(
            "{} · {}",
            draft.image.size,
            draft.image.format.to_uppercase()
        ),
        MediaKind::Video => match draft.video.seconds {
            Some(seconds) => format!("{} · {seconds}s", draft.video.size),
            None => draft.video.size.clone(),
        },
        MediaKind::Transcription => draft
            .transcription
            .language
            .clone()
            .filter(|language| !language.is_empty())
            .unwrap_or_else(|| "Detect language".to_owned()),
        MediaKind::Speech => format!("{} · {}%", draft.speech.voice, draft.speech.speed_percent),
        MediaKind::Realtime => draft.realtime.voice.clone(),
    }
}

fn model_option(choice: &MediaChoice) -> (&str, Option<&ModelSelection>) {
    (&choice.label, choice.available.then_some(&choice.selection))
}

impl Render for MediaPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let mut page = div().flex().flex_col();
        let retry = || {
            outline_button("media-retry", "Retry", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.on_open(cx)))
        };
        if self.read_failed {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(alert("Couldn't load saved media settings.".into(), theme))
                    .child(retry()),
            );
        }
        if self.choices_failed {
            let message = if self.choices.is_some() {
                "Couldn't refresh media models."
            } else {
                "Couldn't load media models."
            };
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(note(message, theme))
                    .when(!self.read_failed && !self.reading, |line| {
                        line.child(retry())
                    }),
            );
        }
        if self.choices.as_ref().is_some_and(|choices| choices.partial) {
            page = page.child(note("Only some media models are listed.", theme));
        }
        let (Some(saved), Some(draft)) = (self.saved.clone(), self.draft.clone()) else {
            return page.when(self.reading, |page| {
                page.child(crate::motion::loading("Loading media settings", theme))
            });
        };
        let choices = self
            .choices
            .as_ref()
            .map_or(&[][..], |choices| choices.choices.as_slice());
        let mut models = card(theme);
        for kind in MediaKind::ALL {
            models = models.child(self.job_row(
                cx,
                theme,
                kind,
                choices,
                draft.selections.get(kind).as_ref(),
                job_summary(kind, &draft),
            ));
        }
        let supports_image_edit = draft
            .selections
            .get(MediaKind::Image)
            .as_ref()
            .and_then(|selected| {
                choices
                    .iter()
                    .find(|choice| &choice.selection == selected && choice.kind == MediaKind::Image)
            })
            .is_some_and(|choice| choice.supports_image_edit);
        let image = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.choice_field(cx, theme, "Size", Field::ImageSize, &IMAGE_SIZES, &draft.image.size))
            .child(self.choice_field(cx, theme, "Quality", Field::ImageQuality, &IMAGE_QUALITIES, &draft.image.quality))
            .child(self.choice_field(cx, theme, "Format", Field::ImageFormat, &IMAGE_FORMATS, &draft.image.format))
            .child(self.choice_field(cx, theme, "Background", Field::ImageBackground, &IMAGE_BACKGROUNDS, &draft.image.background))
            .when(supports_image_edit, |image| image.child(note(
                "JPEG can't be transparent. Editing takes one PNG, JPEG or WebP up to 4096px, with an optional PNG mask.",
                theme,
            )));

        let seconds = VIDEO_SECONDS.map(|seconds| seconds.to_string());
        let lengths: Vec<_> = std::iter::once(AUTOMATIC)
            .chain(seconds.iter().map(String::as_str))
            .collect();
        let length = draft.video.seconds.map(|seconds| seconds.to_string());
        let video = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.choice_field(
                cx,
                theme,
                "Size",
                Field::VideoSize,
                &VIDEO_SIZES,
                &draft.video.size,
            ))
            .child(self.choice_field(
                cx,
                theme,
                "Length (seconds)",
                Field::VideoLength,
                &lengths,
                length.as_deref().unwrap_or(AUTOMATIC),
            ))
            .child(note(
                format!(
                    "Automatic lets the model pick. Veo needs a fixed length: {} seconds.",
                    seconds.join(", ")
                ),
                theme,
            ))
            .child(self.choice_field(
                cx,
                theme,
                "People",
                Field::VideoPeople,
                &VIDEO_PEOPLE.map(|(label, _)| label),
                video_people_label(draft.video.people),
            ));

        let transcription = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(labelled(
                "Language code, like en (blank to detect)",
                input_at(self.language.clone(), theme, 240.),
                theme,
            ))
            .child(self.flag(
                cx,
                theme,
                0,
                draft.transcription.timestamps,
                Flag::Timestamps,
                "Include segment timestamps",
            ))
            .when(timestamps_incompatible(&draft), |body| {
                body.child(note(TIMESTAMPS, theme))
            })
            .child(note(
                "Dictation only fills in your draft. It never sends a message.",
                theme,
            ));

        let speech = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.choice_field(cx, theme, "Voice", Field::SpeechVoice, &SPEECH_VOICES, &draft.speech.voice))
            .child(self.choice_field(cx, theme, "Audio format", Field::SpeechFormat, &SPEECH_FORMATS, &draft.speech.format))
            .child(labelled(
                "Speech speed (%)",
                input_at(self.speed.clone(), theme, 120.),
                theme,
            ))
            .child(note(
                "Spoken replies are AI-generated. Only WAV plays here; other formats are saved as files. Speech uses the language of the text.",
                theme,
            ));

        let calls = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.choice_field(
                cx,
                theme,
                "Call voice",
                Field::CallVoice,
                &CALL_VOICES,
                &draft.realtime.voice,
            ))
            .child(note(
                "Calls need a model that supports live voice and count toward your usual limits.",
                theme,
            ));

        // Replies are read aloud by the Speech job, so the switch waits for it.
        let speech_off = draft.selections.speech.is_none();
        let autoplay = draft.privacy.autoplay_speech && !speech_off;
        let read_aloud = row(theme, true)
            .child(row_icon(icons::KIT_AUDIO, theme))
            .child(row_text(
                "Read replies aloud",
                if speech_off {
                    "Turn on Speech first"
                } else {
                    ""
                },
                theme,
            ))
            .child(
                switch(("media-flag", 3_usize), autoplay, theme)
                    .when(speech_off, |switch| {
                        switch
                            .opacity(0.45)
                            .cursor(gpui::CursorStyle::OperationNotAllowed)
                    })
                    .when(!speech_off, |switch| {
                        switch.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.set_flag(Flag::Autoplay, !autoplay, cx)
                        }))
                    }),
            );
        let upload = draft.privacy.allow_provider_upload;
        let upload_row = row(theme, true)
            .child(row_icon(icons::SHIELD, theme))
            .child(row_text("Send media to the provider", "", theme))
            .child(
                switch(("media-flag", 1_usize), upload, theme).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.set_flag(Flag::ProviderUpload, !upload, cx)
                    },
                )),
            );
        page = page
            .child(super::layout::group(
                "Voice",
                card(theme)
                    .child(self.device_row(cx, theme, 0, draft.privacy.allow_microphone))
                    .child(self.device_row(cx, theme, 1, draft.privacy.allow_microphone))
                    .child(read_aloud),
            ))
            .child(section("Media", models.child(upload_row)));

        let discard = cx.listener(|this, _: &ClickEvent, _, cx| this.discard(cx));
        let save = cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx));
        let reload = cx.listener(|this, _: &ClickEvent, _, cx| this.reload_saved(cx));
        let needs_reload = self.conflict || self.base_revision != saved.revision;
        let busy = self.reading || self.saving;
        if self.dirty(cx) || needs_reload {
            page = page.child(
                div()
                    .mt(px(24.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(theme.line)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        (if needs_reload {
                            alert(CONFLICT.into(), theme)
                        } else if let Some(message) = &self.message {
                            alert(message.clone(), theme)
                        } else {
                            note("Unsaved changes", theme)
                        })
                        .flex_1(),
                    )
                    .child(
                        outline_button("media-discard", "Discard", theme)
                            .when(busy, |button| button.opacity(0.5))
                            .when(!busy, |button| button.on_click(discard)),
                    )
                    .child(
                        super::layout::primary_action("media-save", "Save", self.saving, theme)
                            .when(busy || needs_reload, |button| button.opacity(0.5))
                            .when(!busy && !needs_reload, |button| button.on_click(save)),
                    ),
            );
        }
        if needs_reload {
            page = page.child(
                outline_button("media-reload", "Reload saved settings", theme)
                    .when(busy, |button| button.opacity(0.5))
                    .when(!busy, |button| button.on_click(reload)),
            );
        }
        if let Some(kind) = self.inspecting {
            let body = match kind {
                MediaKind::Image => image,
                MediaKind::Video => video,
                MediaKind::Transcription => transcription,
                MediaKind::Speech => speech,
                MediaKind::Realtime => calls.child(labelled(
                    "Recording limit (seconds)",
                    input_at(self.capture.clone(), theme, 120.),
                    theme,
                )),
            };
            let footer = div().flex().justify_end().child(
                primary_button("media-options-done", "Done", theme)
                    .focus_hover()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.inspecting = None;
                        cx.notify();
                    })),
            );
            page = page.child(modal::render(
                kind.label(),
                body,
                footer,
                theme,
                window,
                cx,
                |this, cx| {
                    this.inspecting = None;
                    cx.notify();
                },
            ));
        }
        page
    }
}
