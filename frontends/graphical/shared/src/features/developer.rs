//! Device-local visibility over backend-recorded context, never a prompt mutation.
use crate::{
    models::AppState,
    platform::preferences::{self, Preference},
    primitives::controls::{Button, Div},
};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_contracts::inspection::*;
use kanto_frontend_shared::presentation::usage::{last_reply_label, request_figures};
mod timeline;
pub(crate) use timeline::{timeline, Item, Position};

/// Display only: never read by admission, composer intent or provider adapters.
#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Visibility {
    show_stats: bool,
    show_context_injection: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Inspector {
    visibility: Signal<Visibility>,
    page: Signal<InspectionPage>,
    source: Signal<Option<super::run_view::Source>>,
    before: Signal<Option<i64>>,
    pending: Signal<bool>,
    ready: Signal<bool>,
    saving: Signal<bool>,
    notices: crate::features::notice::Notices,
    inspection_error: Signal<Option<(super::run_view::Source, String)>>,
    epoch: Signal<u64>,
    owner: ScopeId,
}
impl Inspector {
    fn page(self) -> InspectionPage {
        if self
            .source
            .read()
            .as_ref()
            .is_some_and(|source| source.current())
        {
            (self.page)()
        } else {
            InspectionPage::default()
        }
    }
    fn pending(self) -> bool {
        (self.pending)()
    }
    fn ready(self) -> bool {
        (self.ready)()
    }
    fn saving(self) -> bool {
        (self.saving)()
    }
    fn inspection_error(self) -> Option<String> {
        self.inspection_error
            .read()
            .as_ref()
            .filter(|(source, _)| source.current())
            .map(|(_, error)| error.clone())
    }
}
pub(crate) fn provide(mut app: Signal<AppState>) {
    let mut inspector = use_context_provider(|| Inspector {
        visibility: Signal::new(Visibility::default()),
        page: Signal::new(InspectionPage::default()),
        source: Signal::new(None),
        before: Signal::new(None),
        pending: Signal::new(false),
        ready: Signal::new(false),
        saving: Signal::new(false),
        notices: app.into(),
        inspection_error: Signal::new(None),
        epoch: Signal::new(0),
        owner: current_scope_id(),
    });
    use_effect(move || {
        spawn(async move {
            // An unreadable saved choice stays quiet: the default shows and the next change replaces it.
            if let Ok(Some(raw)) = preferences::load(Preference::Developer).await {
                if let Ok(enabled) = serde_json::from_str::<bool>(&raw) {
                    app.write().ui.developer_mode = enabled;
                }
            }
            if let Ok(Some(raw)) = preferences::load(Preference::TranscriptVisibility).await {
                if let Ok(value) = serde_json::from_str::<Visibility>(&raw) {
                    inspector.visibility.set(value);
                }
            }
            inspector.ready.set(true);
        });
    });
    let query = use_memo(move || {
        let state = app.read();
        (
            {
                let visibility = inspector.visibility.read();
                visibility.show_stats || visibility.show_context_injection
            },
            state.chat.selected_chat,
            (
                state.chat.developer_revision,
                state.chat.history.epoch,
                state.auth.selection_epoch.clone(),
                state.runtime.selection_epoch.clone(),
                state.projects.selected_id.clone(),
                state.chat.attachment_epoch,
                state.auth.binding.clone(),
            ),
        )
    });
    let mut previous_view = use_signal(|| None);
    use_effect(move || {
        let (enabled, chat, (_, _history, account, runtime, project, attachments, binding)) =
            query();
        let view = (
            enabled,
            chat,
            account,
            runtime,
            project,
            attachments,
            binding,
        );
        inspector
            .epoch
            .with_mut(|epoch| *epoch = epoch.wrapping_add(1));
        if previous_view.peek().as_ref() != Some(&view) {
            previous_view.set(Some(view));
            inspector.pending.set(false);
            inspector.inspection_error.set(None);
            inspector.before.set(None);
            inspector.page.set(InspectionPage::default());
        }
        // A new model turn must not collapse open rows or reset an older page.
        if enabled && chat > 0 {
            let before = *inspector.before.peek();
            refresh(app, inspector, before);
        }
    });
}
fn refresh(app: Signal<AppState>, mut inspector: Inspector, before: Option<i64>) {
    let source = super::run_view::capture(app);
    inspector
        .epoch
        .with_mut(|epoch| *epoch = epoch.wrapping_add(1));
    let epoch = *inspector.epoch.peek();
    inspector.before.set(before);
    inspector.pending.set(true);
    inspector.inspection_error.set(None);
    Runtime::current().spawn(inspector.owner, async move {
        let result = async {
            source
                .endpoint()?
                .inspect_context(InspectionRequest {
                    chat_id: source.chat_id,
                    before,
                    ..Default::default()
                })
                .await
        }
        .await;
        if !source.current() || *inspector.epoch.peek() != epoch {
            return;
        }
        inspector.pending.set(false);
        match result {
            Ok(page) => {
                inspector.source.set(Some(source));
                inspector.page.set(page);
            }
            Err(error) => inspector.inspection_error.set(Some((
                source,
                format!("Context inspection failed: {error}"),
            ))),
        }
    });
}
/// Phone › General › Chat: the visibility rows, saved with the wide page's.
#[component]
pub(crate) fn PhoneVisibilityRows() -> Element {
    use crate::features::settings::kit::{SkRow, SkSwitch};
    let inspector = try_use_context::<Inspector>();
    let value = inspector.map(|i| (i.visibility)()).unwrap_or_default();
    let busy = inspector.is_none_or(|i| !i.ready() || i.saving());
    rsx! {
        SkRow { title: "Response stats", icon: "chart", meta: "Time to first token, tokens and cache use under the composer",
            end: rsx! { SkSwitch { label: "Show response stats line", value: value.show_stats, disabled: busy,
                on_change: move |next| save_visibility(inspector, true, next) } } }
        SkRow { title: "Context sent to the model", icon: "eye", meta: "Show instructions and added context in the conversation",
            end: rsx! { SkSwitch { label: "Show all context injection", value: value.show_context_injection, disabled: busy,
                on_change: move |next| save_visibility(inspector, false, next) } } }
    }
}

