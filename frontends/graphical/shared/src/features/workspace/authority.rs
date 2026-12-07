//! Current private projection gate for the existing mounted workspace owners.
//! This is not a grant, transport, store or replacement for physical permits.
use crate::{
    features::run_view::{self, Source},
    models::AppState,
};
use dioxus::prelude::*;

/// Recheck through the exact captured Source before exposing retained private
/// contents. Failed/stale validation hides projections, never drops models or
/// rearms retired roots. Each refresh captures BEFORE await; a reply cannot
/// acquire today's endpoint or epoch. Backend effects still validate separately.
pub(crate) fn use_verified_source(app: Signal<AppState>, enabled: bool) -> Option<Source> {
    let mut refresh = use_signal(|| 0_u64);
    let mut shown = use_signal(|| enabled);
    let identity = use_memo(move || super::state::Stamp::capture(&app.read()));
    let mut retained = use_signal(|| None::<Source>);
    let mut validated = use_resource(move || {
        let _ = identity();
        let _ = refresh();
        let enabled = shown();
        let source = run_view::capture(app);
        async move {
            if enabled {
                let valid = source.revalidate().await.is_ok();
                if *shown.peek() && source.runtime_current() {
                    retained.set(valid.then_some(source));
                }
            }
        }
    });
    // The panes stay mounted. Invalidate before rendering either visibility
    // change and cancel the old request even if both changes arrive in one tick.
    let was_shown = *shown.peek();
    if was_shown != enabled {
        retained.set(None);
        shown.set(enabled);
        if !enabled {
            validated.cancel();
        }
    }
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
            if *shown.peek() {
                refresh += 1;
            }
        }
    });
    let current = retained.read().clone();
    current.filter(|source| enabled && source.current())
}
