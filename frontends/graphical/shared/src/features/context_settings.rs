//! The machine's context settings, saved as one configuration with CAS: the
//! extension instructions every agent gets (on the Prompts page) and when a
//! chat compacts (on the Models page). Each change saves on its own.
mod budget;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
mod sections;
mod state;
use crate::{
    features::{
        run_view,
        settings_services::{retry_read, RequestOwner},
    },
    models::AppState,
    primitives::controls::{Button, Div},
};
use dioxus::prelude::*;
use kanto_client::{
    configuration::ConfigurationConnection, connection::ClientError,
    extension_settings::ExtensionSettingsConnection,
};
use kanto_contracts::configuration::{CompactionMode, Configuration};
use kanto_contracts::extension_settings::ExtensionView;
use state::{Draft, Reviewed};

/// One retained configuration draft and the owner that saves it.
#[derive(Clone)]
struct ContextEditor {
    app: Signal<AppState>,
    draft: Signal<Option<Draft>>,
    error: Signal<Option<String>>,
    retry: Signal<u64>,
    source: RequestOwner,
    review_source: Signal<RequestOwner>,
}

/// Loads the configuration once and saves each finished change once. A
/// conflict needs review; other definite failures wait for the next change.
fn use_context_editor(app: Signal<AppState>) -> ContextEditor {
    let mut draft = use_signal(|| None::<Draft>);
    let mut error = use_signal(|| None::<String>);
    let retry = use_signal(|| 0u64);
    let source = use_hook(move || RequestOwner::machine(run_view::capture(app)));
    let review_source = use_signal(|| source.clone());
    let load_source = source.clone();
    use_effect(move || {
        let generation = retry();
        if draft.peek().is_some() {
            return;
        }
        let source = load_source.clone();
        spawn(async move {
            let current = || source.current() && retry() == generation && draft.peek().is_none();
            let result = retry_read(current, || async {
                source.revalidate().await?;
                if !current() {
                    return Err(ClientError::StaleContext);
                }
                let result = source.endpoint()?.load_configuration().await;
                source.revalidate().await?;
                result
            })
            .await;
            if retry() == generation && draft.peek().is_none() {
                match result {
                    Ok(value) if current() => {
                        error.set(None);
                        draft.set(Some(Draft::new(value)));
                    }
                    Err(_) => error.set(Some("Couldn't load these settings.".into())),
                    Ok(_) => {}
                }
            }
        });
    });
    let auto_source = source.clone();
    use_effect(move || {
        if draft.read().as_ref().is_some_and(Draft::should_autosave) {
            save(app, draft, error, auto_source.clone(), None);
        }
    });
    ContextEditor {
        app,
        draft,
        error,
        retry,
        source,
        review_source,
    }
}

/// Prompts › From extensions: the installed instructions every agent can get.
/// Shown only once some are installed, and hidden while prompts are searched.
#[component]
pub(crate) fn InstructionExtensions(app: Signal<AppState>, shown: bool) -> Element {
    let editor = use_context_editor(app);
    let mut loaded = use_signal(|| false);
    let mut bundles = use_signal(Vec::<ExtensionView>::new);
    let mut bundles_after = use_signal(|| None::<String>);
    let bundles_generation = use_signal(|| 0u64);
    let retry = editor.retry;
    let load_source = editor.source.clone();
    use_effect(move || {
        let generation = retry();
        let page_generation = *bundles_generation.peek();
        let source = load_source.clone();
        spawn(async move {
            let current = || retry() == generation && bundles_generation() == page_generation;
            // A failed read stays quiet: the section only shows once it has rows.
            if let Ok(page) = read_instructions(&source, current, None).await {
                bundles.set(page.items);
                bundles_after.set(page.next_after);
                loaded.set(true);
            }
        });
    });
    if !shown {
        return rsx! {};
    }
    sections::extensions(sections::Extensions {
        editor,
        loaded,
        bundles,
        bundles_after,
        bundles_generation,
    })
}

/// Models › Compaction: when a chat makes room and who writes the summary.
#[component]
pub(crate) fn ContextCompaction(app: Signal<AppState>) -> Element {
    let editor = use_context_editor(app);
    sections::compaction(editor)
}

#[component]
fn ContextLoadError(mut error: Signal<Option<String>>, mut retry: Signal<u64>) -> Element {
    rsx! {
        if let Some(message) = error() {
            p { role: "alert", class: "sk-alert", "{message}" }
            Button { r#type: "button", class: "sk-btn", onclick: move |_| {
                error.set(None);
                retry += 1;
            }, "Retry" }
        }
    }
}