fn save_visibility(inspector: Option<Inspector>, stats: bool, enabled: bool) {
    let Some(mut inspector) = inspector else {
        return;
    };
    if inspector.saving() || !inspector.ready() {
        return;
    }
    let mut next = *inspector.visibility.peek();
    if stats {
        next.show_stats = enabled;
    } else {
        next.show_context_injection = enabled;
    }
    inspector.saving.set(true);
    Runtime::current().spawn(inspector.owner, async move {
        let saved = match serde_json::to_string(&next) {
            Ok(raw) => preferences::save(Preference::TranscriptVisibility, raw).await,
            Err(_) => Err(String::new()),
        };
        match saved {
            Ok(()) => inspector.visibility.set(next),
            Err(_) => inspector
                .notices
                .show(crate::features::appearance::SAVE_ERROR),
        }
        inspector.saving.set(false);
    });
}

/// Wide General › Behaviour: response stats and context sent as kit rows.
#[component]
pub(crate) fn DesktopVisibilityRows() -> Element {
    use crate::features::settings::kit::{SkRow, SkSwitch};
    let inspector = try_use_context::<Inspector>();
    let value = inspector.map(|i| (i.visibility)()).unwrap_or_default();
    let busy = inspector.is_none_or(|i| !i.ready() || i.saving());
    rsx! {
        SkRow { title: "Response stats",
            end: rsx! { SkSwitch { label: "Response stats", value: value.show_stats, disabled: busy,
                on_change: move |next| save_visibility(inspector, true, next) } } }
        SkRow { title: "Show context sent to the model",
            end: rsx! { SkSwitch { label: "Show context sent to the model", value: value.show_context_injection, disabled: busy,
                on_change: move |next| save_visibility(inspector, false, next) } } }
    }
}

