//! Pull-only durable publication pages. Transport/session authentication is unchanged.
use crate::connection::ClientError;
use kanto_contracts::device_notifications::*;
use std::future::Future;
/// A saved cursor no longer exists; read a fresh baseline without replaying history.
pub const NOTIFICATION_CURSOR_RESET: ClientError = ClientError::Rejected(410);

pub trait DeviceNotificationConnection {
    /// A cursor reset means the cursor is ahead of the feed; reread without a cursor.
    fn notification_page(
        &self,
        after: Option<u64>,
    ) -> impl Future<Output = Result<NotificationPage, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> DeviceNotificationConnection
    for crate::service::ServiceConnection<T>
{
    async fn notification_page(&self, after: Option<u64>) -> Result<NotificationPage, ClientError> {
        if after.is_some_and(|v| v > i64::MAX as u64) {
            return Err(ClientError::InvalidRequest);
        }
        let page: NotificationPage = self
            .json(
                "/api/settings/notifications/page",
                serde_json::json!({"request":NotificationPageRequest {after,limit:32}}),
            )
            .await?;
        if !page.valid_for(after, 32) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
}
#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn no_principal_in_public_page_and_cursor_is_validated() {
        let c = crate::in_process::InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/settings/notifications/page");
            assert!(!streaming);
            assert_eq!(
                body,
                serde_json::json!({"request":{"after":null,"limit":32}})
            );
            let bytes = serde_json::to_vec(&NotificationPage {
                open_requests: vec![],
                runtime_id: "r".into(),
                baseline: 8,
                next: 8,
                more: false,
                events: vec![],
            })
            .unwrap();
            Box::pin(async move { Ok(crate::in_process::InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(c.notification_page(None).await.unwrap().next, 8);
    }
}
