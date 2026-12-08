//! Configuration-operation tests with real issued sessions/devices and the same writer.
mod authority;
use super::*;
use crate::{
    configuration::service::{load, save_verified},
    storage::db::{
        queries::configuration::{
            self as config, original_operations::tests as journal_fixture, writer_tests as epochs,
        },
        test_support::{hold_writer, wait_for_writer},
        Database,
    },
};
use kanto_contracts::configuration::{Configuration, StoredAgent};
use std::path::PathBuf;
struct Fixture {
    root: PathBuf,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
    runtime: String,
}
impl Fixture {
    async fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-original-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            &root,
        )
        .await
        .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", now())
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        crate::storage::db::migrations::configuration_operations::migrate(
            &resources.store.database,
        )
        .await
        .unwrap();
        journal_fixture::count_writes(&resources.store.database).await;
        let session = resources
            .store
            .identity()
            .issue_session("owner", now())
            .await
            .unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
            .await
            .unwrap();
        // Explicit disposable ingress address, NOT authentication. The real
        // issued caller and SAME physical file/resources enforce authority;
        // API's protected installed runtime-ID adapter needs ingress acceptance.
        let runtime = uuid::Uuid::new_v4().simple().to_string();
        Self {
            root,
            resources,
            caller,
            token: session.token,
            runtime,
        }
    }
    fn db(&self) -> &Database {
        &self.resources.store.database
    }
    async fn request(&self, nonce: char) -> SubmitConfigurationOperation {
        let mut configuration = load(self.db(), self.caller.principal()).await.unwrap();
        configuration.set_primary_agent_prompt_text(" 日本 👩‍💻 e\u{301}\r\n\r▎\n  final  \n".into());
        request(&self.runtime, &nonce.to_string().repeat(64), configuration)
    }
    async fn fresh(&self) -> AuthenticatedCaller {
        let session = self
            .resources
            .store
            .identity()
            .issue_session("owner", now())
            .await
            .unwrap();
        AuthenticatedCaller::from_session(self.resources.clone(), session.token)
            .await
            .unwrap()
    }
    fn finish(self) {
        let root = self.root.clone();
        drop(self);
        std::fs::remove_dir_all(root).unwrap();
    }
}
fn now() -> i64 {
    i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap()
}
fn request(
    runtime: &str,
    nonce: &str,
    configuration: Configuration,
) -> SubmitConfigurationOperation {
    let digest = Sha256::digest(serde_json::to_vec(&configuration).unwrap());
    SubmitConfigurationOperation {
        reference: ConfigurationOperationReference {
            runtime_id: runtime.into(),
            nonce: nonce.into(),
            fingerprint: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        },
        configuration,
    }
}
async fn waiting(
    f: &Fixture,
    caller: AuthenticatedCaller,
    submitted: SubmitConfigurationOperation,
) -> tokio::task::JoinHandle<anyhow::Result<ConfigurationOperationStatus>> {
    let resources = f.resources.clone();
    let runtime = f.runtime.clone();
    let task = tokio::spawn(async move { submit(&resources, &caller, &runtime, submitted).await });
    wait_for_writer(f.db()).await;
    task
}