#[component]
pub(crate) fn ContextControls(app: Signal<AppState>) -> Element {
    let _selection = app.read().chat.selected_chat;
    let Some(inspector) = try_use_context::<Inspector>() else {
        return rsx! {};
    };
    if !inspector.visibility.read().show_context_injection {
        return rsx! {};
    }
    let page = inspector.page();
    let error = inspector.inspection_error();
    rsx! {
        Div { class:"flex flex-wrap items-center gap-2 text-xs text-kanto-muted",aria_label:"Recorded context navigation",
            // The latest context reloads by itself; this only returns from older pages.
            if (inspector.before)().is_some() {
                Button {class:"kanto-button",disabled:inspector.pending(),onclick:move |_|refresh(app,inspector,None),"Latest context"}
            }
            if let Some(before)=page.next_before { Button {class:"kanto-button",disabled:inspector.pending(),onclick:move |_|refresh(app,inspector,Some(before)),"Older context"} }
            if let Some(error) = error {
                InspectionFailure { app, inspector, error }
            } else if page.injections.is_empty() && page.baseline.is_none() && !inspector.pending() {
                span { "No recorded context available." }
            }
        }
    }
}
#[component]
fn InspectionFailure(app: Signal<AppState>, inspector: Inspector, error: String) -> Element {
    rsx! {
        Div { class: "flex flex-wrap items-center gap-2 text-xs",
            p { role: "status", class: "text-kanto-danger", "{error}" }
            Button { class: "kanto-button", disabled: inspector.pending(),
                onclick: move |_| {
                    let before = *inspector.before.peek();
                    refresh(app, inspector, before);
                }, "Retry" }
        }
    }
}

#[component]
pub(crate) fn CompactionMarker(app: Signal<AppState>, id: i64, label: String) -> Element {
    rsx! { InjectionRow {app,load_on_open:true,entry:Injection {id,label,role:"continuation context".into(),text:String::new(),total_chars:0,after_message:Some(id),after_tool_call:None,position_known:true}} }
}

