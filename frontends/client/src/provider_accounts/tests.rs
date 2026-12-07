use super::*;
use crate::service::Body;
use serde_json::Value;
use std::{cell::RefCell, future::Future, time::Duration};
struct Bytes(Option<Vec<u8>>);
impl Body for Bytes {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.take())
    }
}
struct Fixture {
    requests: RefCell<Vec<(String, Value, Duration)>>,
    reply: Result<Value, ClientError>,
}
impl Transport for Fixture {
    type Body = Bytes;
    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<Bytes, ClientError> {
        let Deadline::Unary(timeout) = deadline else {
            panic!("expected a unary deadline for {path}");
        };
        self.requests
            .borrow_mut()
            .push((path.to_owned(), body, timeout));
        Ok(Bytes(Some(
            serde_json::to_vec(&self.reply.clone()?).unwrap(),
        )))
    }
}
fn endpoint(value: Value) -> ServiceConnection<Fixture> {
    ServiceConnection(Fixture {
        requests: RefCell::default(),
        reply: Ok(value),
    })
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        _ => panic!("controlled request is synchronous"),
    }
}
fn row(provider: &str, id: &str) -> Value {
    json!({"id":id,"provider_id":provider,"label":"Fixture","enabled":true,"credential_present":true,"revision":2,"operation_id":"retained"})
}
#[test]
fn account_routes_keep_credentials_write_only_and_reject_cross_scope_rows() {
    let connection = endpoint(row("p", "allocated"));
    let result = ready(
        connection.connect_provider_account(ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "retained".into(),
            expected_revision: None,
            id: String::new(),
            provider_id: "p".into(),
            label: "Fixture".into(),
            credential: "synthetic-only".into(),
        }),
    )
    .unwrap();
    assert_eq!(result.id, "allocated");
    assert_eq!(
        connection.0.requests.borrow()[0].0,
        "/api/provider/accounts/connect"
    );
    assert!(
        connection.0.requests.borrow()[0].2 > Duration::from_secs(30),
        "account connect must outlast backend discovery"
    );
    assert!(connection.0.requests.borrow()[0].1["request"]["credential"] == "synthetic-only");
    assert_eq!(
        connection.0.requests.borrow()[0].1["request"]["operation_id"],
        "retained"
    );
    assert!(connection.0.requests.borrow()[0].1["request"]["expected_revision"].is_null());
    assert!(serde_json::to_value(result)
        .unwrap()
        .get("credential")
        .is_none());
    for value in [
        json!([row("other", "a")]),
        json!([row("p", "a"), row("p", "a")]),
        json!([row("p", "")]),
    ] {
        assert_eq!(
            ready(endpoint(value).list_provider_accounts("p".into())),
            Err(ClientError::InvalidResponse)
        );
    }
    assert_eq!(
        ready(
            endpoint(row("p", "other")).update_provider_account(UpdateProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "retained".into(),
                expected_revision: 1,
                id: "a".into(),
                provider_id: "p".into(),
                label: "Fixture".into(),
                enabled: true,
            })
        ),
        Err(ClientError::InvalidResponse)
    );
    let connection = endpoint(json!({"pool_routes":3}));
    let deleted = ready(connection.delete_provider_account("p".into(), "a".into())).unwrap();
    assert_eq!(deleted.pool_routes, 3);
    let preview = endpoint(json!({"pool_routes":3}));
    assert_eq!(
        ready(preview.provider_account_delete_impact("p".into(), "a".into())).unwrap(),
        deleted
    );
    assert_eq!(
        preview.0.requests.borrow()[0].0,
        "/api/provider/accounts/delete-impact"
    );
    assert_eq!(
        connection.0.requests.borrow()[0].0,
        "/api/provider/accounts/delete"
    );
    assert_eq!(
        connection.0.requests.borrow()[0].1,
        json!({"provider_id":"p","account_id":"a"})
    );
}
#[test]
fn oauth_routes_preserve_attempt_identity_and_errors_are_not_success() {
    let connection = endpoint(
        json!({"id":"attempt","provider_id":"p","status":"pending","verification_uri":null,"user_code":null,"account_id":null,"error":null}),
    );
    assert!(ready(connection.start_provider_oauth(OAuthStartIntent {
        provider_id: "p".into(),
        method: String::new(),
        attempt_id: "attempt".into(),
        flow: OAuthFlow::Browser,
        target: None,
    }))
    .is_ok());
    assert!(matches!(
        ready(connection.provider_oauth_status("another".into())),
        Err(ClientError::InvalidResponse)
    ));
    let connection = endpoint(Value::Null);
    ready(connection.submit_provider_oauth_redirect("attempt".into(), "synthetic callback".into()))
        .unwrap();
    assert_eq!(
        connection.0.requests.borrow()[0].0,
        "/api/provider/oauth/redirect"
    );
    for error in [
        ClientError::Unauthorized,
        ClientError::Forbidden,
        ClientError::Conflict,
        ClientError::Offline,
    ] {
        let connection = ServiceConnection(Fixture {
            requests: RefCell::default(),
            reply: Err(error.clone()),
        });
        assert_eq!(
            ready(connection.delete_provider_account("p".into(), "a".into())),
            Err(error)
        );
    }
}
#[test]
fn oauth_start_rejects_mismatched_acknowledgements() {
    let mut intent = OAuthStartIntent {
        provider_id: "p".into(),
        method: "sign_in".into(),
        attempt_id: "attempt".into(),
        flow: OAuthFlow::Browser,
        target: Some(OAuthTarget {
            account_id: "original".into(),
            expected_revision: 7,
        }),
    };
    let ack = json!({"id":"attempt","provider_id":"p","status":"browser_authorization_required","account_id":"original"});
    for (key, wrong) in [
        ("id", json!("another")),
        ("provider_id", json!("other")),
        ("account_id", json!("different")),
        ("account_id", Value::Null),
    ] {
        let mut reply = ack.clone();
        reply[key] = wrong;
        assert!(matches!(
            ready(endpoint(reply).start_provider_oauth(intent.clone())),
            Err(ClientError::InvalidResponse)
        ));
    }
    intent.target = None;
    assert!(matches!(
        ready(endpoint(ack).start_provider_oauth(intent)),
        Err(ClientError::InvalidResponse)
    ));
}

