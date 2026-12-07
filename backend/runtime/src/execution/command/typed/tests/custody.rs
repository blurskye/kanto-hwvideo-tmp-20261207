use super::*;
use crate::{
    credentials::{named::NamedSecrets, CredentialCustody},
    identity::Principal,
    storage::db::{migrations::named_secrets, queries::identity, Database},
};
use kanto_contracts::secrets::*;

struct CustodyFixture {
    root: PathBuf,
    owner: NamedSecrets,
    principal: Principal,
}
impl CustodyFixture {
    async fn new() -> Self {
        let (root, lease) = fixture("named-custody");
        drop(lease);
        let database = Database::connect("sqlite::memory:").await.unwrap();
        identity::migrate(&database).await.unwrap();
        crate::storage::db::queries::projects::migrate_workspaces(&database)
            .await
            .unwrap();
        named_secrets::migrate(&database).await.unwrap();
        identity::create_initial_admin(
            &database,
            "fixture-owner",
            "fixture-owner",
            "unused-hash",
            1,
        )
        .await
        .unwrap();
        let custody = CredentialCustody::open(&root, Default::default()).unwrap();
        Self {
            root,
            owner: NamedSecrets::new(database, custody),
            principal: Principal::verified("fixture-owner".into(), "admin".into()),
        }
    }
    async fn save(&self, slot: &str) -> SecretRef {
        self.owner
            .save(
                &self.principal,
                SaveSecretRequest {
                    id: "bound-secret".into(),
                    expected_revision: None,
                    definition: SecretDefinition {
                        owner: kanto_contracts::secrets::SecretOwner::You,
                        metadata: None,
                        name: "Scoped hook credential".into(),
                        expires_at: None,
                        consumers: vec![SecretConsumer {
                            kind: SecretConsumerKind::HookEnvironment,
                            id: "saved-hook".into(),
                            slot: slot.into(),
                        }],
                    },
                    replacement: Some(SecretInput::new("secret-token\r\n界".into())),
                },
                1,
            )
            .await
            .unwrap()
            .reference
    }
    async fn resolve(&self, slot: &str, reference: &SecretRef) -> SecretEnvironment {
        self.owner
            .resolve_environment(
                "fixture-owner",
                None,
                SecretConsumerKind::HookEnvironment,
                "saved-hook",
                &[(slot.into(), reference.clone())],
                2,
            )
            .await
            .unwrap()
    }
}
// Intentionally no Drop removing the fixture: a failed physical gate must retain
// its directory/custody for inspection until parent confirms all owned cleanup.

