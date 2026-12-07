//! Evaluate the EXISTING bootstrap owner's pure merge before publishing it.
//! No second selection reducer, cache grant or restored execution authority.
use super::{Epoch, Refusal};
use crate::{
    features::bootstrap::{self, AppBootstrap},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::connection::ResourceContext;

pub(crate) fn matches(bootstrap: &AppBootstrap, expected: &ResourceContext, cookie: bool) -> bool {
    bootstrap.principal_id.as_deref() == Some(expected.principal_id.as_str())
        && match bootstrap.binding.as_ref() {
            Some(binding) => {
                cookie
                    && binding.is_valid()
                    && binding.runtime_id == expected.runtime_id
                    && binding.principal_id == expected.principal_id
            }
            None => !cookie,
        }
}
/// The caller must have verified this exact captured transport/session and
/// checked its runtime before calling. Cached data never calls this seam.
#[cfg(test)]
pub(crate) fn apply(
    mut app: Signal<AppState>,
    initial: &AppState,
    bootstrap: AppBootstrap,
    epoch: &Epoch,
) -> Result<Epoch, Refusal> {
    if !epoch.current() {
        return Err(Refusal::Stale);
    }
    let refresh = {
        let current = app.try_peek().map_err(|_| Refusal::Stale)?;
        bootstrap::prepare_refresh(&current, initial, bootstrap)
    };
    let Some(refresh) = refresh else {
        app.with_mut(bootstrap::changed_principal);
        return Ok(epoch.clone());
    };
    // Filling the first saved choice is not replacement of an earlier runtime
    // selection; retain the root which recovered the user's unsent draft.
    let retired =
        refresh.authority_changed || (refresh.selection_changed && !refresh.initialized_runtime);
    let next = if retired {
        epoch.relay()?.retire(epoch)?
    } else {
        epoch.clone()
    };
    if !next.current() {
        return Err(Refusal::Stale);
    }
    app.with_mut(|state| refresh.apply(state, retired));
    Ok(next)
}