#[component]
fn SavedContextReview(
    app: Signal<AppState>,
    draft: Signal<Option<Draft>>,
    error: Signal<Option<String>>,
    source: Signal<RequestOwner>,
) -> Element {
    let mut reviewed = use_signal(|| None::<Reviewed>);
    let mut review_generation = use_signal(|| 0u64);
    let Some(value) = draft() else {
        return rsx! {};
    };
    let source = source.peek().clone();
    let allowed = source.current();
    let review_source = source.clone();
    rsx! {
        Div { class: "sk-toolbar",
            Button { r#type: "button", class: "sk-btn", disabled: !allowed || value.composing, onclick: move |_| {
                if !review_source.current() { return; }
                let Some(current) = draft() else { return; };
                if current.composing { return; }
                let capture = current.review_capture();
                let revision = current.base.revision;
                let source = review_source.clone();
                review_generation.set(review_generation().checked_add(1).expect("context review generation exhausted"));
                let review = review_generation();
                spawn(async move {
                    let result = async { source.revalidate().await?;
                        if review_generation() != review || !draft.peek().as_ref().is_some_and(|d| d.review_current(capture)) { return Err(ClientError::StaleContext); }
                        source.endpoint()?.load_configuration().await }.await;
                    if source.revalidate().await.is_err() || !source.current() || review_generation() != review
                        || !draft.peek().as_ref().is_some_and(|d| d.review_current(capture)) { return; }
                    match result {
                        Ok(saved) if saved.revision >= revision && app.peek().configuration.as_ref().is_none_or(|c| c.revision <= saved.revision) => reviewed.set(Some(Reviewed { saved, capture })),
                        Ok(_) => save_failed(app, error, "Got older settings than expected. Review again; your draft wasn't changed."),
                        Err(_) => save_failed(app, error, "Couldn't read the saved settings."),
                    }
                });
            }, "Review saved version" }
            if let Some(comparison) = reviewed() {
                p { class: "sk-note", "Saved: compact at {comparison.saved.preferences.model_rules.all.compact_at()}%, "
                    if comparison.saved.preferences.model_rules.all.compaction() == CompactionMode::Provider { "compacted by the provider" } else { "compacted by Kanto" }
                    ", {comparison.saved.preferences.instruction_bundles.len()} from extensions." }
                if !value.review_current(comparison.capture) { p { role: "status", "Something changed since this comparison. Review again." } }
                if value.pending && comparison.saved.revision <= value.base.revision { p { role: "status", "Still checking whether it saved. Your edits were kept." } }
                Button { r#type: "button", class: "sk-btn", disabled: !allowed || !value.can_review(&comparison) || app.peek().configuration.as_ref().is_some_and(|c| c.revision > comparison.saved.revision), onclick: { let source = source.clone(); let comparison = comparison.clone(); move |_| {
                    finish_review(app, draft, error, reviewed, source.clone(), comparison.clone(), false);
                } }, "Keep my edits on this version" }
                if !value.pending {
                    Button { class: "sk-btn", disabled: !allowed || !value.can_review(&comparison) || app.peek().configuration.as_ref().is_some_and(|c| c.revision > comparison.saved.revision),
                        onclick: { let source = source.clone(); let comparison = comparison.clone(); move |_| {
                            finish_review(app, draft, error, reviewed, source.clone(), comparison.clone(), true);
                        } }, "Discard my edits" }
                }
                Button { r#type: "button", class: "sk-btn ghost", onclick: move |_| reviewed.set(None), "Close" }
            }
        }
    }
}

fn finish_review(
    mut app: Signal<AppState>,
    mut draft: Signal<Option<Draft>>,
    mut error: Signal<Option<String>>,
    mut reviewed: Signal<Option<Reviewed>>,
    source: RequestOwner,
    comparison: Reviewed,
    discard: bool,
) {
    spawn(async move {
        if source.revalidate().await.is_err()
            || !source.current()
            || app
                .peek()
                .configuration
                .as_ref()
                .is_some_and(|c| c.revision > comparison.saved.revision)
        {
            return;
        }
        let applied = draft.with_mut(|d| {
            let Some(d) = d else {
                return false;
            };
            if (discard && d.pending) || !d.review(&comparison) {
                return false;
            }
            if discard {
                d.discard();
            }
            true
        });
        if applied {
            adopt_configuration(&mut app.write(), comparison.saved);
            reviewed.set(None);
            error.set(None);
        }
    });
}

/// Makes an accepted configuration current. The agent list keeps its own tail
/// copies and an agent save resends them, so a tail this panel did not change
/// must follow the new revision instead of being sent back stale.
/// The notice says what went wrong; the review of the saved version stays open.
fn save_failed(app: Signal<AppState>, mut error: Signal<Option<String>>, message: &str) {
    error.set(Some(message.to_owned()));
    crate::features::notice::show(app, message);
}

fn adopt_configuration(app: &mut AppState, saved: Configuration) {
    // Preferences that were not edited locally follow the accepted revision, or the
    // saved settings would look like unsaved changes. A newer local edit is kept.
    if app
        .configuration
        .as_ref()
        .is_some_and(|p| p.preferences == app.preferences)
    {
        app.preferences = saved.preferences.clone();
    } else {
        super::configuration::adopt_display_name(app, &saved);
    }
    let previous = app.configuration.take();
    for item in app.agents.items.iter_mut() {
        let was = previous
            .as_ref()
            .and_then(|c| c.agents.iter().find(|a| a.id == item.id))
            .map(|a| &a.tail);
        if let (Some(was), Some(now)) = (was, saved.agents.iter().find(|a| a.id == item.id)) {
            if &item.tail == was {
                item.tail = now.tail.clone();
            }
        }
    }
    app.configuration = Some(saved);
}

