//! Composition-owned transport. Feature controllers capture this exact connection.
use dioxus::{core::current_scope_id, prelude::*};
use kanto_client::connection::ClientError;
mod identity;
pub(crate) mod operations;
pub(crate) use identity::{verify_paired_owner, OwnerIdentity, VerifiedPairedOwner};
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) mod fixtures;
#[cfg(test)]
use kanto_client::connection::{ClientSession, ResourceContext};

/// The session owned by one verified mount.
///
/// The first verified connection/context creates the session; re-renders and
/// verification or bootstrap retries reuse that exact instance, so the feature
/// context, bootstrap loading and retry all share one epoch instead of racing
/// a newer session. Dropped with its mount; no process-global state.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct MountedSession<C> {
    slot: std::rc::Rc<std::cell::RefCell<Option<std::rc::Rc<ClientSession<C>>>>>,
}

#[cfg(test)]
impl<C> Default for MountedSession<C> {
    fn default() -> Self {
        Self {
            slot: std::rc::Rc::new(std::cell::RefCell::new(None)),
        }
    }
}

#[cfg(test)]
impl<C> MountedSession<C> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Return this mount's session, creating it from the first verified
    /// `connection`/`context` and reusing it for every later call.
    pub(crate) fn verified(
        &self,
        connection: C,
        context: ResourceContext,
    ) -> std::rc::Rc<ClientSession<C>> {
        self.slot
            .borrow_mut()
            .get_or_insert_with(|| std::rc::Rc::new(ClientSession::new(connection, context)))
            .clone()
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) type Endpoint = kanto_client::browser::BrowserConnection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Endpoint = kanto_client::in_process::InProcessConnection;
#[derive(Clone)]
pub(crate) struct Connection {
    pub endpoint: Result<Endpoint, ClientError>,
    pub owner: ScopeId,
    pub run_observer: std::rc::Rc<std::cell::RefCell<Option<dioxus::core::Task>>>,
}

/// The captured endpoint for the current render/task. Server rendering gets the
/// composition-injected authenticated connection; other platforms provide their
/// own transport before features are mounted.
pub(crate) fn current_endpoint() -> Result<Endpoint, ClientError> {
    try_consume_context::<Connection>()
        .map(|connection| connection.endpoint)
        .unwrap_or(Err(ClientError::Offline))
}

/// Composition-root injection for server rendering. The daemon presentation
/// builds an authenticated in-process connection and hands it to the UI before
/// the application mounts; there is no API-backed default.
#[cfg(feature = "server")]
pub(crate) fn provide_injected(endpoint: Result<Endpoint, ClientError>) {
    let owner = current_scope_id();
    use_context_provider(|| Connection {
        endpoint,
        owner,
        run_observer: Default::default(),
    });
}

pub(crate) fn provide() {
    // Always reserve the same hook slot, including when composition already
    // injected a connection. Finding our own context on a later render must
    // not skip a hook and shift every feature hook after this owner.
    use_hook(|| {
        // An injected composition connection wins; it already carries the verified
        // caller and must not be replaced by a second client.
        if try_consume_context::<Connection>().is_some() {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        let endpoint = Endpoint::same_origin().and_then(|connection| {
            let app = consume_context::<Signal<crate::models::AppState>>();
            let binding = app
                .peek()
                .auth
                .binding
                .clone()
                .ok_or(ClientError::Unauthorized)?;
            connection.for_session(binding)
        });
        #[cfg(not(target_arch = "wasm32"))]
        let endpoint: Result<Endpoint, ClientError> = Err(ClientError::Offline);
        let paired = try_consume_context::<VerifiedPairedOwner>();
        let paired_matches = paired.is_none();
        let endpoint = if !paired_matches {
            Err(ClientError::StaleContext)
        } else if let Some(paired) = &paired {
            Ok(paired.endpoint())
        } else {
            endpoint
        };
        let owner = current_scope_id();
        provide_context(Connection {
            endpoint,
            owner,
            run_observer: Default::default(),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> ResourceContext {
        ResourceContext {
            runtime_id: "0123456789abcdef0123456789abcdef".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        }
    }

    #[derive(Default)]
    struct HookProbe {
        before: Option<Signal<u32>>,
        after: Option<Signal<u32>>,
        connection: Option<Connection>,
    }

    fn hook_fixture(
        (injected, probe): (bool, std::rc::Rc<std::cell::RefCell<HookProbe>>),
    ) -> Element {
        let before = use_signal(|| 1u32);
        use_hook(|| {
            if injected {
                provide_context(Connection {
                    endpoint: Err(ClientError::Unauthorized),
                    owner: current_scope_id(),
                    run_observer: Default::default(),
                });
            }
        });
        provide();
        let after = use_signal(|| 41u32);
        let connection = consume_context::<Connection>();
        use_hook(|| {
            *probe.borrow_mut() = HookProbe {
                before: Some(before),
                after: Some(after),
                connection: Some(connection),
            };
        });
        rsx! { p { "{before}:{after}" } }
    }

    #[test]
    fn default_and_injected_connections_keep_hook_order_on_rerender() {
        for injected in [false, true] {
            let probe = std::rc::Rc::new(std::cell::RefCell::new(HookProbe::default()));
            let mut dom = VirtualDom::new_with_props(hook_fixture, (injected, probe.clone()));
            dom.rebuild_in_place();
            let mut before = probe.borrow().before.unwrap();
            let mut after = probe.borrow().after.unwrap();
            let connection = probe.borrow().connection.clone().unwrap();
            if injected {
                assert!(matches!(
                    connection.endpoint,
                    Err(ClientError::Unauthorized)
                ));
            } else {
                // Missing composition custody is explicitly offline, never a
                // synthesized native session, saved pairing or raw client.
                assert!(matches!(connection.endpoint, Err(ClientError::Offline)));
            }
            before.set(2);
            for _ in 0..4 {
                dom.render_immediate_to_vec();
            }
            assert_eq!(*after.peek(), 41);
            after.set(42);
            for _ in 0..4 {
                dom.render_immediate_to_vec();
            }
            let html = dioxus::ssr::render(&dom);
            assert!(html.contains("2") && html.contains("42"), "{html}");
            assert!(std::rc::Rc::ptr_eq(
                &connection.run_observer,
                &probe.borrow().connection.as_ref().unwrap().run_observer,
            ));
        }
    }

    #[test]
    fn one_verified_mount_reuses_its_session_across_rerenders_and_retries() {
        let mount = MountedSession::<()>::new();
        let first = mount.verified((), context());
        // A re-render or retry calls the owner again with the same verified
        // context: the same epoch, never a second session.
        let rerendered = mount.verified((), context());
        assert!(std::rc::Rc::ptr_eq(&first, &rerendered));
        assert_eq!(first.reply(Ok(7)).into_current(&rerendered), Ok(7));

        // A different verified mount is a different epoch even with identical
        // resource labels, so one pairing can never adopt another's reply.
        let other_mount = MountedSession::<()>::new();
        let other = other_mount.verified((), context());
        assert!(!std::rc::Rc::ptr_eq(&first, &other));
        assert_eq!(
            first.reply(Ok(7)).into_current(&other),
            Err(ClientError::StaleContext)
        );
    }
}
