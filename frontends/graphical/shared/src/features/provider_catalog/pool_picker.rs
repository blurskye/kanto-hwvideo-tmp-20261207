//! Saved aliases in normal selectors, separate from provider adapter catalogs.
//! Reads/preflight never infer, refresh provider metadata or redeem a reset.
use crate::{
    features::{draft::Edit, run_view},
    models::AppState,
    primitives::controls::{Button, Input},
};
use dioxus::prelude::*;
use kanto_client::providers::pools::PoolsConnection;
use kanto_contracts::providers::{pools::*, usage::reporting::ResetPolicy};

#[derive(Clone, Default)]
struct Picker {
    page: Option<PoolPage>,
    source: Option<run_view::Source>,
    request: Edit,
    pending: bool,
    read_failed: bool,
    search: String,
}
fn refresh(app: Signal<AppState>, mut state: Signal<Picker>, more: bool) {
    let stale = state.peek().source.as_ref().is_some_and(|s| !s.current());
    if (state.peek().pending && !stale) || (more && stale) {
        return;
    }
    let after = if more {
        let Some(after) = state
            .peek()
            .page
            .as_ref()
            .and_then(|p| p.next_after.clone())
        else {
            return;
        };
        Some(after)
    } else {
        None
    };
    let source = run_view::capture(app);
    let request = Edit::default();
    state.with_mut(|s| {
        if stale {
            s.page = None;
        }
        s.pending = true;
        s.request = request.clone();
        s.read_failed = false;
        s.source = Some(source.clone());
    });
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(endpoint) => endpoint.list_pools(ListPools { after, limit: 50 }).await,
            Err(error) => Err(error),
        };
        if !source.current() || state.try_peek().is_err() || state.peek().request != request {
            return;
        }
        state.with_mut(|s| {
            s.pending = false;
            match result {
                Ok(page) => {
                    if more {
                        if let Some(existing) = s.page.as_mut() {
                            existing.pools.extend(page.pools);
                            existing.next_after = page.next_after;
                            return;
                        }
                    }
                    s.page = Some(page);
                }
                Err(_) => s.read_failed = true,
            }
        });
    });
}
fn choose(
    app: Signal<AppState>,
    mut state: Signal<Picker>,
    selection: ModelSelection,
    label: String,
    reset_policy: ResetPolicy,
    actual: CapabilityRequirements,
    on_select: EventHandler<(ModelSelection, String)>,
) {
    if state.peek().pending || !state.peek().source.as_ref().is_some_and(|s| s.current()) {
        return;
    }
    // The runtime preflight checks the selected adapter's contract.
    let source = run_view::capture(app);
    let request = Edit::default();
    state.with_mut(|s| {
        s.pending = true;
        s.request = request.clone();
    });
    source.clone().spawn(async move {
        let result = match source.endpoint() {
            Ok(endpoint) => {
                endpoint
                    .preflight_pool(PreflightPool {
                        selection: selection.clone(),
                        requirements: actual,
                    })
                    .await
            }
            Err(error) => Err(error),
        };
        if !source.current() || state.try_peek().is_err() || state.peek().request != request {
            return;
        }
        let failure = state.with_mut(|s| {
            s.pending = false;
            match result {
                Ok(view)
                    if view.selection == selection
                        && view
                            .routes
                            .iter()
                            .any(|r| r.admission_eligible(reset_policy)) =>
                {
                    on_select.call((selection, label));
                    None
                }
                Ok(view) => Some(unavailable_reason(&view.routes)),
                Err(_) => Some("Couldn't check this model".to_owned()),
            }
        });
        if let Some(message) = failure {
            crate::features::notice::show(app, message);
        }
    });
}

fn unavailable_reason(routes: &[RoutePreflight]) -> String {
    let reasons = routes
        .iter()
        .flat_map(|r| &r.reasons)
        .map(|r| r.label())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join("; ");
    if reasons.is_empty() {
        if routes.is_empty() {
            "No models set up".into()
        } else {
            "Couldn't select this model".into()
        }
    } else {
        reasons
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_routes_and_missing_reasons_have_visible_explanations() {
        assert_eq!(unavailable_reason(&[]), "No models set up");
        let mut route = RoutePreflight {
            target_id: "t".into(),
            provider_id: "p".into(),
            account_id: "a".into(),
            model_id: "m".into(),
            reasons: vec![],
        };
        assert!(!unavailable_reason(&[route.clone()]).is_empty());
        route.reasons.push(RouteUnavailable::AccountDisabled);
        assert_eq!(
            unavailable_reason(&[route]),
            RouteUnavailable::AccountDisabled.label()
        );
    }
}

#[derive(Clone)]
pub(crate) struct PoolModel {
    pub(crate) selection: ModelSelection,
    pub(crate) label: String,
    pub(crate) pool: String,
    pub(crate) disabled: bool,
    reset_policy: ResetPolicy,
}
impl PoolModel {
    pub(crate) fn key(&self) -> String {
        match &self.selection {
            ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            } => format!("pool:{pool_id}:{alias_id}"),
            _ => unreachable!("only saved pool models are listed"),
        }
    }
}

