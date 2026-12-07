//! Exposes authenticated paging through saved device notifications.
//! `notification_page` passes the caller, cursor and runtime ID from
//! `NotificationIngress` to the runtime notification owner.
//! It does not publish notifications or display alerts; runtime domain modules
//! publish them and frontends display them.
use dioxus::prelude::*;
use kanto_contracts::device_notifications::*;
#[cfg(feature = "server")]
#[derive(Clone)]
pub struct NotificationIngress {
    pub runtime_id: String,
}
#[post("/api/settings/notifications/page", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>, ingress: Option<dioxus::server::axum::Extension<NotificationIngress>>)]
pub async fn notification_page(
    request: NotificationPageRequest,
) -> Result<NotificationPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let ingress = ingress.ok_or_else(|| {
            ServerFnError::new("Committed notification publication is not installed.")
        })?;
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Runtime is unavailable."))?;
        kanto_runtime::device_notifications::page(
            &resources.store.database,
            &principal,
            &ingress.runtime_id,
            request,
        )
        .await
        .map_err(|error| {
            if error.is::<kanto_runtime::device_notifications::CursorReset>() {
                ServerFnError::ServerError {
                    code: 410,
                    message: error.to_string(),
                    details: None,
                }
            } else {
                ServerFnError::new("Couldn't load notifications.")
            }
        })
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated authenticated transport")
    }
}
