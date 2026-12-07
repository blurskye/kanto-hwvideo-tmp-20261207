use super::*;
use crate::service::Body;
use serde_json::Value;
use std::cell::RefCell;

struct Bytes(Option<Vec<u8>>);
impl Body for Bytes {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.take())
    }
}
struct Fixture {
    requests: RefCell<Vec<(String, Value)>>,
    reply: Value,
}
impl Transport for Fixture {
    type Body = Bytes;
    async fn post(
        &self,
        path: &str,
        body: Value,
        _: crate::service::Deadline,
    ) -> Result<Bytes, ClientError> {
        self.requests.borrow_mut().push((path.to_owned(), body));
        Ok(Bytes(Some(serde_json::to_vec(&self.reply).unwrap())))
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        _ => panic!("fixture must be ready"),
    }
}
fn endpoint(reply: Value) -> ServiceConnection<Fixture> {
    ServiceConnection(Fixture {
        requests: RefCell::default(),
        reply,
    })
}
fn machine(id: Option<&str>, online: bool) -> Value {
    json!({
        "id": id,
        "name": "Desk",
        "os": "linux",
        "online": online,
        "last_seen_at": 1_700_000_000,
    })
}

#[test]
fn known_machines_start_with_this_one_then_paired_ones() {
    let connection = endpoint(json!([machine(None, true), machine(Some("m1"), false)]));
    let machines = ready(connection.known_machines()).unwrap();
    assert_eq!(machines[0].id, None);
    assert_eq!(machines[1].id.as_deref(), Some("m1"));
    assert!(!machines[1].online);
    assert_eq!(machines[1].last_seen_at, Some(1_700_000_000));
    assert_eq!(connection.0.requests.borrow()[0].0, "/api/machines/known");

    for reply in [
        json!([]),
        json!([machine(Some("m1"), true)]),
        json!([machine(None, true), machine(None, true)]),
    ] {
        assert!(matches!(
            ready(endpoint(reply).known_machines()),
            Err(ClientError::InvalidResponse)
        ));
    }
}

#[test]
fn reconnect_add_and_set_up_return_the_paired_machine() {
    let connection = endpoint(machine(Some("m1"), true));
    assert!(
        ready(connection.reconnect_machine("m1".into()))
            .unwrap()
            .online
    );
    assert!(matches!(
        ready(connection.reconnect_machine("m2".into())),
        Err(ClientError::InvalidResponse)
    ));
    ready(connection.add_machine("ticket".into())).unwrap();
    ready(connection.set_up_machine("ticket".into(), "owner".into(), "secret".into())).unwrap();
    let requests = connection.0.requests.borrow();
    assert_eq!(
        requests
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        [
            "/api/machines/known/reconnect",
            "/api/machines/known/reconnect",
            "/api/machines/known/add",
            "/api/machines/known/set-up"
        ]
    );
    assert_eq!(requests[0].1, json!({ "id": "m1" }));
    assert_eq!(requests[2].1, json!({ "ticket": "ticket" }));
    assert_eq!(
        requests[3].1,
        json!({ "ticket": "ticket", "username": "owner", "password": "secret" })
    );
    drop(requests);

    let this_machine = endpoint(machine(None, true));
    assert!(matches!(
        ready(this_machine.add_machine("ticket".into())),
        Err(ClientError::InvalidResponse)
    ));
}

#[test]
fn paired_devices_carry_when_they_were_paired() {
    let connection = endpoint(json!([{
        "id": "d1",
        "name": "Phone",
        "endpoint_id": "e1",
        "enabled": true,
        "last_seen_at": 1_700_000_100,
        "paired_at": 1_700_000_000,
    }]));
    let devices = ready(connection.paired_devices()).unwrap();
    assert_eq!(devices[0].paired_at, 1_700_000_000);
}