#[tokio::test]
async fn environment_custody_injects_only_bound_values_never_probe_or_argv() {
    let f = CustodyFixture::new().await;
    let reference = f.save("SERVICE_TOKEN").await;
    let env = f.resolve("SERVICE_TOKEN", &reference).await;
    assert_eq!(format!("{env:?}"), "SecretEnvironment([REDACTED])");
    let mut command = supervisor(Path::new("not-executed-systemd-run"));
    let request = Invocation::Typed(invocation(b"{\"event\":\"safe\"}".to_vec()).unwrap());
    let place = Place {
        granted_roots: vec!["/tmp".into()],
        cwd: "/tmp".into(),
    };
    validate_environment(&env).unwrap();
    request
        .apply_local_arguments(&mut command, &place, Some(&env))
        .unwrap();
    let entries: Vec<_> = command.as_std().get_envs().collect();
    assert_eq!(
        entries.len(),
        5,
        "one exact binding plus the existing four supervisor-owned entries"
    );
    assert!(entries.iter().any(|(name, value)| *name == "SERVICE_TOKEN"
        && value.is_some_and(|value| value == "secret-token\r\n界")));
    assert!(!entries
        .iter()
        .any(|(name, _)| *name == "UNRELATED_DAEMON_SECRET"));
    assert!(command
        .as_std()
        .get_args()
        .all(|arg| !arg.to_string_lossy().contains("secret-token")));
    let request = Invocation::Typed(
        TypedInvocation::new(
            PathBuf::from("/usr/bin/check"),
            vec!["secret-token\r\n界".into()],
            ".".into(),
            b"{}".to_vec(),
            30,
        )
        .unwrap(),
    );
    assert!(request.reject_resolved_secrets(&env).is_err());
    let event =
        serde_json::to_vec(&json!({"nested": [{"credential": "secret-token\r\n界"}]})).unwrap();
    let request = Invocation::Typed(invocation(event).unwrap());
    assert!(
        request.reject_resolved_secrets(&env).is_err(),
        "JSON escaping is not permission to send bound secrets over stdin"
    );
    let request = Invocation::Typed(invocation(b"{\"event\":\"safe\"}".to_vec()).unwrap());
    request.reject_resolved_secrets(&env).unwrap();
    let probe = super::super::super::supervisor(Path::new("not-executed-systemctl"));
    assert!(!probe
        .as_std()
        .get_envs()
        .any(|(name, _)| name == "SERVICE_TOKEN"));
    // Wrong consumer ID (including invocation ID instead of saved definition)
    // cannot resolve values. Revocation/revision mismatch are current checks.
    assert!(f
        .owner
        .resolve_environment(
            "fixture-owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "invocation-id",
            &[("SERVICE_TOKEN".into(), reference.clone())],
            2
        )
        .await
        .is_err());
    f.owner.revoke(&f.principal, &reference, 3).await.unwrap();
    assert!(f
        .owner
        .resolve_environment(
            "fixture-owner",
            None,
            SecretConsumerKind::HookEnvironment,
            "saved-hook",
            &[("SERVICE_TOKEN".into(), reference)],
            4
        )
        .await
        .is_err());
    std::fs::remove_dir_all(f.root).unwrap();
}
#[tokio::test]
async fn secret_owner_accepted_supervisor_slot_is_rejected_at_physical_boundary() {
    // Defend manager/environment integrity even if the consumer owner's allowed
    // slots evolve: the runner has no generic env map public escape hatch.
    let f = CustodyFixture::new().await;
    assert!(!kanto_contracts::secrets::valid_environment_slot(
        "SYSTEMD_UNIT_PATH"
    ));
    let reference = f.save("NOTIFY_SOCKET").await;
    let env = f.resolve("NOTIFY_SOCKET", &reference).await;
    let error = validate_environment(&env).unwrap_err().to_string();
    assert!(!error.contains("secret-token"));
    assert!(error.contains("No command started"));
    std::fs::remove_dir_all(f.root).unwrap();
}
#[tokio::test]
#[ignore = "requires non-root user-systemd: named consumer resolution plus a supervised process"]
async fn bound_environment_reaches_only_effect_and_all_secret_output_is_withheld() {
    nonroot();
    let f = CustodyFixture::new().await;
    let reference = f.save("SERVICE_TOKEN").await;
    let (root, lease) = fixture("secret-execution");
    let lifecycle = RuntimeLifecycle::new_shared();
    let named = f.owner.clone();
    let script = "import os,sys,base64; data=sys.stdin.buffer.read(); token=os.environ['SERVICE_TOKEN']; assert 'UNRELATED_DAEMON_SECRET' not in os.environ; sys.stdout.buffer.write(token.encode()+base64.b64encode(token.encode())); sys.stderr.buffer.write(token[::-1].encode())";
    let result = bounded_typed(
        &lifecycle,
        lease,
        python(script, vec![], b"{}".to_vec(), 3),
        async move {
            Ok(Some(
                named
                    .resolve_environment(
                        "fixture-owner",
                        None,
                        SecretConsumerKind::HookEnvironment,
                        "saved-hook",
                        &[("SERVICE_TOKEN".into(), reference)],
                        2,
                    )
                    .await?,
            ))
        },
        pending_stop(),
    )
    .await
    .unwrap();
    assert!(result.ok());
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    assert_eq!(result.outcome.stdout_bytes, 0);
    assert_eq!(result.outcome.stderr_bytes, 0);
    assert!(result.outcome.output_truncated);
    assert!(result
        .detail
        .as_deref()
        .unwrap()
        .contains("Output withheld"));
    assert!(!result.render().contains("secret-token"));
    release_fixture(root, &lifecycle, &result);
    std::fs::remove_dir_all(f.root).unwrap();
}
