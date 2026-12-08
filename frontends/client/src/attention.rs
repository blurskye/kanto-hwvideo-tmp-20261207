//! What needs the owner: one polled list across runs, bots, schedules and accounts,
//! and the seen mark that removes a finished item on every device.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::attention::*;
use std::future::Future;

pub trait AttentionConnection {
    /// Reads up to 64 pages, keeping validated rows if a later page cannot be read.
    fn attention(&self) -> impl Future<Output = Result<AttentionFeed, ClientError>>;
    /// Reads one validated page without waiting for the rest of the feed.
    fn attention_page(
        &self,
        after: Option<&AttentionCursor>,
    ) -> impl Future<Output = Result<AttentionPage, ClientError>>;
    fn dismiss_attention(&self, event_id: String) -> impl Future<Output = Result<(), ClientError>>;
}
fn valid(feed: &AttentionFeed) -> bool {
    let visible = feed.rows.iter().filter(|row| row.kind.needs_you()).count();
    let mut ids = std::collections::BTreeSet::new();
    feed.rows.len() <= MAX_ROWS
        && u32::try_from(visible).is_ok_and(|visible| visible <= feed.count)
        && feed
            .rows
            .iter()
            .all(|row| valid_event_id(&row.event_id) && ids.insert(row.event_id.as_str()))
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> AttentionConnection for crate::service::ServiceConnection<T> {
    async fn attention(&self) -> Result<AttentionFeed, ClientError> {
        let mut rows = Vec::new();
        let mut known = std::collections::BTreeSet::new();
        let mut after = None;
        let mut count = 0;
        for _ in 0..64 {
            let page = match self.attention_page(after.as_ref()).await {
                Ok(page) => page,
                Err(error) if after.is_none() => return Err(error),
                Err(_) => break,
            };
            if after.is_none() {
                count = page.feed.count;
            }
            // A row can move between two reads of the live feed.
            rows.extend(
                page.feed
                    .rows
                    .into_iter()
                    .filter(|row| known.insert(row.event_id.clone())),
            );
            after = page.next_after;
            if after.is_none() {
                break;
            }
        }
        let visible = u32::try_from(rows.iter().filter(|row| row.kind.needs_you()).count())
            .map_err(|_| ClientError::InvalidResponse)?;
        Ok(AttentionFeed {
            rows,
            count: count.max(visible),
        })
    }

    async fn attention_page(
        &self,
        after: Option<&AttentionCursor>,
    ) -> Result<AttentionPage, ClientError> {
        let request = match after {
            Some(after) => serde_json::json!({"after": after}),
            None => serde_json::json!({}),
        };
        let page: AttentionPage = self
            .json_with(
                "/api/attention/list",
                request,
                crate::service::Deadline::Unary(crate::service::UNARY_DEADLINE),
                MAX_ATTENTION_PAGE_BYTES,
            )
            .await?;
        if !valid(&page.feed) {
            return Err(ClientError::InvalidResponse);
        }
        if after.is_some() || page.next_after.is_some() {
            let mut last = after.map(AttentionCursor::order_key);
            for row in &page.feed.rows {
                let key = row.order_key();
                if last.is_some_and(|last| key <= last) {
                    return Err(ClientError::InvalidResponse);
                }
                last = Some(key);
            }
            if page.next_after.as_ref().is_some_and(|next| {
                page.feed.rows.last().map(AttentionRow::order_key) != Some(next.order_key())
            }) {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(page)
    }

    async fn dismiss_attention(&self, event_id: String) -> Result<(), ClientError> {
        if !valid_event_id(&event_id) {
            return Err(ClientError::InvalidRequest);
        }
        self.json::<()>(
            "/api/attention/dismiss",
            serde_json::json!({"event_id":event_id}),
        )
        .await
    }
}
impl<C: AttentionConnection> ClientSession<C> {
    pub async fn attention(&self) -> Reply<AttentionFeed> {
        self.reply(self.connection().attention().await)
    }
    pub async fn attention_page(&self, after: Option<&AttentionCursor>) -> Reply<AttentionPage> {
        self.reply(self.connection().attention_page(after).await)
    }
    pub async fn dismiss_attention(&self, event_id: String) -> Reply<()> {
        self.reply(self.connection().dismiss_attention(event_id).await)
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};

    fn feed(count: u32, ids: &[&str]) -> Vec<u8> {
        let rows = ids
            .iter()
            .map(|id| AttentionRow {
                event_id: (*id).into(),
                kind: AttentionKind::AccountSignIn {
                    account_id: "a".into(),
                    provider_id: "openai".into(),
                    label: "A".into(),
                },
                bot_id: None,
                project_id: None,
                chat_id: None,
                since: 0,
                seen: false,
            })
            .collect();
        serde_json::to_vec(&AttentionPage {
            feed: AttentionFeed { rows, count },
            next_after: None,
        })
        .unwrap()
    }
    fn connection(body: Vec<u8>) -> InProcessConnection {
        InProcessConnection::from_dispatch(move |path, request, stream| {
            assert_eq!(path, "/api/attention/list");
            assert_eq!(request, serde_json::json!({}));
            assert!(!stream);
            let body = body.clone();
            Box::pin(async move { Ok(InProcessBody::from_bytes(body)) })
        })
    }
    #[tokio::test]
    async fn a_complete_or_truncated_feed_with_unique_ids_is_accepted() {
        for count in [1, 2] {
            let c = connection(feed(count, &["account:a"]));
            let feed = c.attention().await.unwrap();
            assert_eq!(feed.rows.len(), 1);
            assert_eq!(feed.count, count);
        }
    }
    #[tokio::test]
    async fn an_undercount_or_repeated_event_is_refused() {
        for body in [
            feed(0, &["account:a"]),
            feed(2, &["account:a", "account:a"]),
        ] {
            let c = connection(body);
            assert_eq!(c.attention().await, Err(ClientError::InvalidResponse));
        }
    }
    #[tokio::test]
    async fn only_attention_events_can_be_dismissed() {
        let c = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/attention/dismiss");
            assert_eq!(body, serde_json::json!({"event_id":"run-failed:r"}));
            Box::pin(async { Ok(InProcessBody::from_bytes(b"null".to_vec())) })
        });
        c.dismiss_attention("run-failed:r".into()).await.unwrap();
        assert_eq!(
            c.dismiss_attention("whatever".into()).await,
            Err(ClientError::InvalidRequest)
        );
    }
}
