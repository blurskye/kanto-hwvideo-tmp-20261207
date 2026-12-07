use super::*;
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_role_and_enabled_aba_behind_writer_cannot_record_or_cas_configuration() {
    for change in ["role", "enabled"] {
        let f = Fixture::new().await;
        let raw = config::load(f.db()).await.unwrap();
        let original = f.request('a').await;
        let mut writer = hold_writer(f.db()).await;
        let task = waiting(&f, f.caller.clone(), original.clone()).await;
        if change == "role" {
            epochs::role_in(&mut writer, "owner", "user").await;
            epochs::role_in(&mut writer, "owner", "admin").await;
        } else {
            epochs::enabled_in(&mut writer, "owner", false).await;
            epochs::enabled_in(&mut writer, "owner", true).await;
        }
        writer.commit().await.unwrap();
        assert!(task.await.unwrap().is_err());
        assert_eq!(config::load(f.db()).await.unwrap(), raw);
        assert_eq!(journal_fixture::counts(f.db()).await, (0, 0));
        assert!(submit(&f.resources, &f.caller, &f.runtime, original)
            .await
            .is_err());
        f.finish();
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_original_paired_device_disable_enable_aba_behind_writer_is_not_new_authority() {
    let f = Fixture::new().await;
    let machines = f.resources.store.machines();
    let endpoint = "a".repeat(64);
    let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
    machines
        .create_pairing_invitation(
            &f.caller,
            "invite_AAAAAAAAAAAAAAAAAAAAAA",
            &crate::machines::secret_hash(&[1; 32]),
            now() + 60,
            now(),
        )
        .await
        .unwrap();
    machines
        .pair_device(
            "invite_AAAAAAAAAAAAAAAAAAAAAA",
            &[1; 32],
            &endpoint,
            device,
            "Fixture phone",
            &[3; 32],
            now(),
        )
        .await
        .unwrap();
    let proof = machines
        .authenticate_device_authority(&endpoint, device, &[3; 32], now())
        .await
        .unwrap();
    let paired = AuthenticatedCaller::from_device(f.resources.clone(), proof.clone())
        .await
        .unwrap();
    let raw = config::load(f.db()).await.unwrap();
    let original = f.request('b').await;
    let mut writer = hold_writer(f.db()).await;
    let task = waiting(&f, paired.clone(), original).await;
    epochs::device_enabled_in(&mut writer, device, false).await;
    epochs::device_enabled_in(&mut writer, device, true).await;
    writer.commit().await.unwrap();
    proof.revalidate().await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert!(paired.verify().await.is_err());
    assert_eq!(config::load(f.db()).await.unwrap(), raw);
    assert_eq!(journal_fixture::counts(f.db()).await, (0, 0));
    drop(paired);
    drop(proof);
    f.finish();
}