#[component]
pub(crate) fn InjectionRow(
    app: Signal<AppState>,
    entry: Injection,
    #[props(default)] position: Position,
    #[props(default)] load_on_open: bool,
) -> Element {
    let compacted = entry.role == "continuation context";
    let load_on_open = load_on_open || (compacted && entry.text.is_empty());
    let mut open = use_signal(|| false);
    let mut loaded = use_signal(|| None::<(super::run_view::Source, Injection, u32)>);
    // The page owns the first chunk; only explicit reads use the row's local cache.
    let _chat = app.read().chat.selected_chat;
    let chunk = loaded
        .read()
        .as_ref()
        .filter(|(source, value, _)| source.current() && value.id == entry.id)
        .map(|(_, value, offset)| (value.text.clone(), value.total_chars, *offset))
        .or_else(|| (!load_on_open).then(|| (entry.text.clone(), entry.total_chars, 0)));
    let needs_load = chunk.is_none();
    let mut pending = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let id = entry.id;
    let mut load = move |next: u32| {
        if pending() {
            return;
        }
        let source = super::run_view::capture(app);
        pending.set(true);
        spawn(async move {
            let result = async {
                source
                    .endpoint()?
                    .inspect_context(InspectionRequest {
                        chat_id: source.chat_id,
                        message_id: Some(id),
                        offset: next,
                        ..Default::default()
                    })
                    .await
            }
            .await;
            if let Ok(mut value) = pending.try_write() {
                *value = false;
            }
            if !source.current() {
                return;
            }
            match result {
                Ok(page) => {
                    if let Some(value) = page.injections.into_iter().find(|e| e.id == id) {
                        loaded.set(Some((source, value, next)));
                        error.set(None)
                    } else {
                        error.set(Some("Capture unavailable.".into()))
                    }
                }
                Err(failure) => error.set(Some(format!("Could not load context: {failure}"))),
            }
        });
    };
    rsx! {
        Div {class:"min-w-0",
            Button {class:"flex min-h-11 w-full items-center gap-2 rounded-md border-0 bg-transparent text-left text-[13px] text-kanto-secondary focus-visible:outline-2 focus-visible:outline-kanto-accent",aria_expanded:open().to_string(),onclick:move |_| { if !open() && needs_load { load(0); } open.toggle(); },
                if compacted {
                    span {class:"min-w-2 flex-1 border-t border-kanto-border","aria-hidden":"true"}
                    span {class:"shrink-0 text-xs", "{entry.label}"}
                    svg {width:"14",height:"14",view_box:"0 0 24 24",fill:"none",stroke:"currentColor",stroke_width:"1.6",class:if open(){"rotate-180"}else{""},"aria-hidden":"true",path {d:"m6 9 6 6 6-6"}}
                    span {class:"min-w-2 flex-1 border-t border-kanto-border","aria-hidden":"true"}
                } else {
                    svg {width:"16",height:"16",view_box:"0 0 24 24",fill:"none",stroke:"currentColor",stroke_width:"1.6","aria-hidden":"true",
                        path {d: if entry.role == "tools" { "M5 3h10l4 4v14H5zM14 3v5h5M8 12h8M8 16h8" } else { "M4 3h16M4 21h16M3 12h7m-3-3 3 3-3 3M14 7h6v10h-6" }}
                    }
                    span {class:"min-w-0 [overflow-wrap:anywhere]","{shown_label(&entry.label)}"}
                    if let Some(role) = role_note(&entry.role) { span {class:"text-xs text-kanto-muted","{role}"} }
                }
                if position == Position::BeforeHistory { span { class: "text-xs text-kanto-muted", "Before loaded messages" } }
                else if !entry.position_known { span { class: "text-xs text-kanto-muted", "Position approximate" } }
                else if position == Position::Pending { span { class: "text-xs text-kanto-muted", "Position pending sync" } }
            }
            if open() {
                p {class:"mb-2 text-xs text-kanto-muted",
                    if compacted {"Context the model continued from, in order. Encrypted provider data is shown as placeholders."}
                    else {"What Kanto sent. Provider-side instructions aren't included."}
                }
                if let Some((content, total_chars, offset)) = chunk {
                    pre { class: "tool-code overflow-x-auto whitespace-pre-wrap text-kanto-secondary [overflow-wrap:anywhere]", "{content}" }
                    crate::components::shared::copy_button::CopyButton { content: content.clone(), label: "Copy displayed context", copied_label: "Context copied" }
                    if total_chars > 4096 {
                        Div { class: "flex flex-wrap items-center gap-2 text-xs",
                            Button { class: "kanto-button", disabled: pending() || offset == 0, onclick: move |_| load(offset.saturating_sub(4096)), "Earlier text" }
                            span { "Characters {offset + 1}–{(u64::from(offset) + content.chars().count() as u64).min(total_chars)} of {total_chars}" }
                            Button { class: "kanto-button", disabled: pending() || u64::from(offset) + 4096 >= total_chars, onclick: move |_| load(offset + 4096), "Later text" }
                        }
                    }
                } else {
                    Button {class:"kanto-button min-h-11 sk-busy-control",disabled:pending(),aria_busy:pending(),onclick:move |_|load(0),crate::features::settings::kit::BusyLabel { label: "Load continuation context", busy: pending() }}
                }
                if let Some(error)=error() {p {role:"status",class:"text-xs text-kanto-danger","{error}"}}
            }
        }
    }
}
/// The stats line. Inline it sits in the project row under the composer; on
/// phones it is its own row below the composer.
#[component]
pub(crate) fn MetricsFooter(app: Signal<AppState>, #[props(default)] inline: bool) -> Element {
    // Source::current reads the matching runtime/principal/project/chat epochs.
    // Subscribe to selection changes even when the metrics page itself is unchanged.
    let _selection = app.read().chat.selected_chat;
    let Some(inspector) = try_use_context::<Inspector>() else {
        return rsx! {};
    };
    if !inspector.visibility.read().show_stats {
        return rsx! {};
    }
    let metrics = inspector.page().metrics;
    let error = if inspector.visibility.read().show_context_injection {
        None
    } else {
        inspector.inspection_error()
    };
    rsx! {
        if let Some(metrics) = metrics {
            {metrics_line(&metrics, inline)}
        }
        if let Some(error) = error {
            InspectionFailure { app, inspector, error }
        }
    }
}