pub(crate) fn use_composer_pool_models(
    app: Option<Signal<AppState>>,
    on_selected: Option<EventHandler<()>>,
) -> (Vec<PoolModel>, Callback<PoolModel>) {
    let state = use_signal(Picker::default);
    use_effect(use_reactive!(|app| {
        if let Some(app) = app {
            let needs_read = state.read().source.as_ref().is_none_or(|s| !s.current());
            if needs_read {
                refresh(app, state, false);
            }
        }
    }));
    let picker = state.read();
    let rows = picker
        .page
        .as_ref()
        .into_iter()
        .filter(|_| picker.source.as_ref().is_some_and(|s| s.current()))
        .flat_map(|page| &page.pools)
        .filter(|pool| !pool.retired && !pool.configuration.paused)
        .flat_map(|pool| {
            pool.configuration.aliases.iter().filter_map(move |alias| {
                Some(PoolModel {
                    selection: ModelSelection::PoolAlias {
                        pool_id: pool.id.clone(),
                        alias_id: alias.id.clone()?,
                        revision: pool.revision,
                    },
                    label: alias.label.clone(),
                    pool: pool.configuration.label.clone(),
                    disabled: false,
                    reset_policy: pool.configuration.reset_policy,
                })
            })
        })
        .map(|row| PoolModel {
            disabled: picker.pending,
            ..row
        })
        .collect();
    let pick = use_callback(move |row: PoolModel| {
        let Some(mut app) = app else {
            return;
        };
        if row.disabled || crate::features::conversations::run::runtime_save_pending(&app.peek()) {
            return;
        }
        let actual = CapabilityRequirements {
            reasoning: Some(app.read().effective_thinking()),
            ..Default::default()
        };
        choose(
            app,
            state,
            row.selection,
            row.label,
            row.reset_policy,
            actual,
            EventHandler::new(move |(selection, label)| {
                app.with_mut(|s| s.runtime.select_pool(selection, label));
                crate::features::conversations::run::persist_runtime(app);
                if let Some(on_selected) = on_selected {
                    on_selected.call(());
                }
            }),
        );
    });
    (rows, pick)
}

#[component]
pub(crate) fn PoolAliasPicker(
    app: Signal<AppState>,
    selected: Option<ModelSelection>,
    on_select: EventHandler<(ModelSelection, String)>,
    #[props(default)] requirements: CapabilityRequirements,
    #[props(default = true)] active: bool,
) -> Element {
    let mut state = use_signal(Picker::default);
    use_effect(use_reactive!(|active| {
        let should_read = {
            let picker = state.read();
            picker
                .source
                .as_ref()
                .is_none_or(|source| !source.current())
        };
        if active && should_read {
            refresh(app, state, false);
        }
    }));
    let picker = state.read();
    let stale = picker.source.as_ref().is_some_and(|s| !s.current());
    let search = picker.search.to_lowercase();
    let page = picker.page.as_ref().filter(|_| !stale);
    rsx! {
        section { aria_label: "Pool models", class: "grid gap-2",
            div { class: "runtime-search composer-drawer-search mx-1 flex min-h-11 items-center gap-2 border-b border-kanto-border px-1.5 text-kanto-muted",
                crate::components::shared::icons::MatchIcon { name: "search" }
                Input { class: "min-w-0 flex-1 border-0 bg-transparent text-sm text-kanto-primary",
                    r#type: "search", value: picker.search.clone(), aria_label: "Search models",
                    placeholder: "Search models", disabled: !active,
                    oninput: move |e: FormEvent| state.with_mut(|s| s.search = e.value()) }
            }
            if page.is_some_and(|p| p.pools.is_empty()) { p { class: "runtime-empty", "No results found." } }
            if let Some(page) = page {
                for pool in &page.pools {
                    for alias in pool.configuration.aliases.iter().filter(|alias| {
                        format!(
                            "{} {} {} {}",
                            pool.configuration.slug, pool.configuration.label, alias.slug, alias.label
                        ).to_lowercase().contains(&search)
                    }) {
                        if let Some(alias_id) = &alias.id {
                            {
                                let selection = ModelSelection::PoolAlias {
                                    pool_id: pool.id.clone(),
                                    alias_id: alias_id.clone(),
                                    revision: pool.revision,
                                };
                                let label = alias.label.clone();
                                let reset_policy = pool.configuration.reset_policy;
                                let disabled = !active || picker.pending || pool.retired || pool.configuration.paused;
                                let pressed = selected.as_ref() == Some(&selection);
                                let required = requirements.clone();
                                rsx! {
                                    Button { key: "{pool.id}:{alias_id}", class: "runtime-option flex w-full items-center justify-between gap-2 text-left", disabled, aria_pressed: pressed,
                                        onclick: { let label = label.clone(); move |_| {
                                            if !disabled {
                                                choose(app, state, selection.clone(), label.clone(), reset_policy, required.clone(), on_select);
                                            }
                                        } },
                                        span { "{label}" }
                                        small { class: "runtime-option-from", "{pool.configuration.label}" }
                                        span { class: "runtime-option-check", if pressed { crate::components::shared::icons::LineIcon { size: 14, path { d: "M20 6 9 17l-5-5" } } } }
                                    }
                                }
                            }
                        }
                    }
                }
                if page.next_after.is_some() {
                    Button { disabled: !active || picker.pending, onclick: move |_| refresh(app, state, true), "More models" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn ComposerPoolSelection(
    mut app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] on_selected: EventHandler<()>,
) -> Element {
    let selected = app.read().runtime.model_selection.clone();
    let requirements = CapabilityRequirements {
        reasoning: Some(app.read().effective_thinking()),
        ..Default::default()
    };
    rsx! { PoolAliasPicker { app, selected, requirements, active,
        on_select: move |(selection, label): (ModelSelection, String)| {
            app.with_mut(|s| s.runtime.select_pool(selection, label));
            crate::features::conversations::run::persist_runtime(app);
            on_selected.call(());
        }
    } }
}
