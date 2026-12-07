//! Root-owned browser identity intent. Public expectations cannot authenticate.
#[cfg(target_arch = "wasm32")]
use crate::features::identity::IdentityFailure;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
#[cfg(target_arch = "wasm32")]
use kanto_client::connection::ClientError;
use kanto_contracts::identity::SessionBinding;
#[cfg(target_arch = "wasm32")]
const SIGN_OUT_FAILURE: &str = "Couldn't sign out.";
#[derive(Clone)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) struct Identity {
    pub runtime_id: String,
    pub binding: Signal<Option<SessionBinding>>,
    pub pending: Signal<bool>,
    pub owner: ScopeId,
    pub authority: Signal<crate::features::authority_retirement::Epoch>,
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn connection(
) -> Result<kanto_client::browser::BrowserConnection, kanto_client::connection::ClientError> {
    let identity = consume_context::<Identity>();
    let binding = identity
        .binding
        .peek()
        .clone()
        .ok_or(kanto_client::connection::ClientError::Unauthorized)?;
    kanto_client::browser::BrowserConnection::same_origin()?.for_session(binding)
}
// Deliberately not Debug or serializable. Secrets live only in this owned request.
#[cfg(target_arch = "wasm32")]
enum Request {
    Login(String, String),
    Initialize(kanto_contracts::identity::InitializeRuntimeRequest),
    Logout,
}
#[cfg(target_arch = "wasm32")]
fn submit(
    request: Request,
    guard: Option<crate::features::workspace::Retirement>,
) -> impl std::future::Future<Output = Result<(), IdentityFailure>> {
    use futures_util::FutureExt;
    use kanto_client::browser::BrowserConnection;
    use kanto_client::identity::{CookieIdentityConnection, IdentityConnection};
    let mut identity = consume_context::<Identity>();
    let captured = identity.binding.peek().clone();
    let (send, receive) = futures_channel::oneshot::channel::<
        Result<
            (
                Option<SessionBinding>,
                crate::features::authority_retirement::Epoch,
            ),
            IdentityFailure,
        >,
    >();
    let logout = matches!(&request, Request::Logout);
    let blocked = move || {
        IdentityFailure::Blocked(
            if logout {
                SIGN_OUT_FAILURE
            } else {
                "Couldn't sign in."
            }
            .into(),
        )
    };
    let stale = || IdentityFailure::Request(ClientError::StaleContext);
    let relay = consume_context::<crate::features::authority_retirement::Relay>();
    let captured_epoch = relay.capture();
    if *identity.pending.peek()
        || (logout && guard.is_some_and(crate::features::workspace::Retirement::blocked))
    {
        let _ = send.send(Err(blocked()));
    } else {
        // The retained ancestor relay contains the ACTUAL mounted descendants.
        // A refused guard has no retirement side effects; failed/unknown requests
        // stay retired, including when the old cookie binding labels are equal.
        let epoch = match relay.retire(&captured_epoch) {
            Ok(epoch) => epoch,
            Err(_) => {
                let _ = send.send(Err(blocked()));
                return async move { receive.await.unwrap_or_else(|_| Err(stale())).map(|_| ()) }
                    .boxed_local();
            }
        };
        identity.pending.set(true);
        let source = BrowserConnection::same_origin().and_then(|c| match captured.clone() {
            Some(binding) => c.for_session(binding),
            None => c.for_runtime(identity.runtime_id.clone()),
        });
        dioxus::core::Runtime::current().spawn(identity.owner, async move {
            let result = async {
                let connection = source?;
                match request {
                    Request::Login(user, password) => {
                        connection.login(user, password).await.map(Some)
                    }
                    Request::Initialize(request) => connection.initialize(request).await.map(Some),
                    Request::Logout => match connection.logout().await {
                        Ok(()) | Err(kanto_client::connection::ClientError::Unauthorized) => {
                            Ok(None)
                        }
                        Err(error) => Err(error),
                    },
                }
            }
            .await;
            if !epoch.current()
                || !identity
                    .binding
                    .try_peek()
                    .is_ok_and(|binding| binding.as_ref() == captured.as_ref())
            {
                let _ = send.send(Err(stale()));
                return;
            }
            identity.pending.set(false);
            let result = if identity.binding.peek().as_ref() != captured.as_ref() {
                Err(stale())
            } else {
                result
                    .map_err(IdentityFailure::Request)
                    .and_then(|binding| {
                        relay.check(&epoch).map_err(|_| blocked())?;
                        if logout
                            && guard.is_some_and(crate::features::workspace::Retirement::blocked)
                        {
                            return Err(blocked());
                        }
                        if binding.as_ref().is_some_and(|binding| {
                            !binding.is_valid() || binding.runtime_id != identity.runtime_id
                        }) {
                            return Err(stale());
                        }
                        identity.authority.set(epoch.clone());
                        identity.binding.set(binding.clone());
                        Ok((binding, epoch))
                    })
            };
            let _ = send.send(result);
        });
    }
    async move {
        let (delivered, epoch) = receive.await.map_err(|_| stale())??;
        if !epoch.current()
            || *identity.authority.peek() != epoch
            || identity.binding.peek().as_ref() != delivered.as_ref()
        {
            return Err(stale());
        }
        Ok(())
    }
    .boxed_local()
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn login(
    username: String,
    password: String,
) -> impl std::future::Future<Output = Result<(), String>> {
    let operation = submit(Request::Login(username, password), None);
    async move {
        operation
            .await
            .map_err(|failure| failure.message(crate::app::sign_in_error))
    }
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn initialize(
    request: kanto_contracts::identity::InitializeRuntimeRequest,
) -> impl std::future::Future<Output = Result<(), ClientError>> {
    let operation = submit(Request::Initialize(request), None);
    async move { operation.await.map_err(IdentityFailure::setup) }
}
#[component]
pub(crate) fn SignOut() -> Element {
    let busy = use_signal(|| false);
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_variables))]
    let notices = crate::features::notice::use_notices();
    let guard = crate::features::workspace::capture_retirement(try_consume_context::<
        Signal<crate::models::AppState>,
    >());
    let relay = use_context::<crate::features::authority_retirement::Relay>();
    let reason = relay
        .blocker()
        .or_else(|| guard.and_then(crate::features::workspace::Retirement::blocker));
    rsx! {
        Div { class: "account-signout",
            Button { id: "account-sign-out", r#type: "button", class: "account-menu-item", disabled: busy() || reason.is_some(),
                title: reason.unwrap_or("Log out"), onclick: move |_| {
                #[cfg(target_arch = "wasm32")]
                {
                    // `Signal` is a Copy handle; rebind mutable here so the
                    // non-wasm build keeps these bindings immutable.
                    let mut busy = busy;
                    let operation = submit(Request::Logout, guard);
                    busy.set(true);
                    spawn(async move {
                        if let Err(failure) = operation.await {
                            notices.show(failure.message(|_| SIGN_OUT_FAILURE.into()));
                        }
                        busy.set(false);
                    });
                }
            }, crate::components::shared::icons::IconLogOut {} span { "Log out" } }
            if let Some(reason) = reason { span { class: "account-signout-reason", "{reason}" } }
        }
    }
}
