//! The machine's live event stream: one per connected app or device, scoped to the
//! signed-in person. Every connection sends the current attention count if available
//! and an all-data invalidation, so reconnecting clients reread missed state.
//! After that it hears of each change as it commits, with a quiet heartbeat.
//! It decides nothing; `kanto_runtime::attention::Watcher` and the writers raise events.
#[cfg(feature = "server")]
use crate::auth::http::ContinuationAuthority;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use dioxus::{fullstack::JsonStream, prelude::*};
use kanto_contracts::events::AppEvent;
#[cfg(feature = "server")]
use kanto_contracts::events::ChangeDomain;
#[cfg(feature = "server")]
use kanto_runtime::{identity::Principal, integrations::communication::ConnectorRuntime};
#[cfg(feature = "server")]
use tokio::sync::broadcast::error::RecvError;

#[post("/api/events", principal: Extension<Principal>, connectors: Option<Extension<ConnectorRuntime>>, guard: Extension<ContinuationAuthority>)]
pub async fn app_events() -> Result<JsonStream<AppEvent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(unavailable)?;
        let context = dioxus::fullstack::FullstackContext::current()
            .ok_or_else(|| unavailable("No request context"))?;
        let lifecycle = resources.handles.lifecycle.clone();
        let receiver = resources.store.database.signals().subscribe();
        let connectors = connectors.map(|value| value.0);
        let count = attention_count(&principal, connectors.as_ref()).await;
        let stream = Live {
            receiver,
            person: principal.0.user_id().to_owned(),
            principal: principal.0,
            connectors,
            guard: guard.0,
            beat: heartbeat(std::time::Duration::from_secs(
                kanto_contracts::events::HEARTBEAT_SECONDS,
            )),
            pending: refresh_events(count),
            retry_count: count.is_none(),
            context,
        };
        Ok(JsonStream::new(futures_util::StreamExt::take_until(
            futures_util::stream::unfold(stream, |mut stream| async move {
                stream.next().await.map(|event| (event, stream))
            }),
            async move { lifecycle.wait_for_stop().await },
        )))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the generated client invokes the backend")
}

#[cfg(feature = "server")]
struct Live {
    receiver: tokio::sync::broadcast::Receiver<kanto_runtime::storage::db::signals::Scoped>,
    person: String,
    principal: Principal,
    connectors: Option<ConnectorRuntime>,
    guard: ContinuationAuthority,
    beat: tokio::time::Interval,
    pending: std::collections::VecDeque<AppEvent>,
    retry_count: bool,
    context: dioxus::fullstack::FullstackContext,
}

#[cfg(feature = "server")]
fn heartbeat(period: std::time::Duration) -> tokio::time::Interval {
    let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    beat
}

#[cfg(feature = "server")]
impl Live {
    /// The next event for this person, or `None` once the stream must end.
    async fn next(&mut self) -> Option<AppEvent> {
        let event = match self.pending.pop_front() {
            Some(event) => event,
            None => self.receive().await?,
        };
        // Recheck after selecting a frame, including queued and recovery frames.
        self.guard.revalidate().await.ok()?;
        Some(event)
    }

    async fn receive(&mut self) -> Option<AppEvent> {
        loop {
            tokio::select! {
                heard = self.receiver.recv() => match heard {
                    Ok(scoped) if scoped.principal == self.person => return Some(scoped.event),
                    Ok(_) => {}
                    // Events were missed: say the list may differ, so the client rereads it.
                    Err(RecvError::Lagged(_)) => {
                        // Stream reads outlive the request task; retain its resources for the reread.
                        let count = self.read_count().await;
                        self.retry_count = count.is_none();
                        self.pending = refresh_events(count);
                        return self.pending.pop_front();
                    }
                    Err(RecvError::Closed) => return None,
                },
                _ = self.beat.tick() => {
                    if self.retry_count {
                        if let Some(count) = self.read_count().await {
                            self.retry_count = false;
                            self.pending.push_back(AppEvent::AttentionChanged { count });
                        }
                    }
                    return Some(AppEvent::Heartbeat);
                }
            }
        }
    }

    async fn read_count(&mut self) -> Option<u32> {
        self.context
            .clone()
            .scope(attention_count(&self.principal, self.connectors.as_ref()))
            .await
    }
}

#[cfg(feature = "server")]
async fn attention_count(
    principal: &Principal,
    connectors: Option<&ConnectorRuntime>,
) -> Option<u32> {
    match crate::attention::current_feed(principal, connectors).await {
        Ok(feed) => Some(feed.count),
        Err(_) => {
            eprintln!("The live attention count could not be read.");
            None
        }
    }
}

#[cfg(feature = "server")]
fn refresh_events(count: Option<u32>) -> std::collections::VecDeque<AppEvent> {
    let mut pending = std::collections::VecDeque::new();
    if let Some(count) = count {
        pending.push_back(AppEvent::AttentionChanged { count });
    }
    pending.push_back(AppEvent::DataChanged {
        domain: ChangeDomain::All,
    });
    pending
}

#[cfg(feature = "server")]
fn unavailable(_: impl std::fmt::Debug) -> ServerFnError {
    ServerFnError::ServerError {
        code: 503,
        message: "Couldn't open the live updates.".into(),
        details: None,
    }
}

#[cfg(all(test, feature = "server"))]
mod tests;
