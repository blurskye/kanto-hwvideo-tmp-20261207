//! Owner-only behavioral invariants; no network or canonical storage is used.
use super::replacement_metadata;
use crate::providers::accounts::ProviderAccount;
#[test]
fn replacing_an_owned_credential_keeps_the_same_id_pause_state_and_exact_label() {
    let old = ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "stable-account".into(),
        provider_id: "openai".into(),
        label: "旧\r\n label ".into(),
        enabled: false,
        credential_present: true,
    };
    let next = replacement_metadata(&old.id, &old.provider_id, &old.label, "", Some(&old));
    assert_eq!(next, old);
    let renamed = replacement_metadata(&old.id, &old.provider_id, " 名称\r\n ", "", Some(&old));
    assert_eq!(renamed.id, old.id);
    assert!(!renamed.enabled);
    assert!(renamed.credential_present);
    assert_eq!(renamed.label, " 名称\r\n ");
}
#[test]
fn new_placeholder_is_not_falsely_credential_ready() {
    let account = replacement_metadata("authority-id", "custom", "Gateway", "", None);
    assert_eq!(account.id, "authority-id");
    assert!(account.enabled);
    assert!(!account.credential_present);
}
