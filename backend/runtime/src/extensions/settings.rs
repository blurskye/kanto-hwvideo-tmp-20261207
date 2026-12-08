//! Durable immutable installations use the existing Wasmi engine, with no host imports.
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{
        queries::{credentials::named as authority, extension_settings as q},
        Database,
    },
};
use kanto_contracts::{extension_settings::*, extensions::WasmInvocationResult};
use sha2::{Digest, Sha256};

pub(crate) const MAX_DESCRIPTION_BYTES: usize = 1024;

#[derive(Debug)]
pub enum Failure {
    Invalid,
    InvalidGrant,
    InvalidVersion,
    NotFound,
    Conflict,
    Forbidden,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "The extension bundle is invalid or uses unsupported contributions. Check its name, version, size and tool definitions.",
            Self::InvalidGrant => "The requested extension grant is not available.",
            Self::InvalidVersion => "Choose a valid extension version.",
            Self::NotFound => "The extension or version was not found.",
            Self::Forbidden => "You cannot change this extension.",
            Self::Conflict => "The extension changed. Reload before retrying.",
        })
    }
}
impl std::error::Error for Failure {}
fn permission_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<authority::Denied>().is_some() {
        Failure::Forbidden.into()
    } else {
        error
    }
}
#[derive(Clone)]
pub struct ExtensionSettings {
    database: Database,
}
impl ExtensionSettings {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
    async fn writer(
        &self,
        caller: &AuthenticatedCaller,
    ) -> anyhow::Result<crate::storage::db::Transaction<'_>> {
        caller.require_resources(
            &self.database,
            caller.principal().user_id(),
            &caller.custody(),
        )?;
        let mut tx = self.database.write_transaction().await?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|error| {
                if error.is::<crate::identity::caller::CallerRevoked>() {
                    Failure::Forbidden.into()
                } else {
                    error
                }
            })?;
        authority::authorize(&mut tx, caller.principal().user_id(), None, true)
            .await
            .map_err(permission_error)?;
        Ok(tx)
    }

    /// Current installation metadata, without loading executable or instruction bodies.
    pub async fn bootstrap_manifests(
        &self,
        p: &Principal,
    ) -> anyhow::Result<Vec<kanto_contracts::extensions::InstalledExtensionSummary>> {
        let mut tx = self.database.transaction().await?;
        authority::authorize(&mut tx, p.user_id(), None, false)
            .await
            .map_err(permission_error)?;
        let manifests = q::manifests(&mut tx, p.user_id()).await?;
        tx.commit().await?;
        Ok(manifests)
    }
    pub async fn list(&self, p: &Principal, after: Option<&str>) -> anyhow::Result<ExtensionPage> {
        let mut tx = self.database.transaction().await?;
        authority::authorize(&mut tx, p.user_id(), None, true)
            .await
            .map_err(permission_error)?;
        let page = q::list(&mut tx, p.user_id(), after.unwrap_or("")).await?;
        tx.commit().await?;
        Ok(page)
    }
    pub async fn install(
        &self,
        caller: &AuthenticatedCaller,
        r: InstallExtension,
    ) -> anyhow::Result<ExtensionView> {
        let p = caller.principal();
        let bundle = validated_bundle(r.bundle).await?;
        let r = InstallExtension { bundle, ..r };
        let digest = bundle_digest(&serde_json::to_vec(&r.bundle)?);
        let mut tx = self.writer(caller).await?;
        let view = q::install(&mut tx, p.user_id(), &r, &digest).await?;
        clear_instruction_selection(&mut tx, p, &view.reference.id).await?;
        tx.commit().await?;
        Ok(view)
    }
    pub async fn configure(
        &self,
        caller: &AuthenticatedCaller,
        r: ConfigureExtension,
    ) -> anyhow::Result<ExtensionView> {
        let p = caller.principal();
        let mut tx = self.writer(caller).await?;
        let row = q::load(&mut tx, p.user_id(), &r.reference.id)
            .await?
            .ok_or(Failure::NotFound)?;
        anyhow::ensure!(row.view.reference == r.reference, Failure::Conflict);
        let mut seen = std::collections::BTreeSet::new();
        anyhow::ensure!(
            r.allowed_tools.len() <= 128
                && r.allowed_tools
                    .iter()
                    .all(|id| seen.insert(id) && row.view.available_tools.contains(id))
                && (row.view.kind == ExtensionKind::Instructions || !r.instructions_granted),
            Failure::InvalidGrant
        );
        let policy =
            crate::storage::db::queries::tool_policy_settings::load(&mut tx, p.user_id()).await?;
        anyhow::ensure!(policy.revision == r.policy_revision, Failure::Conflict);
        let before = crate::tools::installed::enabled_count(&mut tx, p.user_id()).await?;
        crate::tools::installed::set_selection(
            &mut tx,
            p.user_id(),
            policy,
            row.view.available_tools.iter().map(|tool| {
                (
                    r.reference.tool_policy_key(tool),
                    r.allowed_tools.contains(tool),
                )
            }),
        )
        .await?;
        let view = q::configure(&mut tx, p.user_id(), &r).await?;
        crate::tools::installed::check_limits(&mut tx, p.user_id(), before).await?;
        clear_instruction_selection(&mut tx, p, &r.reference.id).await?;
        tx.commit().await?;
        Ok(view)
    }
    pub async fn versions(
        &self,
        p: &Principal,
        r: &ExtensionRef,
        before: Option<i64>,
    ) -> anyhow::Result<ExtensionVersionPage> {
        anyhow::ensure!(before.is_none_or(|b| b > 0), Failure::InvalidVersion);
        let mut tx = self.database.transaction().await?;
        authority::authorize(&mut tx, p.user_id(), None, true)
            .await
            .map_err(permission_error)?;
        anyhow::ensure!(before.is_none_or(|b| b > 0), Failure::Invalid);
        q::require_revision(&mut tx, p.user_id(), r).await?;
        let page = q::version_page(&mut tx, p.user_id(), r, before.unwrap_or(i64::MAX)).await?;
        tx.commit().await?;
        Ok(page)
    }
    pub async fn rollback(
        &self,
        caller: &AuthenticatedCaller,
        r: RollbackExtension,
    ) -> anyhow::Result<ExtensionView> {
        anyhow::ensure!(r.version_revision > 0, Failure::InvalidVersion);
        let p = caller.principal();
        let mut tx = self.database.transaction().await?;
        authority::authorize(&mut tx, p.user_id(), None, true)
            .await
            .map_err(permission_error)?;
        q::require_revision(&mut tx, p.user_id(), &r.reference).await?;
        anyhow::ensure!(r.version_revision > 0, Failure::Invalid);
        let (bytes, digest) =
            q::version(&mut tx, p.user_id(), &r.reference.id, r.version_revision).await?;
        tx.commit().await?;
        let bundle: ExtensionBundle = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(
            bundle.id() == r.reference.id && bundle_digest(&bytes) == digest,
            "Extension history does not match its saved ID or digest."
        );
        let bundle = super::blocking(move || {
            validate_stored_bundle(&bundle).map_err(|_| Failure::Invalid)?;
            Ok(bundle)
        })
        .await?;
        let digest = bundle_digest(&serde_json::to_vec(&bundle)?);
        let mut tx = self.writer(caller).await?;
        let view = q::install(
            &mut tx,
            p.user_id(),
            &InstallExtension {
                expected_revision: Some(r.reference.revision),
                bundle,
            },
            &digest,
        )
        .await?;
        clear_instruction_selection(&mut tx, p, &r.reference.id).await?;
        tx.commit().await?;
        Ok(view)
    }
    pub async fn uninstall(
        &self,
        caller: &AuthenticatedCaller,
        r: ExtensionRef,
    ) -> anyhow::Result<()> {
        let p = caller.principal();
        let mut tx = self.writer(caller).await?;
        q::uninstall(&mut tx, p.user_id(), &r).await?;
        clear_instruction_selection(&mut tx, p, &r.id).await?;
        tx.commit().await
    }
    pub async fn inspect_instructions(
        &self,
        p: &Principal,
        r: &ExtensionRef,
    ) -> anyhow::Result<String> {
        let mut tx = self.database.transaction().await?;
        authority::authorize(&mut tx, p.user_id(), None, true)
            .await
            .map_err(permission_error)?;
        let row = q::load(&mut tx, p.user_id(), &r.id)
            .await?
            .ok_or(Failure::NotFound)?;
        anyhow::ensure!(row.view.reference == *r, Failure::Conflict);
        match row.bundle {
            ExtensionBundle::Instructions { text, .. } => {
                tx.commit().await?;
                Ok(text)
            }
            _ => Err(Failure::Invalid.into()),
        }
    }
    /// Existing dispatcher owns tool-start/settlement facts and cancellation. This is not a new agent loop.
    pub async fn invoke_tool(
        &self,
        run_id: &str,
        chat_id: i64,
        r: &ExtensionRef,
        tool: &str,
        input: serde_json::Value,
        policy_revision: i64,
    ) -> anyhow::Result<WasmInvocationResult> {
        let permit = super::blocking_slot().await?;
        let key = tool_key(&r.id, tool);
        let (_, request, _, _, _) = crate::runs::service::load_execution(&self.database, run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Run missing."))?;
        anyhow::ensure!(
            request.mode != kanto_contracts::runs::AgentRunMode::Plan,
            "Planning mode cannot execute installed tools."
        );
        crate::policy::access::require_bound(&self.database, &request, run_id, chat_id).await?;
        crate::policy::access::require_effect(
            crate::policy::access::captured(&request)?,
            crate::policy::access::Effect::UnconfinedExternal,
        )?;
        let principal = request
            .execution_principal
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Run authority missing."))?;
        let mut tx = self.database.transaction().await?;
        authority::authorize(
            &mut tx,
            principal,
            request.project_directory_id.as_deref(),
            false,
        )
        .await?;
        let row = q::load(&mut tx, principal, &r.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Extension missing."))?;
        anyhow::ensure!(
            row.view.reference == *r
                && row.view.enabled
                && row.view.allowed_tools.iter().any(|t| t == tool),
            "Extension changed, disabled or tool not granted."
        );
        tx.commit().await?;
        let ExtensionBundle::Wasm { manifest, modules } = row.bundle else {
            anyhow::bail!("Not a Wasm tool.")
        };
        let contribution = manifest
            .contributes
            .tools
            .iter()
            .find(|t| t.id == tool)
            .ok_or_else(|| anyhow::anyhow!("Tool missing."))?;
        let module = modules
            .iter()
            .find(|m| m.id == contribution.module)
            .ok_or_else(|| anyhow::anyhow!("Module missing."))?;
        crate::policy::settings::ToolPolicies::new(self.database.clone())
            .require(
                principal,
                policy_revision,
                &key,
                &crate::policy::settings::MeasuredEffect {
                    project: request.project_directory_id.as_deref(),
                    path: None,
                    program: None,
                    host: None,
                    path_confined: true,
                    program_confined: true,
                    network_confined: true,
                },
            )
            .await?;
        if let Some(authority) = crate::tools::dispatch::current_effect_authority() {
            authority().await?;
        }
        crate::policy::access::require_bound(&self.database, &request, run_id, chat_id).await?;
        let bytes = module.bytes.clone();
        let function = contribution.function.clone();
        super::run_blocking(permit, move || {
            super::wasm::invoke_json_bytes(&bytes, &function, &input)
        })
        .await
    }
}
fn bundle_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn clear_instruction_selection(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &Principal,
    id: &str,
) -> anyhow::Result<()> {
    if crate::storage::db::queries::configuration::remove_instruction_selection(tx, id).await? {
        use kanto_contracts::events::{AppEvent, ChangeDomain};
        tx.publish(
            principal.user_id(),
            AppEvent::DataChanged {
                domain: ChangeDomain::Configuration,
            },
        );
    }
    Ok(())
}

async fn validated_bundle(bundle: ExtensionBundle) -> anyhow::Result<ExtensionBundle> {
    super::blocking(move || {
        validate_bundle(&bundle).map_err(|_| Failure::Invalid)?;
        Ok(bundle)
    })
    .await
}

pub fn validate_bundle(bundle: &ExtensionBundle) -> anyhow::Result<()> {
    if let ExtensionBundle::Wasm { manifest, .. } = bundle {
        anyhow::ensure!(
            manifest
                .description
                .as_ref()
                .is_none_or(|text| text.len() <= MAX_DESCRIPTION_BYTES),
            "Manifest description exceeds {MAX_DESCRIPTION_BYTES} bytes."
        );
    }
    validate_stored_bundle(bundle)
}

fn validate_stored_bundle(bundle: &ExtensionBundle) -> anyhow::Result<()> {
    anyhow::ensure!(
        crate::policy::settings::safe_id(bundle.id()) && !bundle.id().contains(':'),
        "Invalid extension ID."
    );
    anyhow::ensure!(
        serde_json::to_vec(bundle)?.len() <= MAX_EXTENSION_BUNDLE_BYTES,
        "Extension bundle exceeds 8 MiB."
    );
    match bundle {
        ExtensionBundle::Instructions {
            name,
            version,
            text,
            ..
        } => anyhow::ensure!(
            !name.trim().is_empty()
                && name.len() <= 256
                && !version.is_empty()
                && version.len() <= 128
                && text.len() <= 1024 * 1024,
            "Invalid instruction bundle."
        ),
        ExtensionBundle::Wasm { manifest, modules } => {
            anyhow::ensure!(
                !manifest.name.trim().is_empty()
                    && manifest.name.len() <= 256
                    && !manifest.version.is_empty()
                    && manifest.version.len() <= 128,
                "Invalid manifest identity."
            );
            anyhow::ensure!(
                manifest.description.as_ref().is_none_or(|text| {
                    text.chars().count()
                        <= kanto_contracts::extensions::MAX_DISCOVERY_DESCRIPTION_CHARS
                }),
                "Extension description exceeds the discovery limit."
            );
            let c = &manifest.contributes;
            let caps = &manifest.capabilities;
            anyhow::ensure!(
                c.providers.is_empty()
                    && c.commands.is_empty()
                    && c.sidebar.is_empty()
                    && c.panels.is_empty()
                    && c.workflow_nodes.is_empty()
                    && caps.workflow_nodes.is_empty()
                    && caps.channels.is_empty()
                    && caps.providers.is_empty()
                    && !caps.skills
                    && caps.tools.is_empty(),
                "Only JSON Wasm tool contributions are installable."
            );
            anyhow::ensure!(
                !modules.is_empty()
                    && modules.len() <= 16
                    && modules.len() == manifest.wasm.len()
                    && c.tools.len() <= 128,
                "Invalid module/tool count."
            );
            let engine = super::wasm::engine();
            let mut ids = std::collections::BTreeSet::new();
            for m in modules {
                anyhow::ensure!(
                    crate::policy::settings::safe_id(&m.id) && ids.insert(&m.id),
                    "Invalid module identity."
                );
                let declared = manifest
                    .wasm
                    .iter()
                    .find(|w| w.id == m.id)
                    .ok_or_else(|| anyhow::anyhow!("Undeclared module."))?;
                let p = &declared.permissions;
                anyhow::ensure!(
                    declared.abi == "kanto:json-v0"
                        && p.filesystem.is_empty()
                        && p.network.is_empty()
                        && p.providers.is_empty()
                        && p.auth.is_empty()
                        && p.ui.is_empty(),
                    "This JSON ABI has no host file/network/auth/UI imports."
                );
                let module = super::wasm::compile(&engine, &m.bytes)?;
                anyhow::ensure!(
                    module
                        .get_export("memory")
                        .is_some_and(|e| e.memory().is_some()),
                    "JSON ABI requires exported memory."
                );
                use wasmi::ValType::{I32, I64};
                function_type(&module, "kanto_alloc", &[I32], &[I32])?;
                function_type(&module, "kanto_free", &[I32, I32], &[])?;
                for tool in c.tools.iter().filter(|t| t.module == m.id) {
                    function_type(&module, &tool.function, &[I32, I32], &[I64])?;
                }
                // Check unexported resources too, without any host imports or tool call.
                super::wasm::instantiate(&engine, &module)?;
            }
            let mut names = std::collections::BTreeSet::new();
            for t in &c.tools {
                anyhow::ensure!(
                    crate::policy::settings::safe_id(&t.id)
                        && !t.id.contains(':')
                        && names.insert(&t.id)
                        && ids.contains(&t.module)
                        && !t.function.is_empty()
                        && t.parameters.get("type").and_then(serde_json::Value::as_str)
                            == Some("object"),
                    "Invalid tool declaration."
                );
                crate::providers::session::tools::validate_schema(&t.parameters)?;
            }
        }
    }
    Ok(())
}
fn function_type(
    module: &wasmi::Module,
    name: &str,
    params: &[wasmi::ValType],
    results: &[wasmi::ValType],
) -> anyhow::Result<()> {
    let export = module
        .get_export(name)
        .ok_or_else(|| anyhow::anyhow!("JSON ABI function is missing."))?;
    anyhow::ensure!(
        export
            .func()
            .is_some_and(|f| f.params() == params && f.results() == results),
        "JSON ABI function signature is incompatible."
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    async fn instruction_text(
        database: &Database,
        principal: &str,
        reference: &ExtensionRef,
    ) -> anyhow::Result<String> {
        let mut tx = database.transaction().await?;
        let mut captured = crate::extensions::bindings::capture_instructions(
            &mut tx,
            principal,
            std::slice::from_ref(reference),
        )
        .await?;
        tx.commit().await?;
        Ok(captured.pop().expect("one selected bundle").text)
    }

    #[tokio::test]
    async fn installed_instructions_require_exact_current_grants_and_rollback_is_disabled() {
        let root = crate::storage::db::test_support::TestDirectory::new();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        let identity = store.identity();
        identity
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let session = identity.issue_session("owner", now).await.unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let caller = AuthenticatedCaller::from_session(resources, session.token.clone())
            .await
            .unwrap();
        let owner = ExtensionSettings::new(store.database.clone());
        let p = caller.principal();
        let other = Principal::verified("other".into(), "admin".into());
        let bundle = ExtensionBundle::Instructions {
            id: "rules".into(),
            name: "Rules".into(),
            version: "1".into(),
            text: "👩‍💻\r\n字\0\n".into(),
        };
        let installed = owner
            .install(
                &caller,
                InstallExtension {
                    expected_revision: None,
                    bundle,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            owner
                .inspect_instructions(p, &installed.reference)
                .await
                .unwrap(),
            "👩‍💻\r\n字\0\n"
        );
        assert!(owner
            .inspect_instructions(&other, &installed.reference)
            .await
            .is_err());
        assert!(
            instruction_text(&store.database, p.user_id(), &installed.reference)
                .await
                .is_err()
        );
        let granted = owner
            .configure(
                &caller,
                ConfigureExtension {
                    reference: installed.reference,
                    policy_revision: installed.policy_revision,
                    enabled: true,
                    allowed_tools: vec![],
                    instructions_granted: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            instruction_text(&store.database, p.user_id(), &granted.reference)
                .await
                .unwrap(),
            "👩‍💻\r\n字\0\n"
        );
        let mut configuration = crate::configuration::service::current(&store.database)
            .await
            .unwrap();
        configuration.preferences.instruction_bundles = vec![granted.reference.clone()];
        let saved = crate::configuration::service::save_unchecked(&store.database, configuration)
            .await
            .unwrap();
        let disabled = owner
            .configure(
                &caller,
                ConfigureExtension {
                    reference: granted.reference.clone(),
                    policy_revision: granted.policy_revision,
                    enabled: false,
                    allowed_tools: vec![],
                    instructions_granted: true,
                },
            )
            .await
            .unwrap();
        let (revision, payload) = crate::storage::db::queries::configuration::load(&store.database)
            .await
            .unwrap();
        assert_eq!(revision, saved.revision + 1);
        let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(
            payload["preferences"]["instruction_bundles"],
            serde_json::json!([])
        );

        let reenabled = owner
            .configure(
                &caller,
                ConfigureExtension {
                    reference: disabled.reference,
                    policy_revision: disabled.policy_revision,
                    enabled: true,
                    allowed_tools: vec![],
                    instructions_granted: true,
                },
            )
            .await
            .unwrap();
        assert!(
            instruction_text(&store.database, p.user_id(), &granted.reference)
                .await
                .is_err(),
            "A-B-A must not revive a captured grant"
        );
        let rolled = owner
            .rollback(
                &caller,
                RollbackExtension {
                    reference: reenabled.reference,
                    version_revision: 1,
                },
            )
            .await
            .unwrap();
        assert!(rolled.enabled);
        assert!(rolled.instructions_granted);
        assert!(
            instruction_text(&store.database, p.user_id(), &granted.reference)
                .await
                .is_err()
        );
        identity.revoke_session(&session.token).await.unwrap();
        let error = owner
            .configure(
                &caller,
                ConfigureExtension {
                    reference: rolled.reference,
                    policy_revision: rolled.policy_revision,
                    enabled: true,
                    allowed_tools: vec![],
                    instructions_granted: true,
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Failure>(),
            Some(Failure::Forbidden)
        ));
        let page = owner.list(p, None).await.unwrap();
        assert!(page.items[0].enabled);
        assert!(page.items[0].instructions_granted);
        crate::storage::db::queries::credentials::named::http_identity::fixture_admin_enabled(
            &store.database,
            p.user_id(),
            false,
        )
        .await;
        assert!(owner.list(p, None).await.is_err());
    }
    #[tokio::test]
    async fn revoked_session_cannot_install_an_extension() {
        let fixture = crate::storage::db::queries::extension_settings::fixture().await;
        let (_root, fresh) =
            crate::identity::caller::test_support::caller_for_database(&fixture.0, "owner").await;
        let resources = fresh.resources();
        let identity = resources.store.identity();
        let now = crate::storage::unix_timestamp().unwrap() as i64;
        let session = identity.issue_session("owner", now).await.unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
            .await
            .unwrap();
        identity.revoke_session(&session.token).await.unwrap();

        let owner = ExtensionSettings::new(fixture.0.clone());
        let result = owner
            .install(
                &caller,
                InstallExtension {
                    expected_revision: None,
                    bundle: ExtensionBundle::Instructions {
                        id: "rules".into(),
                        name: "Rules".into(),
                        version: "1".into(),
                        text: "Fixture".into(),
                    },
                },
            )
            .await;
        assert!(
            matches!(result, Err(error) if matches!(error.downcast_ref::<Failure>(), Some(Failure::Forbidden)))
        );
        assert!(owner
            .list(fresh.principal(), None)
            .await
            .unwrap()
            .items
            .is_empty());
    }

    #[tokio::test]
    async fn omitted_wasm_abi_installs_with_the_supported_default() {
        let fixture = crate::storage::db::queries::extension_settings::fixture().await;
        let bytes = wat::parse_str(
            r#"(module (memory (export "memory") 1)
            (func (export "kanto_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "kanto_free") (param i32 i32)))"#,
        )
        .unwrap();
        let manifest = serde_json::from_value(serde_json::json!({
            "id": "default-abi", "name": "Default ABI", "version": "1",
            "wasm": [{"id": "main", "path": "main.wasm"}]
        }))
        .unwrap();
        let bundle = ExtensionBundle::Wasm {
            manifest,
            modules: vec![ModuleBytes {
                id: "main".into(),
                bytes,
            }],
        };
        let ExtensionBundle::Wasm { manifest, .. } = &bundle else {
            unreachable!()
        };
        assert_eq!(manifest.wasm[0].abi, "kanto:json-v0");
        let (_root, caller) =
            crate::identity::caller::test_support::caller_for_database(&fixture.0, "owner").await;
        ExtensionSettings::new(fixture.0.clone())
            .install(
                &caller,
                InstallExtension {
                    expected_revision: None,
                    bundle,
                },
            )
            .await
            .unwrap();
    }

    #[test]
    fn instruction_bytes_are_not_trimmed_and_oversize_is_rejected() {
        let mut b = ExtensionBundle::Instructions {
            id: "rules".into(),
            name: "Rules".into(),
            version: "1".into(),
            text: "\r\n字\n".into(),
        };
        validate_bundle(&b).unwrap();
        if let ExtensionBundle::Instructions { text, .. } = &mut b {
            *text = "x".repeat(1024 * 1024 + 1);
        }
        assert!(validate_bundle(&b).is_err());
    }
    #[test]
    fn rejects_oversized_description_and_unsupported_capabilities() {
        use kanto_contracts::extensions::*;
        let bytes = wat::parse_str(
            r#"(module (memory (export "memory") 1)
            (func (export "kanto_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "kanto_free") (param i32 i32))
            (func (export "echo") (param i32 i32) (result i64) i64.const 0))"#,
        )
        .unwrap();
        let mut bundle = ExtensionBundle::Wasm {
            manifest: ExtensionManifest {
                id: "with-skills".into(),
                name: "With skills".into(),
                version: "1".into(),
                description: Some("x".repeat(MAX_DESCRIPTION_BYTES)),
                author: None,
                capabilities: ExtensionCapabilities::default(),
                wasm: vec![WasmModule {
                    id: "main".into(),
                    path: "main.wasm".into(),
                    abi: "kanto:json-v0".into(),
                    permissions: Default::default(),
                }],
                contributes: Default::default(),
            },
            modules: vec![ModuleBytes {
                id: "main".into(),
                bytes,
            }],
        };
        let Err(error) = validate_bundle(&bundle) else {
            panic!("oversized description was accepted");
        };
        assert_eq!(
            error.to_string(),
            "Extension description exceeds the discovery limit."
        );
        if let ExtensionBundle::Wasm { manifest, .. } = &mut bundle {
            manifest.description = Some("Short description".into());
        }
        validate_bundle(&bundle).unwrap();
        if let ExtensionBundle::Wasm { manifest, .. } = &mut bundle {
            manifest.capabilities.skills = true;
        }
        assert!(validate_bundle(&bundle).is_err());
        if let ExtensionBundle::Wasm { manifest, .. } = &mut bundle {
            manifest.capabilities.skills = false;
            manifest.capabilities.tools.push("echo".into());
        }
        assert!(validate_bundle(&bundle).is_err());
    }

    #[test]
    fn extension_ids_cannot_contain_the_policy_key_separator() {
        let bundle = ExtensionBundle::Instructions {
            id: "a:b".into(),
            name: "Rules".into(),
            version: "1".into(),
            text: "rules".into(),
        };
        assert_eq!(
            validate_bundle(&bundle).unwrap_err().to_string(),
            "Invalid extension ID."
        );
    }
}