fn metrics_line(metrics: &RequestMetrics, inline: bool) -> Element {
    if inline {
        // The wide strip: the last reply in plain words, nothing when no
        // figure is known.
        let last = last_reply_label(metrics);
        if last.is_empty() {
            return rsx! {};
        }
        let title = format!(
            "{} / {} · {}",
            metrics.provider,
            metrics.model,
            metrics_label(metrics)
        );
        return rsx! { Div { class: "developer-metrics request-stats", aria_label: "Last reply", title, "{last}" } };
    }
    let summary = metrics_summary(metrics);
    let title = format!(
        "{} / {} · {} · TTFT: time to first output. TPS: output tokens per second. ch%: share of input read from cache.",
        metrics.provider,
        metrics.model,
        metrics_label(metrics)
    );
    rsx! { Div {class:"developer-metrics mx-auto w-full max-w-[840px] shrink-0 px-5 pt-2 pb-5 text-center text-xs leading-relaxed tabular-nums text-kanto-muted",title,"{summary}"} }
}
/// The short line the mock shows: TTFT, TPS and ch% for the last request.
fn metrics_summary(m: &RequestMetrics) -> String {
    let (ttft, rate, hit) = request_figures(m);
    let whole = |n: Option<f64>| n.map_or("—".into(), |n| format!("{n:.0}"));
    let ttft = ttft.map_or("—".into(), |s| format!("{s:.2}s"));
    format!("TTFT {ttft} · TPS {} · ch% {}", whole(rate), whole(hit))
}
/// The row's name without storage notes such as "replayed data".
fn shown_label(label: &str) -> &str {
    label.strip_suffix(" · replayed data").unwrap_or(label)
}
/// How the text was sent, when the name doesn't already say it.
fn role_note(role: &str) -> Option<String> {
    match role {
        "system" | "system update" => None,
        "tools" => Some("Tool list".into()),
        other => Some(format!("Sent as {other} message")),
    }
}
fn metrics_label(m: &RequestMetrics) -> String {
    let count = |n: Option<u64>| n.map_or("—".into(), |n| n.to_string());
    let (ttft, rate, hit) = request_figures(m);
    let ttft = ttft.map_or("—".into(), |s| format!("{s:.2}s"));
    let rate = rate.map_or("—".into(), |n| format!("{n:.1}"));
    let cache_hit = hit.map_or("—".into(), |n| format!("{n:.1}"));
    let cache_count = |cached: Option<u64>| {
        cached.filter(|cached| m.input_tokens.is_none_or(|input| *cached <= input))
    };
    format!(
        "Last measured {} · TTFT {ttft} · {rate} tok/s · in {} / out {} · ch% {cache_hit} · cache read {} / write {} · {:.2}s request",
        m.purpose,
        count(m.input_tokens),
        count(m.output_tokens),
        count(cache_count(m.cache_read_tokens)),
        count(cache_count(m.cache_write_tokens)),
        m.elapsed_ms as f64 / 1000.0
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn scene(
        (control, measured): (
            std::rc::Rc<std::cell::RefCell<Option<Signal<AppState>>>>,
            bool,
        ),
    ) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.ui.developer_mode = false;
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "inspection-owner".into(),
                session_id: "b".repeat(64),
            });
            state.auth.principal_id = Some("inspection-owner".into());
            state
        });
        crate::features::authority_retirement::fixtures::provide(app);
        *control.borrow_mut() = Some(app);
        let inspector = Inspector {
            visibility: use_signal(|| Visibility {
                show_stats: true,
                show_context_injection: false,
            }),
            page: use_signal(move || InspectionPage {
                metrics: measured.then(|| RequestMetrics {
                    input_tokens: Some(99),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            source: use_signal(|| Some(super::super::run_view::capture(app))),
            before: use_signal(|| None),
            pending: use_signal(|| false),
            ready: use_signal(|| true),
            saving: use_signal(|| false),
            notices: app.into(),
            inspection_error: use_signal(|| None),
            epoch: use_signal(|| 0),
            owner: current_scope_id(),
        };
        use_context_provider(|| inspector);
        rsx! {
            InjectionRow {app,entry:Injection {id:1,label:"System prompt <not markup>".into(),role:"system".into(),text:"actual captured text".into(),total_chars:20,after_message:Some(0),after_tool_call:None,position_known:true}}
            MetricsFooter {app}
        }
    }
    #[test]
    fn inspection_row_has_an_insert_icon_and_metrics_use_centered_padded_markup() {
        let control = std::rc::Rc::new(std::cell::RefCell::new(None));
        let mut dom = VirtualDom::new_with_props(scene, (control.clone(), true));
        dom.rebuild_in_place();
        crate::features::authority_retirement::fixtures::settle(&mut dom);
        let html = dioxus::ssr::pre_render(&dom);
        assert!(
            html.contains("System prompt") && html.contains("not markup"),
            "{html}"
        );
        assert!(
            !html.contains("<not markup>"),
            "labels must remain escaped: {html}"
        );
        assert!(html.contains("M4 3h16M4 21h16M3 12h7m-3-3 3 3-3 3M14 7h6v10h-6"));
        assert!(!html.contains("M12 3v12m-4-4"));
        assert!(html.contains("developer-metrics"));
        assert!(html.contains("pb-5 text-center"));
        assert!(html.contains("in 99 / out —"));
        let mut app = control.borrow().unwrap();
        app.with_mut(|state| state.chat.selected_chat = 42);
        dom.render_immediate_to_vec();
        let changed = dioxus::ssr::pre_render(&dom);
        assert!(
            !changed.contains("in 99 / out —"),
            "a previous chat's metrics must be hidden immediately"
        );
        assert!(!changed.contains("Request metrics unavailable"));
        assert!(
            !changed.contains("developer-metrics"),
            "no empty metrics row or reserved spacing: {changed}"
        );
    }
    #[test]
    fn no_measurements_render_no_metrics_placeholder_or_footer() {
        let mut dom = VirtualDom::new_with_props(scene, (Default::default(), false));
        dom.rebuild_in_place();
        crate::features::authority_retirement::fixtures::settle(&mut dom);
        let html = dioxus::ssr::pre_render(&dom);
        assert!(!html.contains("developer-metrics"));
        assert!(!html.contains("Request metrics unavailable"));
        assert!(
            html.contains("System prompt"),
            "other developer content remains available"
        );
    }
    #[test]
    fn cache_hit_percentage_uses_inclusive_input_and_preserves_unknown_counts() {
        for (cached, input, expected) in [
            (None, Some(100), "—"),
            (Some(0), None, "—"),
            (Some(0), Some(0), "—"),
            (Some(101), Some(100), "—"),
            (Some(0), Some(100), "0.0"),
            (Some(1), Some(3), "33.3"),
            (Some(75), Some(100), "75.0"),
            (Some(u64::MAX), Some(u64::MAX), "100.0"),
        ] {
            let metrics = RequestMetrics {
                cache_read_tokens: cached,
                input_tokens: input,
                cache_write_tokens: Some(25),
                ..Default::default()
            };
            assert!(metrics_label(&metrics).contains(&format!("ch% {expected} ·")));
        }
    }
    #[test]
    fn compaction_marker_is_available_without_developer_mode_and_loads_details_on_demand() {
        fn marker() -> Element {
            let app = use_signal(AppState::default);
            rsx! { CompactionMarker { app, id:42, label:"Compaction · Native" } }
        }
        let mut dom = VirtualDom::new(marker);
        dom.rebuild_in_place();
        let html = dioxus::ssr::pre_render(&dom);
        assert!(html.contains("Compaction · Native"));
        assert!(html.contains("border-t border-kanto-border"));
        assert!(html.contains("aria-expanded=\"false\""));
        assert!(
            !html.contains("tool-code"),
            "Closed markers must not eagerly expose/load context"
        );
        assert!(!html.contains("developer-metrics"));
    }
    #[test]
    fn inconsistent_timing_and_cache_counts_stay_unknown() {
        let metrics = RequestMetrics {
            ttft_ms: Some(2000),
            elapsed_ms: 1000,
            generation_ms: Some(500),
            input_tokens: Some(10),
            output_tokens: Some(100),
            cache_read_tokens: Some(11),
            cache_write_tokens: Some(12),
            ..Default::default()
        };
        let label = metrics_label(&metrics);
        assert!(
            label.contains("TTFT —") && label.contains("— tok/s"),
            "{label}"
        );
        assert!(
            label.contains("cache read — / write —") && label.contains("ch% —"),
            "{label}"
        );
        let label = metrics_label(&RequestMetrics {
            ttft_ms: Some(200),
            elapsed_ms: 1000,
            generation_ms: Some(500),
            output_tokens: Some(100),
            ..Default::default()
        });
        assert!(
            label.contains("TTFT 0.20s") && label.contains("200.0 tok/s"),
            "{label}"
        );
    }

    #[test]
    fn visibility_defaults_and_saved_choices_are_independent() {
        assert_eq!(
            serde_json::to_string(&Visibility::default()).unwrap(),
            r#"{"showStats":false,"showContextInjection":false}"#
        );
        for stats in [false, true] {
            for context in [false, true] {
                let value = Visibility {
                    show_stats: stats,
                    show_context_injection: context,
                };
                let restored: Visibility =
                    serde_json::from_str(&serde_json::to_string(&value).unwrap()).unwrap();
                assert!(restored == value);
            }
        }
        let partial: Visibility = serde_json::from_str(r#"{"showStats":true}"#).unwrap();
        assert!(partial.show_stats && !partial.show_context_injection);
    }

    #[test]
    fn the_inline_line_is_short_like_the_mock() {
        let metrics = RequestMetrics {
            ttft_ms: Some(1540),
            elapsed_ms: 2000,
            generation_ms: Some(400),
            input_tokens: Some(200),
            output_tokens: Some(68),
            cache_read_tokens: Some(190),
            ..Default::default()
        };
        assert_eq!(metrics_summary(&metrics), "TTFT 1.54s · TPS 170 · ch% 95");
        assert_eq!(
            metrics_summary(&RequestMetrics::default()),
            "TTFT — · TPS — · ch% —"
        );
        assert_eq!(
            last_reply_label(&metrics),
            "1.54 s to first token · 170 tok/s · 95% cached"
        );
        assert_eq!(last_reply_label(&RequestMetrics::default()), "");
        let cached_only = RequestMetrics {
            input_tokens: Some(100),
            cache_read_tokens: Some(40),
            ..Default::default()
        };
        assert_eq!(last_reply_label(&cached_only), "40% cached");
    }
    #[test]
    fn metrics_do_not_turn_unknown_counts_into_zero() {
        let label = metrics_label(&RequestMetrics::default());
        assert!(label.contains("TTFT —"));
        assert!(label.contains("cache read — / write —"));
        let m = RequestMetrics {
            output_tokens: Some(100),
            generation_ms: Some(2000),
            ..Default::default()
        };
        assert_eq!(m.tokens_per_second(), Some(50.0));
    }
}