fn save(
    mut app: Signal<AppState>,
    mut draft: Signal<Option<Draft>>,
    mut error: Signal<Option<String>>,
    source: super::settings_services::RequestOwner,
    native: Option<bool>,
) {
    let Some(current) = draft() else {
        return;
    };
    if current.pending || current.composing || !source.current() {
        return;
    }
    let mode = native.map(|native| {
        if native {
            CompactionMode::Provider
        } else {
            CompactionMode::Kanto
        }
    });
    let (mut request, form) = if mode.is_some() {
        (current.base.clone(), false)
    } else {
        let Some(request) = current.request() else {
            return;
        };
        (request, true)
    };
    if let Some(mode) = mode {
        request.preferences.model_rules.all.compaction = Some(mode);
    }
    let expected_budget = request.preferences.chat_budget;
    let Some(capture) = draft.with_mut(|d| {
        let d = d.as_mut()?;
        if let Some(mode) = mode {
            d.choose_compaction(mode);
        }
        Some(d.begin_save())
    }) else {
        return;
    };
    spawn(async move {
        if source.revalidate().await.is_err()
            || !source.current()
            || !draft
                .peek()
                .as_ref()
                .is_some_and(|d| d.save_edit_current(capture))
        {
            // Nothing was sent, so the save is no longer pending.
            draft.with_mut(|d| {
                if let Some(d) = d {
                    d.rejected(capture, false);
                }
            });
            if source.current() {
                save_failed(app, error, "Nothing was saved. Your edits were kept.");
            }
            return;
        }
        let result = match source.endpoint() {
            Ok(endpoint) => endpoint.save_configuration(request).await,
            Err(e) => Err(e),
        };
        // Lost proof after dispatch is UNKNOWN, never a definite rejection.
        if source.revalidate().await.is_err()
            || !source.current()
            || !draft
                .peek()
                .as_ref()
                .is_some_and(|d| d.save_edit_current(capture))
        {
            return;
        }
        match result {
            Ok(saved) => {
                if !capture.matches(&saved, expected_budget)
                    || app
                        .peek()
                        .configuration
                        .as_ref()
                        .is_some_and(|c| c.revision > saved.revision)
                {
                    save_failed(
                        app,
                        error,
                        "Settings changed elsewhere. Review before saving again.",
                    );
                    return;
                }
                adopt_configuration(&mut app.write(), saved.clone());
                draft.with_mut(|d| {
                    if let Some(d) = d {
                        d.acknowledge(saved, capture.edit, form);
                    }
                });
                error.set(None);
            }
            Err(failure) => {
                // No whole-text LWW or hidden retry. Unknown save keeps its gate;
                // reopen/review a fresh revision before any new publication.
                let message = match &failure {
                    ClientError::Conflict => "Settings changed elsewhere. Your edits were kept; review before saving again.",
                    ClientError::InvalidRequest => "Some values aren't valid. Fix them and save again.",
                    ClientError::Forbidden | ClientError::Unauthorized => "You don't have permission to change this machine's settings.",
                    _ => "Couldn't confirm the save. Review the saved settings before saving again.",
                };
                if matches!(
                    failure,
                    ClientError::Conflict
                        | ClientError::InvalidRequest
                        | ClientError::Forbidden
                        | ClientError::Unauthorized
                ) {
                    draft.with_mut(|d| {
                        if let Some(d) = d {
                            d.rejected(capture, matches!(failure, ClientError::Conflict));
                        }
                    });
                }
                save_failed(app, error, message);
            }
        }
    });
}

async fn read_instructions(
    source: &RequestOwner,
    current: impl Fn() -> bool,
    after: Option<String>,
) -> Result<kanto_contracts::extension_settings::ExtensionPage, ClientError> {
    let current = || source.current() && current();
    let result = retry_read(current, || async {
        source.revalidate().await?;
        if !current() {
            return Err(ClientError::StaleContext);
        }
        let result = source.endpoint()?.list_extensions(after.clone()).await;
        source.revalidate().await?;
        result
    })
    .await;
    if current() {
        result
    } else {
        Err(ClientError::StaleContext)
    }
}

fn load_more(
    source: RequestOwner,
    mut bundles: Signal<Vec<kanto_contracts::extension_settings::ExtensionView>>,
    mut bundles_after: Signal<Option<String>>,
    mut generation: Signal<u64>,
) {
    let Some(after) = bundles_after() else {
        return;
    };
    generation += 1;
    let expected = generation();
    spawn(async move {
        let current = || generation() == expected && bundles_after.peek().as_ref() == Some(&after);
        if let Ok(page) = read_instructions(&source, current, Some(after.clone())).await {
            bundles.with_mut(|items| items.extend(page.items));
            bundles_after.set(page.next_after);
        }
    });
}