#[tokio::test]
async fn lost_ack_status_and_duplicate_observation_preserve_original_bytes_and_one_write() {
    let f = Fixture::new().await;
    let original = f.request('a').await;
    let accepted = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(accepted.matches(&original));
    // ACK intentionally discarded; current defaults/configuration may move on.
    let observed = status(
        &f.resources,
        &f.caller,
        &f.runtime,
        original.reference.clone(),
    )
    .await
    .unwrap();
    assert!(observed == accepted);
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original.clone())
            .await
            .unwrap()
            == accepted
    );
    assert_eq!(journal_fixture::counts(f.db()).await, (1, 1));
    let ConfigurationOperationStatus::Accepted(receipt) = observed else {
        panic!("actual CAS receipt");
    };
    assert_eq!(
        receipt.configuration.primary_agent_prompt_text().as_bytes(),
        original
            .configuration
            .primary_agent_prompt_text()
            .as_bytes()
    );
    f.finish();
}
#[tokio::test]
async fn same_nonce_different_text_or_fingerprint_cannot_reuse_acceptance() {
    let f = Fixture::new().await;
    let original = f.request('b').await;
    submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    let mut changed = original.configuration.clone();
    changed.set_primary_agent_prompt_text({
        let mut text = changed.primary_agent_prompt_text().to_owned();
        text.push('\r');
        text
    });
    let changed = request(&f.runtime, &original.reference.nonce, changed);
    assert!(submit(&f.resources, &f.caller, &f.runtime, changed.clone())
        .await
        .err()
        .unwrap()
        .is::<ReferenceConflict>());
    assert!(
        status(&f.resources, &f.caller, &f.runtime, changed.reference)
            .await
            .err()
            .unwrap()
            .is::<ReferenceConflict>()
    );
    assert_eq!(journal_fixture::counts(f.db()).await, (1, 1));
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_cas_has_one_write_and_both_definitive_original_outcomes() {
    let f = Fixture::new().await;
    let left = f.request('c').await;
    let right = f.request('d').await;
    let (a, b) = tokio::join!(
        submit(&f.resources, &f.caller, &f.runtime, left.clone()),
        submit(&f.resources, &f.caller, &f.runtime, right.clone())
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(matches!(
        (&a, &b),
        (
            ConfigurationOperationStatus::Accepted(_),
            ConfigurationOperationStatus::Rejected {
                reason: ConfigurationOperationRejection::Conflict,
                ..
            }
        ) | (
            ConfigurationOperationStatus::Rejected {
                reason: ConfigurationOperationRejection::Conflict,
                ..
            },
            ConfigurationOperationStatus::Accepted(_)
        )
    ));
    assert!(
        status(&f.resources, &f.caller, &f.runtime, left.reference)
            .await
            .unwrap()
            == a
    );
    assert!(
        status(&f.resources, &f.caller, &f.runtime, right.reference)
            .await
            .unwrap()
            == b
    );
    assert_eq!(journal_fixture::counts(f.db()).await, (2, 1));
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_session_aba_while_waiting_rolls_back_and_new_session_only_reads_missing_identity()
{
    let f = Fixture::new().await;
    let original = f.request('e').await;
    let raw = config::load(f.db()).await.unwrap();
    let mut writer = hold_writer(f.db()).await;
    let task = waiting(&f, f.caller.clone(), original.clone()).await;
    epochs::revoke_session_in(&mut writer, &f.token, true).await;
    writer.commit().await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(config::load(f.db()).await.unwrap(), raw);
    assert_eq!(journal_fixture::counts(f.db()).await, (0, 0));
    let fresh = f.fresh().await;
    assert_eq!(fresh.principal(), f.caller.principal());
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original.clone())
            .await
            .is_err(),
        "equal principal/new login cannot revive ORIGINAL write"
    );
    assert!(matches!(
        status(&f.resources, &fresh, &f.runtime, original.reference)
            .await
            .unwrap(),
        ConfigurationOperationStatus::NotObserved { .. }
    ));
    assert_eq!(journal_fixture::counts(f.db()).await, (0, 0));
    drop(fresh);
    f.finish();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_while_waiting_for_sqlite_writer_leaves_configuration_and_journal_unchanged() {
    let f = Fixture::new().await;
    let original = f.request('f').await;
    let raw = config::load(f.db()).await.unwrap();
    let writer = hold_writer(f.db()).await;
    let task = waiting(&f, f.caller.clone(), original).await;
    f.resources.handles.lifecycle.request_stop();
    writer.rollback().await.unwrap();
    assert!(task.await.unwrap().is_err());
    assert_eq!(config::load(f.db()).await.unwrap(), raw);
    assert_eq!(journal_fixture::counts(f.db()).await, (0, 0));
    f.finish();
}
#[tokio::test]
async fn accepted_status_uses_current_session_without_readmission_or_today_payload_and_old_write_stays_revoked(
) {
    let f = Fixture::new().await;
    let original = f.request('a').await;
    let accepted = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    let fresh = f.fresh().await;
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original.clone())
            .await
            .is_err()
    );
    let mut today = load(f.db(), fresh.principal()).await.unwrap();
    today.set_primary_agent_prompt_text("today unrelated\r\n".into());
    save_verified(&f.resources, &fresh, today.clone())
        .await
        .unwrap();
    let count = journal_fixture::counts(f.db()).await;
    assert!(
        status(&f.resources, &fresh, &f.runtime, original.reference.clone())
            .await
            .unwrap()
            == accepted
    );
    assert!(
        submit(&f.resources, &fresh, &f.runtime, original)
            .await
            .unwrap()
            == accepted,
        "observed original precedes stale CAS/defaults"
    );
    assert_eq!(journal_fixture::counts(f.db()).await, count);
    assert_eq!(count, (1, 2));
    drop(fresh);
    f.finish();
}
#[tokio::test]
async fn actual_paired_authority_save_preserves_none_budget_disabled_memory_roles_pins_and_omitted_name(
) {
    let f = Fixture::new().await;
    let machines = f.resources.store.machines();
    let endpoint = "a".repeat(64);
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
            "dev_AAAAAAAAAAAAAAAAAAAAAA",
            "Fixture phone",
            &[3; 32],
            now(),
        )
        .await
        .unwrap();
    let authority = machines
        .authenticate_device_authority(&endpoint, "dev_AAAAAAAAAAAAAAAAAAAAAA", &[3; 32], now())
        .await
        .unwrap();
    let paired = AuthenticatedCaller::from_device(f.resources.clone(), authority)
        .await
        .unwrap();
    let memory = crate::storage::db::queries::settings_context_memory::settings(f.db(), "owner")
        .await
        .unwrap();
    assert!(!memory.settings.layers.agent);
    let mut original = f.request('b').await;
    original.configuration.preferences.chat_budget = None;
    original.configuration.preferences.subagents_enabled = false;
    original.configuration.preferences.composer_motion = false;
    let pin = kanto_contracts::providers::pools::ModelSelection::Direct {
        provider_id: "disabled-provider".into(),
        account_id: "disabled-exact".into(),
        model_id: "exact/模型".into(),
        protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
    };
    original.configuration.agents.push(StoredAgent {
        tools: None,
        id: "disabled".into(),
        name: "Exact".into(),
        is_main_agent: false,
        is_subagent: false,
        description: " bytes\r\n".into(),
        icon: String::new(),
        provider: "disabled-provider".into(),
        model: "exact/模型".into(),
        default_thinking_variant: "unavailable".into(),
        prompt: " 旧\r\n\r▎\n".into(),
        tail: None,
        model_selection: Some(pin),
    });
    original = request(
        &f.runtime,
        &original.reference.nonce,
        original.configuration,
    );
    let result = submit(&f.resources, &paired, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(result.matches(&original));
    let ConfigurationOperationStatus::Accepted(receipt) = result else {
        panic!("genuine paired save");
    };
    let mut expected = original.configuration;
    expected.revision += 1;
    assert_eq!(receipt.configuration, expected);
    assert_eq!(load(f.db(), paired.principal()).await.unwrap(), expected);
    assert_eq!(
        crate::storage::db::queries::settings_context_memory::settings(f.db(), "owner")
            .await
            .unwrap(),
        memory
    );
    assert_eq!(journal_fixture::counts(f.db()).await, (1, 1));
    drop(paired);
    f.finish();
}
#[tokio::test]
async fn invalid_intent_is_recorded_once_and_foreign_custody_refuses_without_any_write() {
    let f = Fixture::new().await;
    let other = Fixture::new().await;
    let mut original = f.request('c').await;
    original.configuration.revision = 0;
    original = request(
        &f.runtime,
        &original.reference.nonce,
        original.configuration,
    );
    assert!(
        submit(&other.resources, &f.caller, &f.runtime, original.clone())
            .await
            .is_err()
    );
    let rejected = submit(&f.resources, &f.caller, &f.runtime, original.clone())
        .await
        .unwrap();
    assert!(matches!(
        &rejected,
        ConfigurationOperationStatus::Rejected {
            reason: ConfigurationOperationRejection::Invalid,
            ..
        }
    ));
    assert!(
        submit(&f.resources, &f.caller, &f.runtime, original.clone())
            .await
            .unwrap()
            == rejected
    );
    assert!(
        status(&f.resources, &f.caller, &f.runtime, original.reference)
            .await
            .unwrap()
            == rejected
    );
    assert_eq!(journal_fixture::counts(f.db()).await, (1, 0));
    assert_eq!(journal_fixture::counts(other.db()).await, (0, 0));
    other.finish();
    f.finish();
}
