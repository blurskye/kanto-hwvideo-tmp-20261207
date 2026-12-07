//! Shared image/default-avatar control. Key editors by profile identity so a
//! dismissed picker cannot publish into a different profile's draft.
use crate::{
    models::AppState,
    primitives::controls::{Button, Div, Form, Input},
};
use dioxus::prelude::*;

/// An uploaded picture, else a plain outline icon: never initials or a tile.
#[component]
pub(crate) fn Avatar(value: String, #[props(default = "agent")] icon: &'static str) -> Element {
    let mut broken = use_signal(|| false);
    use_effect(use_reactive!(|value| {
        let _ = value;
        broken.set(false);
    }));
    rsx! {span {class:"profile-avatar",aria_hidden:"true",
        if kanto_contracts::avatars::raster(&value) && !broken() {
            img {src:value,alt:"",draggable:"false",onerror:move |_|broken.set(true)}
        } else {crate::components::shared::icons::MatchIcon {name:icon.to_string()}}
    }}
}

#[derive(Clone)]
struct Selection {
    source: super::run_view::Source,
    before: String,
    ticket: super::draft::Edit,
}
impl Selection {
    fn current(&self, value: &str, ticket: &super::draft::Edit, disabled: bool) -> bool {
        !disabled && self.before == value && self.ticket == *ticket && self.source.runtime_current()
    }
}

#[component]
pub(crate) fn AvatarEditor(
    app: Signal<AppState>,
    value: String,
    on_change: EventHandler<String>,
    #[props(default)] disabled: bool,
    /// The outline icon while there is no picture: a bot, or a laptop for this device.
    #[props(default = "agent")]
    icon: &'static str,
    #[props(default)] preview_class: String,
    #[props(default)] on_busy: EventHandler<bool>,
    /// A rounded square instead of a circle.
    #[props(default)]
    square: bool,
    /// Shown while there is no picture, instead of the outline icon (a bot's face).
    #[props(default)]
    placeholder: Option<Element>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| false);
    let mut ticket = use_signal(super::draft::Edit::default);
    let current = use_memo(use_reactive!(|value| value));
    let blocked = use_memo(use_reactive!(|disabled| disabled));
    use_effect(move || {
        if blocked() {
            ticket.set(Default::default());
            busy.set(false);
            on_busy.call(false);
        }
    });
    let picker = {
        // Reuse the attachment owner's actual native/browser return correlation.
        // The avatar owner captures its own profile draft BEFORE default click
        // activation opens the dialog, never from the returned change event.
        use super::attachments::acquisition::{input_name, returned_files, RETURN_TICKET};
        let mut name = use_signal(|| None::<String>);
        use_effect(move || {
            if name.peek().is_none() {
                name.set(Some(input_name()));
            }
        });
        let mut selection = use_signal(|| None::<Selection>);
        let change_name = name();
        let cancel_name = name();
        rsx! {Form {class:"contents",onsubmit:move |event:FormEvent|event.prevent_default(),
            input {r#type:"hidden",name:RETURN_TICKET,value:name()}
            label {class:"avatar-upload",aria_busy:busy(),
                AvatarEditPreview {value:value.clone(),icon,preview_class,placeholder:placeholder.clone()}
                Input {key:"{change_name:?}",r#type:"file",name:name(),accept:"image/*,.svg",aria_label:"Change avatar",disabled:disabled || busy() || name().is_none(),
                    onclick:move |event:MouseEvent| {
                        if blocked() || busy() || name.peek().is_none() {event.prevent_default();return;}
                        if selection.peek().is_some() {
                            ticket.set(Default::default());selection.set(None);name.set(Some(input_name()));
                            event.prevent_default();return;
                        }
                        ticket.set(Default::default());
                        selection.set(Some(Selection {source:super::run_view::capture(app),before:current(),ticket:ticket()}));
                        busy.set(true);error.set(false);on_busy.call(true);
                    },
                    onkeydown:move |event:KeyboardEvent| {
                        let activating = event.key() == Key::Enter || event.key() == Key::Character(" ".into());
                        if event.is_auto_repeating() && activating {event.prevent_default();}
                    },
                    oncancel:move |_:dioxus::html::CancelEvent| {
                        // Native cancellation is a correlated form return below.
                        // Browser cancellation belongs to this mounted input.
                        #[cfg(target_arch="wasm32")]
                        if name() == cancel_name {
                            selection.set(None);ticket.set(Default::default());name.set(Some(input_name()));
                            busy.set(false);on_busy.call(false);
                        }
                        #[cfg(not(target_arch="wasm32"))]
                        let _ = &cancel_name;
                    },
                    onchange:move |event:FormEvent| {
                        let Some(return_name)=change_name.as_deref() else{return;};
                        let Some(files)=returned_files(&event,return_name) else{return;};
                        if name.peek().as_deref()!=Some(return_name) {return;}
                        let owner=selection.take();name.set(Some(input_name()));
                        let Some(owner)=owner else {busy.set(false);on_busy.call(false);return;};
                        let Some(file)=files.into_iter().next() else {
                            ticket.set(Default::default());busy.set(false);on_busy.call(false);return;
                        };
                        if !owner.current(&current(), &ticket(), blocked()) {
                            busy.set(false);on_busy.call(false);return;
                        }
                        spawn(async move {
                            let result=crate::platform::avatar::photo(file).await;
                            if !ticket.try_peek().is_ok_and(|now| *now == owner.ticket) {return;}
                            busy.set(false);on_busy.call(false);
                            if !owner.current(&current(), &ticket(), blocked()) {return;}
                            match result {Ok(value)=>on_change.call(value),Err(_)=>error.set(true)}
                        });
                    }
                }
            }
        }}
    };
    rsx! {Div {class:if square {"avatar-editor square"} else {"avatar-editor"},aria_label:"Avatar",
        {picker}
        if kanto_contracts::avatars::raster(&value) {
            Button {class:"avatar-remove",disabled:disabled || busy(),onclick:move |_|{ticket.set(Default::default());error.set(false);on_change.call("agent".into());},"Remove avatar"}
        }
        if busy(){crate::components::shared::loading::LoadingMark { label: "Opening image" }}
        if error(){p {class:"text-xs text-kanto-danger",role:"alert","Couldn’t open this image."}}
    }}
}

