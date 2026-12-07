//! Read-only storage settings through a registered runtime/session pair.
use super::*;
use crate::features::settings_services::paired_tests::{mount, pump, Transport};

#[tokio::test]
async fn storage_read_revalidates_the_session() {
    let transport = Transport::new(|path, _| {
        assert_eq!(path, "/api/infrastructure/settings");
        Ok(serde_json::to_vec(&super::tests::fixture()).unwrap())
    });
    let (mut dom, probe) = mount(transport.owner().await);
    let source = probe.borrow().source.clone().unwrap();
    let status = dom.in_scope(ScopeId::APP, || {
        Signal::new(StorageStatus {
            owner: Some(RequestOwner::runtime(source)),
            ..Default::default()
        })
    });
    dom.in_scope(ScopeId::APP, || load(status));
    pump(&mut dom);
    assert_eq!(
        status.peek().settings.as_ref(),
        Some(&super::tests::fixture())
    );
    assert!(!status.peek().reading);
    for call in transport
        .calls
        .borrow()
        .windows(3)
        .filter(|w| w[1] != "/api/auth/status")
    {
        assert_eq!(call[0], "/api/auth/status");
        assert_eq!(call[2], "/api/auth/status");
    }
}