#[test]
fn lost_ack_keeps_retained_operation_and_inspection_is_not_resend() {
    let connection = ServiceConnection(Fixture {
        requests: RefCell::default(),
        reply: Err(ClientError::Offline),
    });
    let request = ConnectProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        id: "owned".into(),
        provider_id: "p".into(),
        label: "字\r\n末\n".into(),
        credential: "protected-only".into(),
        operation_id: "same-intent".into(),
        expected_revision: Some(7),
    };
    assert_eq!(
        ready(connection.connect_provider_account(request)),
        Err(ClientError::Offline)
    );
    let bodies = connection.0.requests.borrow();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0].1["request"]["expected_revision"], 7);
    assert_eq!(bodies[0].1["request"]["label"], "字\r\n末\n");
    assert_eq!(bodies[0].1["request"]["operation_id"], "same-intent");
    let inspect = endpoint(
        json!({"kind":"credential_replacement","id":"credential-edit:same-intent","provider_id":"p","account_id":"owned","status":"outcome_unknown"}),
    );
    let view =
        ready(inspect.provider_account_operation_status("credential-edit:same-intent".into()))
            .unwrap();
    assert_eq!(view.status, "outcome_unknown");
    assert_eq!(
        inspect.0.requests.borrow()[0].0,
        "/api/provider/accounts/operation"
    );
    assert_eq!(inspect.0.requests.borrow().len(), 1);
    assert_eq!(
        inspect.0.requests.borrow()[0].1,
        json!({"id":"credential-edit:same-intent"})
    );
}
#[test]
fn refresh_sends_retained_revision_and_rejects_an_older_operation_ack() {
    let request = RefreshProviderAccountRequest {
        provider_id: "p".into(),
        account_id: "a".into(),
        operation_id: "new".into(),
        expected_revision: 7,
    };
    let usage = json!({"provider_id":"p","account_id":"a","cached_at":1,"subscription_quota":{"status":"unavailable"},"payg":{"status":"unavailable"}});
    let connection = endpoint(json!({"operation_id":"old","revision":8,"usage":usage}));
    assert_eq!(
        ready(connection.refresh_provider_account(request)),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(
        connection.0.requests.borrow()[0].1["request"]["operation_id"],
        "new"
    );
    assert_eq!(
        connection.0.requests.borrow()[0].1["request"]["expected_revision"],
        7
    );
    let empty = endpoint(Value::Null);
    assert!(matches!(
        ready(empty.start_provider_oauth(OAuthStartIntent {
            provider_id: "p".into(),
            method: String::new(),
            attempt_id: String::new(),
            flow: OAuthFlow::Browser,
            target: None,
        })),
        Err(ClientError::InvalidRequest)
    ));
    assert!(empty.0.requests.borrow().is_empty());
}

#[test]
fn usage_and_refresh_reject_a_different_account() {
    let value = json!({"provider_id":"p","account_id":"other","cached_at":1,
        "subscription_quota":{"status":"unavailable"},"payg":{"status":"unavailable"}});
    assert_eq!(
        ready(endpoint(value.clone()).load_provider_usage("p".into(), "a".into())),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(
        ready(
            endpoint(json!({"operation_id":"refresh-one","revision":2,"usage":value}))
                .refresh_provider_account(RefreshProviderAccountRequest {
                    provider_id: "p".into(),
                    account_id: "a".into(),
                    operation_id: "refresh-one".into(),
                    expected_revision: 1,
                })
        ),
        Err(ClientError::InvalidResponse)
    );
}