#[component]
fn AvatarEditPreview(
    value: String,
    icon: &'static str,
    preview_class: String,
    placeholder: Option<Element>,
) -> Element {
    let picture = kanto_contracts::avatars::raster(&value);
    rsx! {
        span {class:"avatar-editor-preview {preview_class}",
            if let Some(placeholder) = placeholder.filter(|_| !picture) {{placeholder}} else {Avatar {value,icon}}
        }
        span {class:"avatar-camera",aria_hidden:"true",
            svg {view_box:"0 0 24 24",style:crate::components::shared::icons::OUTLINE_ICON_STYLE,
                path {d:"M8 5 9.5 3h5L16 5h4a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h4Z"}
                circle {cx:"12",cy:"12",r:"4"}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_belongs_to_pre_open_runtime_value_and_draft_ticket() {
        fn fixture() -> Element {
            let mut app = use_signal(AppState::default);
            let ticket = super::super::draft::Edit::default();
            let selection = Selection {
                source: super::super::run_view::capture(app),
                before: "agent".into(),
                ticket: ticket.clone(),
            };
            assert!(selection.current("agent", &ticket, false));
            assert!(!selection.current("new image", &ticket, false));
            assert!(!selection.current("agent", &Default::default(), false));
            assert!(!selection.current("agent", &ticket, true));
            let old = app.peek().runtime.selection_epoch.clone();
            app.write().runtime.selection_epoch = Default::default();
            assert!(!selection.current("agent", &ticket, false));
            app.write().runtime.selection_epoch = old;
            app.write().auth.selection_epoch = Default::default();
            assert!(!selection.current("agent", &ticket, false));
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }
    #[test]
    fn initial_picker_output_has_no_process_nonce_or_enabled_ssr_acquisition() {
        fn fixture() -> Element {
            let app = use_signal(AppState::default);
            rsx! {AvatarEditor {app,value:"agent",icon:"laptop",on_change:|_|{}}}
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Change avatar"));
        assert!(!html.contains(">MP<"), "no initials");
        assert!(
            html.contains("M20.054 15.987H3.946"),
            "a device without a picture is a laptop"
        );
        assert!(!html.contains("kanto-attachment-picker-"));
        assert!(!html.contains("Remove avatar"));
    }
}
