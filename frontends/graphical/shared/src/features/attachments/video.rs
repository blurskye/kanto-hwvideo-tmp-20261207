//! Video posters and the browser player over a local blob or the daemon media route.
use super::*;
use crate::platform::diagnostics::media as log;
use std::rc::Rc;
mod cache;
pub(super) use cache::Cache;

#[derive(Clone)]
pub(super) struct Local(pub Rc<selection::Image>);
impl PartialEq for Local {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

// Browsing tiles must not allocate decoders, issue range reads or register
// native asset handlers. Playback belongs only to the explicit root preview.
#[component]
pub(super) fn Poster() -> Element {
    rsx! {
        div { class: "attachment-video-poster", aria_hidden: "true",
            svg { view_box: "0 0 24 24", width: "28", height: "28", fill: "none", stroke: "currentColor", stroke_width: "1.5", stroke_linejoin: "round",
                rect { x: "3", y: "6", width: "13", height: "12", rx: "2" }
                path { d: "M16 9l5-3v12l-5-3" }
            }
        }
    }
}

#[component]
pub(super) fn Player(
    app: Signal<AppState>,
    file: StoredAttachment,
    #[props(default)] local: Option<Local>,
    #[props(default)] poster: Option<Rc<selection::Image>>,
) -> Element {
    let target = Target::capture(&app.peek());
    let source = run_view::capture(app);
    let mut failed = use_signal(|| false);
    let media_id = use_hook(|| {
        let id = crate::platform::clock::now_nanos();
        log(format!(
            "player={id} mount local={} bytes={}",
            local.is_some(),
            file.size
        ));
        id
    });
    use_drop(move || log(format!("player={media_id} unmount")));
    let pending_source = file.id.is_empty() && (local.is_none() || file.size == 0);
    let url = {
        let _ = source;
        local
            .as_ref()
            .map(|file| file.0 .0.clone())
            .or_else(|| {
                let binding = target.binding.as_ref()?;
                let project = target.directory(&app.peek())?;
                if file.id.is_empty() {
                    return None;
                }
                use kanto_contracts::attachments::media::encode_segment as e;
                Some(format!(
                    "/media/attachments/{}/{}/{}/{}",
                    e(&binding.runtime_id),
                    e(&binding.session_id),
                    e(&project),
                    e(&file.id)
                ))
            })
            .unwrap_or_default()
    };
    let waiting = pending_source || url.is_empty();
    rsx! {
        if !waiting && !failed() {
            crate::primitives::controls::Video { class: "media-preview-video",
                src: url, poster: poster.as_ref().map(ToString::to_string), controls: true,
                playsinline: true, preload: "metadata",
                aria_label: "Play {file.name}", tabindex: "0",
                onloadedmetadata: move |_| log(format!("player={media_id} metadata ready")),
                onplaying: move |_| log(format!("player={media_id} playing")),
                onpause: move |_| log(format!("player={media_id} paused")),
                onseeking: move |_| log(format!("player={media_id} seeking")),
                onseeked: move |_| log(format!("player={media_id} seeked")),
                onstalled: move |_| log(format!("player={media_id} stalled")),
                onended: move |_| log(format!("player={media_id} ended")),
                onerror: move |_| { log(format!("player={media_id} media error")); failed.set(true); },
            }
        }
        if failed() { p { class: "media-preview-error", role: "alert", "This video could not be played on this device." } }
        if waiting { p { class: "media-preview-error", role: "status", "Video will be ready when the upload finishes." } }
    }
}
