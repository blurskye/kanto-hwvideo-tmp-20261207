//! Settings retain their authenticated machine, runtime selection, or specific view.
use crate::{features::run_view, models::AppState};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::{
    infrastructure::InfrastructureSettings,
    memory::{EmbeddingDescriptor, VectorBackendStatus},
};
/// A private Settings operation retains its original lifetime, not today's
/// labels. View-scoped requests additionally fence project Edit A-B-A directly,
/// before a render/effect has had a chance to update any memo.
#[derive(Clone)]
pub(crate) struct RequestOwner {
    source: run_view::Source,
    scope: Scope,
}

/// Page props compare by value. An owner never stands in for another, so a page
/// holding one renders again with its parent.
impl PartialEq for RequestOwner {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

#[derive(Clone)]
enum Scope {
    Machine,
    Runtime,
    View(super::draft::Edit),
}

impl RequestOwner {
    pub(crate) fn machine(source: run_view::Source) -> Self {
        Self {
            source,
            scope: Scope::Machine,
        }
    }
    pub(crate) fn runtime(source: run_view::Source) -> Self {
        Self {
            source,
            scope: Scope::Runtime,
        }
    }
    pub(crate) fn view(source: run_view::Source) -> Self {
        let edit = source.app.peek().ui.project_selection_view.clone();
        Self {
            source,
            scope: Scope::View(edit),
        }
    }
    pub(crate) fn current(&self) -> bool {
        self.source
            .identity()
            .is_some_and(super::session::OwnerIdentity::is_valid)
            && match &self.scope {
                Scope::Machine => self.source.root_current() && self.source.authority_current(),
                Scope::Runtime => self.source.runtime_current(),
                Scope::View(edit) => {
                    self.source.current()
                        && self
                            .source
                            .app
                            .try_peek()
                            .is_ok_and(|state| &state.ui.project_selection_view == edit)
                }
            }
    }
    pub(crate) async fn revalidate(&self) -> Result<(), ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        match &self.scope {
            Scope::Machine => self.source.revalidate_retained().await?,
            Scope::Runtime => self.source.revalidate_runtime().await?,
            Scope::View(_) => self.source.revalidate().await?,
        }
        if self.current() {
            Ok(())
        } else {
            Err(ClientError::StaleContext)
        }
    }
    pub(crate) fn spawn(&self, future: impl std::future::Future<Output = ()> + 'static) {
        self.source.spawn(future);
    }
    pub(crate) fn endpoint(&self) -> Result<&super::session::Endpoint, ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.source
            .connection
            .endpoint
            .as_ref()
            .map_err(Clone::clone)
    }
}
/// One retry for a read, never a periodic refresh. Re-check its captured view
/// after the delay; the caller still fences publication.
pub(crate) async fn retry_read<T, F>(
    current: impl Fn() -> bool,
    mut read: impl FnMut() -> F,
) -> Result<T, ClientError>
where
    F: std::future::Future<Output = Result<T, ClientError>>,
{
    if !current() {
        return Err(ClientError::StaleContext);
    }
    match read().await {
        Ok(value) => Ok(value),
        Err(ClientError::StaleContext) => Err(ClientError::StaleContext),
        Err(_) => {
            futures_timer::Delay::new(std::time::Duration::from_millis(250)).await;
            if !current() {
                return Err(ClientError::StaleContext);
            }
            read().await
        }
    }
}
/// Only typed, definite backend refusals settle a submitted write. A transport,
/// stale/invalid reply or unknown HTTP outcome never permits another write.
pub(crate) fn write_settled<T>(result: &Result<T, ClientError>) -> bool {
    matches!(
        result,
        Ok(_)
            | Err(ClientError::Conflict
                | ClientError::InvalidRequest
                | ClientError::Forbidden
                | ClientError::Unauthorized)
    )
}
#[derive(Clone)]
struct SettingsSource(run_view::Source);
pub(crate) fn provide() {
    let app = use_context::<Signal<AppState>>();
    use_context_provider(|| SettingsSource(run_view::capture(app)));
}
fn current(mounted: &run_view::Source, request: &run_view::Source, chat: Option<i64>) -> bool {
    mounted.runtime_current()
        && chat.is_none_or(|chat| request.chat_id == chat && request.current())
}
macro_rules! operation {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $result:ty, $scope:expr $(,)?) => {
        pub(crate) fn $name($($arg: $ty),*) -> impl std::future::Future<Output=Result<$result, ClientError>> {
            let source = consume_context::<SettingsSource>().0;
            let request_view = run_view::capture(source.app);
            let chat:Option<i64>=$scope;
            let mounted = RequestOwner::runtime(source.clone());
            let request = if chat.is_some() { RequestOwner::view(request_view.clone()) } else { mounted.clone() };
            async move {
                if !current(&source,&request_view,chat) { return Err(ClientError::StaleContext); }
                mounted.revalidate().await?;
                if chat.is_some() { request.revalidate().await?; }
                if !current(&source,&request_view,chat) || !request.current() { return Err(ClientError::StaleContext); }
                let result = request.endpoint()?.$name($($arg),*).await;
                // Lost proof after a possibly accepted mutation is uncertainty,
                // never a definite authentication rejection or replay permission.
                mounted.revalidate().await.map_err(|_| ClientError::StaleContext)?;
                if chat.is_some() { request.revalidate().await.map_err(|_| ClientError::StaleContext)?; }
                if !current(&source,&request_view,chat) || !request.current() { return Err(ClientError::StaleContext); }
                result
            }
        }
    };
}
operation!(load_infrastructure_settings() -> InfrastructureSettings, None);
operation!(list_embedding_descriptors() -> Vec<EmbeddingDescriptor>, None);
operation!(vector_backend_status() -> VectorBackendStatus, None);

#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) mod paired_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn machine_preferences_and_chat_memory_have_distinct_stale_response_guards() {
        let mut dom = VirtualDom::new(|| {
            let _relay = crate::features::authority_retirement::provide();
            let mut app = use_signal(|| {
                let mut app = AppState::default();
                app.chat.selected_chat = 1;
                app
            });
            use_hook(move || {
                let mounted = run_view::capture(app);
                let request = run_view::capture(app);
                assert!(current(&mounted, &request, Some(1)));
                assert!(!current(&mounted, &request, Some(2)));
                app.write().chat.selected_chat = 2;
                assert!(!current(&mounted, &request, Some(1)));
                assert!(
                    current(&mounted, &request, None),
                    "Machine preferences do not belong to a chat"
                );
                let fresh = run_view::capture(app);
                assert!(
                    current(&mounted, &fresh, Some(2)),
                    "A fresh request captures the new chat without retargeting the mounted runtime"
                );
                app.write().projects.selected_id = Some("changed-project".into());
                assert!(!current(&mounted, &fresh, Some(2)));
            });
            rsx! {}
        });
        dom.rebuild_in_place();
    }
}
