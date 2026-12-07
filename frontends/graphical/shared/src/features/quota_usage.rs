//! Feature-owned mounted telemetry. Settings only composes this panel; no selection or effects
//! are transferred to the composer, agents, drafts, terminal or editor buffers.
use crate::{
    features::{draft::Edit, formatting::local_datetime, run_view, session::OwnerIdentity},
    models::AppState,
};
use dioxus::prelude::*;
use futures_util::{stream, StreamExt};
use kanto_client::providers::usage_reporting::UsageReportingConnection;
use kanto_contracts::providers::usage::reporting::*;
use kanto_frontend_shared::presentation::resets::{
    is_final as reset_is_final, label as reset_label,
};

mod charts;
mod desktop;
#[cfg(test)]
mod desktop_tests;
#[cfg(test)]
mod tests;

pub(crate) use desktop::{compact as compact_count, money as money_text, provider_name};

#[derive(Clone)]
struct Loaded {
    instance: Edit,
    report: UsageReport,
    comparison: Option<UsageReport>,
    provider_reports: Vec<UsageReport>,
    requests: RequestPage,
    accounts: Vec<AccountUsage>,
    source: run_view::Source,
}
#[derive(Clone)]
struct State {
    query: Option<UsageQuery>,
    relative_days: Option<i64>,
    loaded: Option<Loaded>,
    loaded_for: Option<(UsageQuery, Edit, bool)>,
    pending: bool,
    error: Option<String>,
    generation: Edit,
    refresh: Edit,
    compare: bool,
    cursors: Vec<Option<Cursor>>,
    /// Keep each original request until its exact outcome is known.
    resets: Vec<(OwnerIdentity, RedeemReset)>,
    reset_message: Option<String>,
    reset_busy: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            query: None,
            relative_days: Some(30),
            loaded: None,
            loaded_for: None,
            pending: false,
            error: None,
            generation: Edit::default(),
            refresh: Edit::default(),
            compare: false,
            cursors: vec![],
            resets: Vec::new(),
            reset_message: None,
            reset_busy: false,
        }
    }
}
fn initial_query() -> UsageQuery {
    let until = crate::platform::clock::now_seconds();
    UsageQuery {
        from: until.saturating_sub(30 * 86400),
        until,
        granularity: Granularity::Day,
        utc_offset_minutes: 0,
        provider_id: None,
        account_id: None,
        pool_id: None,
        alias_id: None,
        model_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 25,
    }
}
#[component]
pub(crate) fn QuotaUsagePanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] compact: bool,
) -> Element {
    let state = use_usage(app, active);
    rsx! {
        style { dangerous_inner_html: include_str!("quota_usage/desktop.css") }
        desktop::Usage { app, state, active, compact }
    }
}

fn use_usage(app: Signal<AppState>, active: bool) -> Signal<State> {
    // Both layouts say how this period compares with the one before.
    let mut state = use_signal(|| State {
        compare: true,
        ..State::default()
    });
    // Paging loads directly. Only range, filter, refresh and runtime changes reload here.
    let dependency = use_memo(move || {
        let s = state.read();
        let a = app.read();
        (
            s.query.clone().map(|mut query| {
                query.cursor = None;
                query
            }),
            s.refresh.clone(),
            s.compare,
            a.auth.binding.clone(),
            a.auth.selection_epoch.clone(),
            a.runtime.selection_epoch.clone(),
        )
    });
    use_effect(use_reactive!(|active| {
        let (query, ..) = dependency();
        if !active {
            return;
        }
        if query.is_none() {
            let mut query = initial_query();
            let until = query.until;
            let days = state.peek().relative_days.unwrap_or(30);
            set_relative_bounds(&mut query, days, until);
            state.write().query = Some(query);
            return;
        }
        load(app, state, None);
    }));
    state
}

