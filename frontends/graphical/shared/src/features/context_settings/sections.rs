//! The two places context settings show: Prompts › From extensions and
//! Models › Compaction. Both layouts use the same rows.
use super::*;
use crate::features::settings::kit::{SkCard, SkRow, SkSection, SkSeg, SkSwitch};
use crate::primitives::controls::Input;
use kanto_contracts::extension_settings::ExtensionKind;

pub(super) struct Extensions {
    pub editor: ContextEditor,
    pub loaded: Signal<bool>,
    pub bundles: Signal<Vec<ExtensionView>>,
    pub bundles_after: Signal<Option<String>>,
    pub bundles_generation: Signal<u64>,
}

/// Saving problems, shown once under the rows that caused them.
fn problems(editor: &ContextEditor) -> Element {
    let ContextEditor {
        app,
        draft,
        error,
        retry,
        source,
        review_source,
    } = editor.clone();
    if draft.read().is_none() {
        return rsx! { ContextLoadError { error, retry } };
    }
    rsx! {
        if error().is_some() {
            SavedContextReview { app, draft, error, source: review_source }
        } else if !source.current() {
            p { role: "alert", class: "sk-alert", "These settings are out of date. Your edits were kept." }
        }
    }
}

pub(super) fn extensions(page: Extensions) -> Element {
    let Extensions {
        editor,
        loaded,
        bundles,
        bundles_after,
        bundles_generation,
    } = page;
    let mut draft = editor.draft;
    let listed: Vec<ExtensionView> = bundles()
        .into_iter()
        .filter(|b| b.kind == ExtensionKind::Instructions)
        .collect();
    let value = draft();
    let selected = value
        .as_ref()
        .map(|d| d.instruction_bundles.clone())
        .unwrap_or_default();
    // A saved choice whose version is no longer installed can still be turned off.
    let all = bundles();
    let missing: Vec<_> = selected
        .iter()
        .filter(|r| match all.iter().find(|b| b.reference.id == r.id) {
            Some(bundle) => bundle.kind != ExtensionKind::Instructions || &bundle.reference != *r,
            None => loaded() && bundles_after().is_none(),
        })
        .cloned()
        .collect();
    if !loaded() || (listed.is_empty() && missing.is_empty()) {
        return rsx! {};
    }
    let allowed = editor.source.current();
    let locked = value
        .as_ref()
        .is_none_or(|d| d.pending || d.composing || !allowed);
    let more_source = editor.source.clone();
    rsx! {
        SkSection { title: "From extensions",
            SkCard {
                for bundle in listed {
                    BundleRow { key: "installed-{bundle.reference.id}", draft, locked,
                        selected: selected.contains(&bundle.reference), bundle: bundle.clone() }
                }
                for reference in missing {
                    SkRow { key: "saved-{reference.id}-{reference.revision}", title: reference.id.clone(), icon: "book",
                        meta: "No longer installed",
                        end: rsx! { SkSwitch { label: format!("Use {}", reference.id), value: true, disabled: locked,
                            on_change: { let reference = reference.clone(); move |_| draft.with_mut(|d| if let Some(d) = d { d.select_instructions(reference.clone(), false); }) } } },
                    }
                }
                if bundles_after().is_some() {
                    SkRow { title: "Show more", icon: "down", disabled: !allowed,
                        onclick: move |()| load_more(more_source.clone(), bundles, bundles_after, bundles_generation) }
                }
            }
            {problems(&editor)}
        }
    }
}

/// One installed instructions bundle. One that is off or not allowed opens
/// Extensions; a saved choice can still be turned off.
#[component]
fn BundleRow(
    bundle: ExtensionView,
    selected: bool,
    locked: bool,
    mut draft: Signal<Option<Draft>>,
) -> Element {
    let router = use_hook(|| try_consume_context::<dioxus_router::RouterContext>());
    let navigator = router.map(|_| use_navigator());
    let ready = bundle.enabled && bundle.instructions_granted;
    let reference = bundle.reference.clone();
    let meta = if ready {
        format!("Version {}", bundle.version)
    } else {
        "Turn it on in Extensions first".to_owned()
    };
    let open = (!ready).then_some(navigator).flatten().map(|navigator| {
        EventHandler::new(move |()| {
            navigator.push(crate::routes::AppRoute::SettingsSection {
                section: "extensions".into(),
            });
        })
    });
    rsx! {
        SkRow { title: bundle.name.clone(), icon: "book", meta, onclick: open,
            end: rsx! {
                SkSwitch { label: format!("Use {}", bundle.name), value: selected, disabled: locked || (!ready && !selected),
                    on_change: move |on| draft.with_mut(|d| if let Some(d) = d { d.select_instructions(reference.clone(), on); }) }
            },
        }
    }
}

pub(super) fn compaction(editor: ContextEditor) -> Element {
    let ContextEditor {
        app,
        mut draft,
        error,
        source,
        ..
    } = editor.clone();
    let Some(value) = draft() else {
        return rsx! {
            SkSection { title: "Compaction", {problems(&editor)} }
        };
    };
    let allowed = source.current();
    let locked = value.pending || value.composing || !allowed;
    let provider = value.compaction() == CompactionMode::Provider;
    let percent = value.compaction_percent.clone();
    let invalid = !percent.parse::<u8>().is_ok_and(|v| (50..=95).contains(&v));
    let by = if provider {
        "OpenAI and Claude compact on their server; Kanto does it for the rest"
    } else {
        "Kanto writes the summary with the chat's model"
    };
    rsx! {
        SkSection { title: "Compaction",
            SkCard {
                SkRow { title: "Compact at", icon: "layers",
                    end: rsx! { span { class: "sk-suffix sk-control-narrow",
                        Input { class: "sk-input", r#type: "number", min: "50", max: "95",
                            aria_label: "Compact at percent", aria_invalid: invalid, value: percent, disabled: locked,
                            onchange: move |e: FormEvent| draft.with_mut(|d| if let Some(d) = d { d.compaction_percent = e.value(); d.edited(); }) }
                        small { "%" }
                    } },
                }
                SkRow { title: "Compacted by", icon: "minimize", meta: by,
                    end: rsx! { SkSeg { label: "Compacted by", labels: vec!["Kanto", "Provider"], selected: Some(usize::from(provider)), disabled: locked,
                        on_change: move |index: usize| save(app, draft, error, source.clone(), Some(index == 1)) } },
                }
            }
            if invalid {
                p { role: "alert", class: "sk-alert", "Use 50–95%." }
            }
            {problems(&editor)}
        }
    }
}
