//! Same bank/CAS owner, not a second paired draft implementation.
use super::*;
use crate::features::session::{fixtures, verify_paired_owner};

#[tokio::test]
async fn verified_pair_uses_same_bank_preserves_exact_bytes_and_mount_aba_rejects_old_cas() {
    let runtime = "a".repeat(32);
    let status = Rc::new(RefCell::new(fixtures::paired_status(&runtime, "alice")));
    let session = fixtures::session(
        fixtures::endpoint(status, Default::default()),
        &runtime,
        "alice",
    );
    let owner = verify_paired_owner(session.clone()).await.unwrap();
    let mut app = AppState::default();
    app.auth.set_paired_owner(owner.clone());
    super::super::state::synchronize(&mut app);
    let mut bank = Bank::default();
    bank.synchronize(&app);
    assert_eq!(bank.slots.len(), 1);
    assert!(app.auth.binding.is_none());
    let original = bank.slots[0].token.clone();
    bank.slot_mut(&original)
        .unwrap()
        .receive(ComposerDraft {
            chat_id: 0,
            revision: 0,
            text: String::new(),
        })
        .unwrap();
    let text = "雪🙂 e\u{301}\r\n\r▎\n";
    super::super::state::edit(&mut app, original.owner, text.into());
    bank.synchronize(&app);
    let slot = bank.slot_mut(&original).unwrap();
    slot.debounce = 0;
    let write = slot.begin_write().unwrap();
    assert_eq!(write.request.text, text);
    assert_eq!(write.request.expected_revision, 0);
    super::super::state::composition(&mut app, original.owner, true);
    bank.synchronize(&app);
    let replacement = fixtures::session(session.connection().clone(), &runtime, "alice");
    let replacement = verify_paired_owner(replacement).await.unwrap();
    app.auth.set_paired_owner(replacement);
    super::super::state::synchronize(&mut app);
    bank.synchronize(&app);
    app.auth.set_paired_owner(owner);
    super::super::state::synchronize(&mut app);
    bank.synchronize(&app);
    assert!(bank.slot(&original).is_none());
    assert_eq!(
        bank.slots.len(),
        1,
        "same retained native owner/bank, no paired copy"
    );
    let fresh = &bank.slots[0];
    assert_eq!(fresh.token.owner, original.owner);
    assert_eq!(fresh.local.text, text);
    assert!(fresh.local.composing);
    assert!(!fresh.ready);
    assert!(fresh.token.generation != original.generation);
    assert!(fresh.writing.is_none(), "reconnect reloads before saving");
}
