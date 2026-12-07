//! The machine's live event stream, kept open for as long as the app wants it.
//! `subscribe` returns a `Subscription` that reconnects with a growing wait when the
//! connection drops or goes quiet, so a caller only reads `next`. A reconnected stream
//! starts with the machine's current attention count and an all-data invalidation,
//! so data missed while away is read again. It decides nothing about what an event
//! means; the app reacts to each one.
use crate::{
    connection::ClientError,
    service::{Body, Deadline, FramedJson, ServiceConnection, Transport},
};
use kanto_contracts::events::{AppEvent, DEAD_AFTER_SECONDS};
use serde_json::json;
use std::{future::Future, pin::Pin, task::Poll, time::Duration};

/// Events are a few dozen bytes; anything much larger is not this stream.
const MAX_EVENT_FRAME_BYTES: usize = 16 * 1024;
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// What the caller hears from a subscription.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// Something changed on the machine. Heartbeats never appear here.
    Event(AppEvent),
    /// The connection is gone; the next read waits `retry_in` and tries again.
    Reconnecting {
        error: ClientError,
        retry_in: Duration,
    },
    /// The machine refused this device. Nothing more will come.
    Ended(ClientError),
}

/// One open stream of events.
pub trait EventRead {
    /// `None` is the machine closing the stream.
    fn next(&mut self) -> impl Future<Output = Result<Option<AppEvent>, ClientError>>;
}
/// A connection that can open the event stream.
pub trait EventConnection {
    type Reader: EventRead;
    fn open_events(&self) -> impl Future<Output = Result<Self::Reader, ClientError>>;
}

pub struct EventReader<B> {
    frames: FramedJson<B, AppEvent>,
}
impl<B: Body> EventRead for EventReader<B> {
    async fn next(&mut self) -> Result<Option<AppEvent>, ClientError> {
        self.frames.next_item().await
    }
}
impl<T: Transport> EventConnection for ServiceConnection<T> {
    type Reader = EventReader<T::Body>;
    async fn open_events(&self) -> Result<Self::Reader, ClientError> {
        let body = self
            .0
            .post("/api/events", json!({}), Deadline::Stream)
            .await?;
        Ok(EventReader {
            frames: FramedJson::bounded(body, MAX_EVENT_FRAME_BYTES),
        })
    }
}

/// Waits the given time. The caller supplies it because the client owns no timer.
pub type Sleeper = Box<dyn FnMut(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

#[cfg(any(feature = "native-client", feature = "iroh-client"))]
pub fn tokio_sleeper() -> Sleeper {
    Box::new(|wait| Box::pin(tokio::time::sleep(wait)))
}

/// Opens a fresh connection to the machine for each attempt, so a machine that was
/// re-paired meanwhile is found again.
pub fn subscribe<K: EventConnection, C: FnMut() -> Result<K, ClientError>>(
    connect: C,
    sleep: Sleeper,
) -> Subscription<K, C> {
    Subscription {
        connect,
        sleep,
        reader: None,
        failures: 0,
        wait: None,
        ended: false,
    }
}

pub struct Subscription<K: EventConnection, C> {
    connect: C,
    sleep: Sleeper,
    reader: Option<K::Reader>,
    failures: u32,
    wait: Option<Duration>,
    ended: bool,
}

impl<K: EventConnection, C: FnMut() -> Result<K, ClientError>> Subscription<K, C> {
    /// The next thing to tell the app, or `None` once the machine has refused this device.
    /// Waits out the backoff before reconnecting; dropping this future loses nothing.
    pub async fn next(&mut self) -> Option<Update> {
        loop {
            if self.ended {
                return None;
            }
            if let Some(wait) = self.wait.take() {
                (self.sleep)(wait).await;
            }
            if self.reader.is_none() {
                let opened = match (self.connect)() {
                    Ok(connection) => connection.open_events().await,
                    Err(error) => Err(error),
                };
                match opened {
                    Ok(reader) => self.reader = Some(reader),
                    Err(error) => return Some(self.lost(error)),
                }
            }
            let Some(reader) = self.reader.as_mut() else {
                continue;
            };
            let limit = Duration::from_secs(DEAD_AFTER_SECONDS);
            match within(&mut self.sleep, limit, reader.next()).await {
                Some(Ok(Some(event))) => {
                    // Any frame says the connection is healthy.
                    self.failures = 0;
                    if event != AppEvent::Heartbeat {
                        return Some(Update::Event(event));
                    }
                }
                Some(Ok(None)) => return Some(self.lost(ClientError::Offline)),
                Some(Err(error)) => return Some(self.lost(error)),
                // Nothing, not even a heartbeat: the connection is dead without saying so.
                None => return Some(self.lost(ClientError::Offline)),
            }
        }
    }

    fn lost(&mut self, error: ClientError) -> Update {
        self.reader = None;
        if refused(&error) {
            self.ended = true;
            return Update::Ended(error);
        }
        self.failures = self.failures.saturating_add(1);
        let retry_in = reconnect_delay(self.failures);
        self.wait = Some(retry_in);
        Update::Reconnecting { error, retry_in }
    }
}

/// A refusal that trying again cannot change.
fn refused(error: &ClientError) -> bool {
    match error {
        ClientError::Unauthorized
        | ClientError::Forbidden
        | ClientError::Incompatible
        | ClientError::InvalidRequest
        | ClientError::StaleContext => true,
        ClientError::Rejected(status) | ClientError::Refused { status, .. } => {
            matches!(
                *status,
                400 | 401 | 403 | 404 | 405 | 410 | 412 | 422 | 426 | 428
            )
        }
        _ => false,
    }
}

/// Delay after consecutive failed observations; the first failure waits 500 ms.
pub fn reconnect_delay(failures: u32) -> Duration {
    (FIRST_WAIT * 2_u32.pow(failures.saturating_sub(1).min(6))).min(LONGEST_WAIT)
}

/// `work`'s result, or `None` if `limit` passes first.
async fn within<T>(
    sleep: &mut Sleeper,
    limit: Duration,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut timer = sleep(limit);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = work.as_mut().poll(cx) {
            return Poll::Ready(Some(value));
        }
        match timer.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

#[cfg(test)]
mod tests;
