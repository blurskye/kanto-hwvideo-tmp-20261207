use super::*;
use crate::{
    identity::caller::{test_support::caller, AuthenticatedCaller},
    resources::RuntimeResources,
    storage::{db::test_support::Fixture, installed::DurableStore},
};

pub(super) async fn fixture() -> (Fixture, MachineService, AuthenticatedCaller) {
    let fixture = Fixture::sqlite().await;
    let store = DurableStore::from_test_database(fixture.database.clone(), fixture.root.clone());
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture-password-hash", 1)
        .await
        .unwrap();
    let machines = store.machines().clone();
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let owner = caller(&resources, "owner").await.unwrap();
    (fixture, machines, owner)
}

fn now() -> i64 {
    i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap()
}

#[tokio::test]
async fn sqlite_pairing_binds_peer_proof_and_revocation() {
    let (_fixture, machines, owner) = fixture().await;
    let now = now();
    let invite = "invite_AAAAAAAAAAAAAAAAAAAAAA";
    let endpoint = "a".repeat(64);
    let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
    machines
        .create_pairing_invitation(&owner, invite, &secret_hash(&[1; 32]), now + 60, now)
        .await
        .unwrap();
    assert!(machines
        .pair_device(invite, &[2; 32], &endpoint, device, "Phone", &[3; 32], now)
        .await
        .is_err());
    assert!(machines
        .iroh_invitation(invite)
        .await
        .unwrap()
        .unwrap()
        .consumed_at
        .is_none());
    let paired = machines
        .pair_device(invite, &[1; 32], &endpoint, device, "Phone", &[3; 32], now)
        .await
        .unwrap();
    assert_eq!(&paired, owner.principal());
    assert!(machines
        .pair_device(
            invite,
            &[1; 32],
            &"b".repeat(64),
            "dev_BBBBBBBBBBBBBBBBBBBBBB",
            "Attacker",
            &[4; 32],
            now,
        )
        .await
        .is_err());
    assert!(machines
        .authenticate_device(&"b".repeat(64), device, &[3; 32], now)
        .await
        .is_err());
    assert!(machines
        .authenticate_device(&endpoint, device, &[4; 32], now)
        .await
        .is_err());
    // A lost response can recover using the durable device proof, without consuming the invite again.
    assert_eq!(
        machines
            .authenticate_device(&endpoint, device, &[3; 32], now)
            .await
            .unwrap(),
        *owner.principal()
    );
    assert_eq!(machines.devices(owner.principal()).await.unwrap().len(), 1);
    assert!(machines.revoke_device(&owner, device).await.unwrap());
    assert!(machines
        .authenticate_device(&endpoint, device, &[3; 32], now)
        .await
        .is_err());
}

#[tokio::test]
async fn expiry_user_disable_and_role_changes_fail_closed() {
    let (_fixture, machines, owner) = fixture().await;
    let now = now();
    let invite = "invite_AAAAAAAAAAAAAAAAAAAAAA";
    let endpoint = "a".repeat(64);
    let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
    machines
        .create_pairing_invitation(&owner, invite, &secret_hash(&[1; 32]), now + 60, now)
        .await
        .unwrap();
    assert!(machines
        .pair_device(
            invite,
            &[1; 32],
            &endpoint,
            device,
            "Phone",
            &[3; 32],
            now + 60
        )
        .await
        .is_err());
    let pool = machines.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert!(machines
        .pair_device(invite, &[1; 32], &endpoint, device, "Phone", &[3; 32], now)
        .await
        .is_err());
    assert!(machines.devices(owner.principal()).await.is_err());
    sqlx::query("update users set enabled=true,role='user' where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert!(machines
        .create_pairing_invitation(&owner, invite, &secret_hash(&[1; 32]), now + 60, now)
        .await
        .is_err());
    assert!(machines
        .pair_device(invite, &[1; 32], &endpoint, device, "Phone", &[3; 32], now)
        .await
        .is_err());
    assert!(machines
        .iroh_invitation(invite)
        .await
        .unwrap()
        .unwrap()
        .consumed_at
        .is_none());
}

#[tokio::test]
async fn racing_pairing_claims_have_one_winner_and_failed_insert_rolls_back() {
    let (_fixture, machines, owner) = fixture().await;
    let now = now();
    let invite = "invite_AAAAAAAAAAAAAAAAAAAAAA";
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    machines
        .create_pairing_invitation(&owner, invite, &secret_hash(&[1; 32]), now + 60, now)
        .await
        .unwrap();
    let (left, right) = tokio::join!(
        machines.pair_device(
            invite,
            &[1; 32],
            &a,
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Phone",
            &[3; 32],
            now,
        ),
        machines.pair_device(
            invite,
            &[1; 32],
            &b,
            "dev_BBBBBBBBBBBBBBBBBBBBBB",
            "Phone",
            &[4; 32],
            now,
        ),
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    let devices = machines.devices(owner.principal()).await.unwrap();
    assert_eq!(devices.len(), 1);
    let fresh = "invite_BBBBBBBBBBBBBBBBBBBBBB";
    machines
        .create_pairing_invitation(&owner, fresh, &secret_hash(&[2; 32]), now + 60, now)
        .await
        .unwrap();
    // A new endpoint reusing an existing device ID fails the insert, and the
    // invitation claim rolls back with it.
    assert!(machines
        .pair_device(
            fresh,
            &[2; 32],
            &"c".repeat(64),
            &devices[0].id,
            "Duplicate",
            &[5; 32],
            now,
        )
        .await
        .is_err());
    assert!(machines
        .iroh_invitation(fresh)
        .await
        .unwrap()
        .unwrap()
        .consumed_at
        .is_none());
}