fn range_note(report: &UsageReport) -> String {
    let offset = report.query.utc_offset_minutes;
    format!(
        "Showing {} to {} · updated {}",
        local_datetime(report.query.from, offset),
        local_datetime(report.query.until, offset),
        local_datetime(report.observed_at, offset),
    )
}
fn load(app: Signal<AppState>, mut state: Signal<State>, page: Option<(Option<Cursor>, bool)>) {
    let Some(mut query) = state.peek().query.clone() else {
        return;
    };
    if let Some((cursor, _)) = &page {
        query.cursor.clone_from(cursor);
    }
    let mut report_query = query.clone();
    report_query.cursor = None;
    let key = (
        report_query.clone(),
        state.peek().refresh.clone(),
        state.peek().compare,
    );
    let source = run_view::capture(app);
    let page_only = {
        let s = state.peek();
        s.loaded_for.as_ref() == Some(&key)
            && s.loaded
                .as_ref()
                .is_some_and(|d| d.source.runtime_current())
    };
    let generation = Edit::default();
    state.with_mut(|s| {
        s.generation = generation.clone();
        s.pending = true;
        s.error = None;
        if !page_only {
            s.loaded_for = None;
        }
        if s.loaded
            .as_ref()
            .is_some_and(|d| !d.source.runtime_current())
        {
            s.loaded = None;
            s.loaded_for = None;
        }
    });
    spawn(async move {
        let result = async {
            if !source.runtime_current() {
                return Err(kanto_client::connection::ClientError::StaleContext);
            }
            let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
            if page_only {
                return endpoint
                    .usage_requests(query)
                    .await
                    .map(|page| (page, None));
            }
            let (report, page, accounts) = futures_util::try_join!(
                endpoint.usage_report(report_query.clone()),
                endpoint.usage_requests(query),
                endpoint.usage_accounts()
            )?;
            Ok((page, Some((report, accounts))))
        }
        .await;
        if !source.runtime_current() || !state.try_peek().is_ok_and(|s| s.generation == generation)
        {
            return;
        }
        let (requests, data) = match result {
            Ok(value) => value,
            Err(error) => {
                state.with_mut(|s| {
                    s.pending = false;
                    s.error = Some(error.to_string());
                });
                return;
            }
        };
        let Some((report, accounts)) = data else {
            state.with_mut(|s| {
                s.pending = false;
                if let Some((cursor, next)) = page {
                    if let Some(query) = s.query.as_mut() {
                        if next {
                            s.cursors.push(query.cursor.clone());
                        } else {
                            s.cursors.pop();
                        }
                        query.cursor = cursor;
                    }
                }
                if let Some(loaded) = s.loaded.as_mut() {
                    loaded.requests = requests;
                }
            });
            return;
        };
        let providers = if report_query.provider_id.is_none() {
            report
                .breakdowns
                .iter()
                .filter(|b| b.kind == BreakdownKind::Provider)
                .map(|b| b.id.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        state.with_mut(|s| {
            s.pending = false;
            if let (Some((cursor, next)), Some(query)) = (page, s.query.as_mut()) {
                if next {
                    s.cursors.push(query.cursor.clone());
                } else {
                    s.cursors.pop();
                }
                query.cursor = cursor;
            }
            s.loaded_for = Some(key.clone());
            s.loaded = Some(Loaded {
                instance: generation.clone(),
                report,
                comparison: None,
                provider_reports: Vec::new(),
                requests,
                accounts,
                source: source.clone(),
            });
        });
        let showing = std::cell::Cell::new(true);
        let still_showing_report = || {
            let current = showing.get()
                && source.runtime_current()
                && state.try_peek().is_ok_and(|s| {
                    s.loaded
                        .as_ref()
                        .is_some_and(|loaded| loaded.instance == generation)
                        && s.loaded_for.as_ref() == Some(&key)
                        && s.refresh == key.1
                        && s.compare == key.2
                        && s.query.as_ref().is_some_and(|query| {
                            let mut query = query.clone();
                            query.cursor = None;
                            query == key.0
                        })
                });
            // A provider read skipped for a retired report must stay skipped.
            showing.set(current);
            current
        };
        let Ok(endpoint) = source.connection.endpoint.as_ref() else {
            return;
        };
        let previous = async {
            let mut state = state;
            if key.2 && report_query.from >= report_query.until - report_query.from {
                let mut previous = report_query.clone();
                previous.until = report_query.from;
                previous.from = report_query.from - (report_query.until - report_query.from);
                let comparison = endpoint.usage_report(previous).await.ok();
                if still_showing_report() {
                    if let Some(loaded) = state.write().loaded.as_mut() {
                        loaded.comparison = comparison;
                    }
                }
            }
        };
        let series = async {
            let mut state = state;
            let provider_reports = stream::iter(providers)
                .map(|provider| {
                    let mut query = report_query.clone();
                    query.provider_id = Some(provider);
                    let current = still_showing_report();
                    async move {
                        if current {
                            endpoint.usage_report(query).await.ok()
                        } else {
                            None
                        }
                    }
                })
                .buffered(4)
                .filter_map(std::future::ready)
                .collect::<Vec<_>>()
                .await;
            if still_showing_report() {
                if let Some(loaded) = state.write().loaded.as_mut() {
                    loaded.provider_reports = provider_reports;
                }
            }
        };
        futures_util::join!(previous, series);
    });
}
impl State {
    fn update_query(&mut self, action: impl FnOnce(&mut UsageQuery)) {
        if let Some(q) = self.query.as_mut() {
            let previous = q.clone();
            action(q);
            q.cursor = None;
            self.cursors.clear();
            if *q != previous {
                // Paging commits its own cursor; the load effect ignores cursor-only changes.
                let mut first_page = previous;
                first_page.cursor = None;
                if *q == first_page {
                    self.refresh = Edit::default();
                }
                self.generation = Edit::default();
            }
        }
    }

    fn current_results(&self) -> Option<&Loaded> {
        self.loaded.as_ref().filter(|data| {
            !self.pending
                && self.query.as_ref() == Some(&data.report.query)
                && data.source.runtime_current()
        })
    }
}

fn update_query(mut state: Signal<State>, action: impl FnOnce(&mut UsageQuery)) {
    state.with_mut(|s| s.update_query(action));
}

fn clear_filters(query: &mut UsageQuery) {
    query.provider_id = None;
    query.account_id = None;
    query.pool_id = None;
    query.alias_id = None;
    query.model_id = None;
    query.project_id = None;
    query.agent_id = None;
    query.operation = None;
    query.origin = None;
    query.outcome = None;
    query.search.clear();
}

fn set_relative_bounds(query: &mut UsageQuery, days: i64, until: i64) {
    query.from = until - days * 86_400;
    query.until = until;
}

fn select_range(mut state: Signal<State>, days: i64) {
    let now = crate::platform::clock::now_seconds();
    state.with_mut(|s| {
        s.relative_days = Some(days);
        s.update_query(|q| {
            set_relative_bounds(q, days, now);
            q.granularity = if days == 1 {
                Granularity::Hour
            } else {
                Granularity::Day
            };
        });
    });
}

fn select_fixed_range(mut state: Signal<State>, change: impl FnOnce(&mut UsageQuery)) {
    state.with_mut(|s| {
        s.relative_days = None;
        s.update_query(change);
    });
}

fn change_page(state: Signal<State>, displayed: &UsageQuery, next: bool) {
    let (app, cursor) = {
        let s = state.peek();
        let Some(data) = s
            .current_results()
            .filter(|data| &data.report.query == displayed)
        else {
            return;
        };
        let cursor = if next {
            let Some(next) = data.requests.next.clone() else {
                return;
            };
            Some(next)
        } else {
            let Some(previous) = s.cursors.last() else {
                return;
            };
            previous.clone()
        };
        (data.source.app, cursor)
    };
    load(app, state, Some((cursor, next)));
}

fn request_kind(request: &LogicalRequest) -> Option<&'static str> {
    request
        .attempts
        .first()
        .filter(|attempt| attempt.is_sdk_session())
        .map(|_| "SDK session turn")
}
/// Refreshes one account's allowance sample. It reads provider metadata and never consumes a reset.
fn check_allowance(app: Signal<AppState>, mut state: Signal<State>, account: AccountUsage) {
    let source = run_view::capture(app);
    state.with_mut(|s| {
        s.reset_busy = true;
        s.reset_message = None;
    });
    spawn(async move {
        let result = async {
            if !source.runtime_current() {
                return Err(kanto_client::connection::ClientError::StaleContext);
            }
            let endpoint = source.connection.endpoint.as_ref().map_err(Clone::clone)?;
            endpoint
                .refresh_reset_quota(RefreshResetQuota {
                    provider_id: account.provider_id.clone(),
                    account_id: account.account_id.clone(),
                })
                .await
                .map(|_| "Allowance checked.".to_owned())
        }
        .await;
        settle_reset_action(state, &source, result);
    });
}
fn pending_reset(
    state: &State,
    owner: &OwnerIdentity,
    account: &AccountUsage,
) -> Option<RedeemReset> {
    state.resets.iter().find_map(|(identity, request)| {
        (identity == owner
            && request.provider_id == account.provider_id
            && request.account_id == account.account_id)
            .then(|| request.clone())
    })
}

fn reset_to_check(state: &State, app: &AppState, account: &AccountUsage) -> Option<RedeemReset> {
    pending_reset(state, &app.auth.owner_identity()?, account).or_else(|| {
        account
            .latest_reset
            .as_ref()
            .filter(|r| !reset_is_final(r.state) || r.state == ResetState::Confirmed)
            .map(|r| RedeemReset {
                provider_id: r.provider_id.clone(),
                account_id: r.account_id.clone(),
                operation_id: r.operation_id.clone(),
                expected_quota_revision: r.quota_revision,
            })
    })
}

/// A retained request is checked, never replaced by a newer quota revision.
fn use_reset(app: Signal<AppState>, mut state: Signal<State>, account: AccountUsage) {
    let source = run_view::capture(app);
    let Some(owner) = source
        .identity()
        .cloned()
        .filter(|_| source.runtime_current())
    else {
        return;
    };
    if state.peek().reset_busy {
        return;
    }
    if let Some(original) = pending_reset(&state.peek(), &owner, &account) {
        check_outcome(app, state, original);
        return;
    }
    if !account.enabled || !reset_ready(&account, crate::platform::clock::now_seconds()) {
        return;
    }
    let Some(revision) = account.quota.as_ref().map(|q| q.revision) else {
        return;
    };
    let request = RedeemReset {
        provider_id: account.provider_id,
        account_id: account.account_id,
        operation_id: crate::features::secrets::new_id(),
        expected_quota_revision: revision,
    };
    state.with_mut(|s| {
        s.resets.push((owner, request.clone()));
        s.reset_busy = true;
        s.reset_message = None;
    });
    spawn(async move {
        use kanto_client::connection::ClientError;

        let endpoint = async {
            source.revalidate_runtime().await?;
            source.retained_endpoint()
        }
        .await;
        let result = match endpoint {
            Ok(endpoint) => {
                let result = endpoint.redeem_reset(request.clone()).await;
                // Redeem returns conflict only before claiming this request.
                if result.as_ref().is_err_and(|error| {
                    matches!(error, ClientError::Conflict)
                        || (*error != ClientError::StaleContext && error.definitely_rejected())
                }) {
                    clear_reset(&mut state, &source, &request);
                }
                result
            }
            Err(error) => {
                clear_reset(&mut state, &source, &request);
                Err(error)
            }
        };
        settle_reset(state, &source, &request, result);
    });
}

fn check_outcome(app: Signal<AppState>, mut state: Signal<State>, request: RedeemReset) {
    if state.peek().reset_busy {
        return;
    }
    let source = run_view::capture(app);
    state.with_mut(|s| {
        s.reset_busy = true;
        s.reset_message = None;
    });
    spawn(async move {
        let result = async {
            source.revalidate_runtime().await?;
            crate::features::attention::reset::reconcile(source.retained_endpoint()?, &request)
                .await
        }
        .await;
        settle_reset(state, &source, &request, result);
    });
}

fn settle_reset(
    mut state: Signal<State>,
    source: &run_view::Source,
    request: &RedeemReset,
    result: Result<ResetOperation, kanto_client::connection::ClientError>,
) {
    if result
        .as_ref()
        .is_ok_and(|operation| reset_is_final(operation.state))
    {
        clear_reset(&mut state, source, request);
    }
    let message = result.map(|operation| reset_label(operation.state).to_owned());
    settle_reset_action(state, source, message);
}

fn clear_reset(state: &mut Signal<State>, source: &run_view::Source, request: &RedeemReset) {
    if let Ok(mut s) = state.try_write() {
        s.resets
            .retain(|(owner, original)| source.identity() != Some(owner) || original != request);
    }
}

/// Applies one reset action's result. A reply from a runtime that is no longer current is dropped,
/// as `load` does, and only clears the busy state.
fn settle_reset_action(
    mut state: Signal<State>,
    source: &run_view::Source,
    result: Result<String, kanto_client::connection::ClientError>,
) {
    if state.try_peek().is_err() {
        return;
    }
    let current = source.runtime_current();
    state.with_mut(|s| {
        s.reset_busy = false;
        if current {
            s.reset_message = Some(result.unwrap_or_else(|error| error.to_string()));
        }
    });
    if current {
        state.write().refresh = Edit::default();
    }
}
/// Offers a reset only when fresh evidence shows exhaustion and an available benefit. The runtime still
/// decides on the request; this only avoids offering one that cannot succeed.
fn reset_ready(account: &AccountUsage, now: i64) -> bool {
    let Some(quota) = account.quota.as_ref() else {
        return false;
    };
    quota.observed_at <= now
        && now < quota.fresh_until
        && quota.ordinary_usage_allowed == Some(false)
        && quota.available_reset_count.is_some_and(|count| count > 0)
        && quota
            .benefits
            .as_ref()
            .is_some_and(|benefits| benefits.iter().any(|b| b.available))
        && account
            .latest_reset
            .as_ref()
            .is_none_or(|r| reset_is_final(r.state))
}
