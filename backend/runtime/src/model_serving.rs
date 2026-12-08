//! Dedicated model-only authority; serving keys can never sign in or run tools.
use crate::{
    identity::caller::AuthenticatedCaller,
    providers::{inference, pools},
    resources::RuntimeResources,
    storage::db::{queries::model_serving as q, Transaction},
};
use kanto_contracts::{
    model_serving::*,
    providers::wire::{ChatMessage, ChatRequest, ChatResponse, ToolChoice},
};
use sha2::{Digest, Sha256};

fn now() -> anyhow::Result<i64> {
    Ok(i64::try_from(crate::storage::unix_timestamp()?)?)
}
fn digest(bearer: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bearer.as_bytes()))
}

fn valid_name(name: &str) -> bool {
    (1..=96).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub async fn view(caller: &AuthenticatedCaller) -> anyhow::Result<ModelServingView> {
    let owner = caller.principal().user_id();
    let mut tx = caller.resources().store.database.transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let settings = match q::settings(&mut tx).await? {
        Some((saved, settings)) if saved == owner => settings,
        Some(_) => anyhow::bail!("Model serving belongs to another administrator."),
        None => ModelServingSettings::default(),
    };
    let keys = q::keys(&mut tx, owner).await?;
    Ok(ModelServingView { settings, keys })
}

pub async fn save(
    caller: &AuthenticatedCaller,
    mut settings: ModelServingSettings,
) -> anyhow::Result<ModelServingSettings> {
    anyhow::ensure!(
        settings.revision >= 0 && settings.port >= 1024 && settings.models.len() <= 64,
        "Choose a valid port and at most 64 served models."
    );
    let owner = caller.principal().user_id();
    let database = &caller.resources().store.database;
    caller.verify().await?;
    anyhow::ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let mut names = std::collections::BTreeSet::new();
    for model in &settings.models {
        anyhow::ensure!(
            valid_name(&model.name) && names.insert(model.name.as_str()),
            "Model names must be unique identifiers."
        );
        pools::admit_selection(
            database,
            owner,
            model.selection.clone(),
            pools::EngineRouting::NativePerOperation,
        )
        .await?;
    }
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let current = q::settings(&mut tx).await?;
    anyhow::ensure!(
        current
            .as_ref()
            .map_or(settings.revision == 0, |(saved, value)| {
                saved == owner && value.revision == settings.revision
            }),
        "Model serving settings changed."
    );
    if settings.enabled && settings.lan {
        let now = now()?;
        anyhow::ensure!(
            q::keys(&mut tx, owner)
                .await?
                .iter()
                .any(|key| key.expires_at.is_none_or(|expiry| expiry > now)),
            "Create an active API key before enabling LAN."
        );
    }
    settings.revision = settings
        .revision
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Settings revision exhausted."))?;
    q::save(&mut tx, owner, &settings).await?;
    tx.commit().await?;
    Ok(settings)
}

pub async fn create_key(
    caller: &AuthenticatedCaller,
    mut request: CreateServingKey,
) -> anyhow::Result<CreatedServingKey> {
    let now = now()?;
    request.label = request.label.trim().to_owned();
    anyhow::ensure!(
        !request.label.is_empty()
            && request.label.len() <= 128
            && !request.label.chars().any(char::is_control)
            && request.expires_at.is_none_or(|expires| expires > now)
            && request.models.len() <= 64,
        "Invalid serving key settings."
    );
    request.models.sort_unstable();
    request.models.dedup();
    let owner = caller.principal().user_id();
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let settings = q::settings(&mut tx).await?;
    anyhow::ensure!(
        settings.as_ref().is_none_or(|(saved, _)| saved == owner),
        "Model serving belongs to another administrator."
    );
    anyhow::ensure!(
        request.models.iter().all(|name| settings
            .as_ref()
            .is_some_and(|(_, value)| value.models.iter().any(|model| &model.name == name))),
        "Choose an exact served model."
    );
    let id = format!("{:032x}", rand::random::<u128>());
    let bearer = format!(
        "kanto_{}_{:032x}{:032x}",
        &id[..8],
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let key = q::create_key(&mut tx, owner, id, &digest(&bearer), &request, now).await?;
    tx.commit().await?;
    Ok(CreatedServingKey { key, bearer })
}

pub async fn revoke_key(caller: &AuthenticatedCaller, id: &str) -> anyhow::Result<()> {
    let mut tx = caller
        .resources()
        .store
        .database
        .write_transaction()
        .await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    q::revoke(&mut tx, caller.principal().user_id(), id).await?;
    tx.commit().await
}

/// The listener owner reads only the enabled endpoint, never a credential.
pub async fn listen_address(
    resources: &RuntimeResources,
) -> anyhow::Result<Option<std::net::SocketAddr>> {
    let mut tx = resources.store.database.transaction().await?;
    let Some((owner, settings)) = q::settings(&mut tx).await? else {
        return Ok(None);
    };
    if !settings.enabled || !q::owner_enabled(&mut tx, &owner).await? {
        return Ok(None);
    }
    let ip = if settings.lan {
        std::net::Ipv4Addr::UNSPECIFIED
    } else {
        std::net::Ipv4Addr::LOCALHOST
    };
    Ok(Some((ip, settings.port).into()))
}

async fn authorized(
    tx: &mut Transaction<'_>,
    digest: &str,
) -> anyhow::Result<Option<(String, ModelServingSettings, ServingKeyView)>> {
    let Some((owner, settings)) = q::settings(tx).await? else {
        return Ok(None);
    };
    if !settings.enabled || !q::owner_enabled(tx, &owner).await? {
        return Ok(None);
    }
    Ok(q::key_for_digest(tx, &owner, digest, now()?)
        .await?
        .map(|key| (owner, settings, key)))
}

fn permits(key: &ServingKeyView, model: &str) -> bool {
    key.models.is_empty() || key.models.iter().any(|allowed| allowed == model)
}

pub async fn available(
    resources: &RuntimeResources,
    bearer: &str,
) -> anyhow::Result<Option<Vec<String>>> {
    let mut tx = resources.store.database.transaction().await?;
    Ok(authorized(&mut tx, &digest(bearer))
        .await?
        .map(|(_, settings, key)| {
            settings
                .models
                .into_iter()
                .filter(|model| permits(&key, &model.name))
                .map(|model| model.name)
                .collect()
        }))
}

/// Captured key authority is only for one serving model and settings revision.
#[derive(Clone)]
pub(crate) struct ServingGrant {
    resources: RuntimeResources,
    principal: String,
    digest: String,
    revision: i64,
    model: String,
    selection: kanto_contracts::providers::pools::ModelSelection,
}

impl ServingGrant {
    pub(crate) fn principal(&self) -> &str {
        &self.principal
    }
    pub(crate) fn runtime_matches(&self, resources: &RuntimeResources) -> bool {
        self.resources
            .store
            .database
            .same_instance(&resources.store.database)
            && std::sync::Arc::ptr_eq(
                &self.resources.handles.lifecycle,
                &resources.handles.lifecycle,
            )
    }
    pub(crate) async fn verify(&self) -> anyhow::Result<()> {
        let mut tx = self.resources.store.database.transaction().await?;
        self.verify_in(&mut tx).await
    }
    pub(crate) async fn verify_in(&self, tx: &mut Transaction<'_>) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.resources.handles.lifecycle.is_stopping(),
            "Runtime stopped."
        );
        let (owner, settings, key) = authorized(tx, &self.digest)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Serving authority ended."))?;
        anyhow::ensure!(
            owner == self.principal
                && settings.revision == self.revision
                && permits(&key, &self.model)
                && settings
                    .models
                    .iter()
                    .any(|m| m.name == self.model && m.selection == self.selection),
            "Serving authorization changed."
        );
        Ok(())
    }
}

/// Accept only bounded text messages. The wire cannot request local effects or
/// pick an alternate account, provider, credential or protected continuation.
pub async fn complete(
    resources: &RuntimeResources,
    bearer: &str,
    name: &str,
    messages: Vec<ChatMessage>,
) -> anyhow::Result<Option<ChatResponse>> {
    let digest = digest(bearer);
    let mut tx = resources.store.database.transaction().await?;
    let Some((principal, settings, key)) = authorized(&mut tx, &digest).await? else {
        return Ok(None);
    };
    let model = settings
        .models
        .into_iter()
        .find(|m| m.name == name && permits(&key, name))
        .ok_or_else(|| anyhow::anyhow!("Model is not served to this key."))?;
    tx.commit().await?;
    let accepted = pools::admit_selection(
        &resources.store.database,
        &principal,
        model.selection.clone(),
        pools::EngineRouting::NativePerOperation,
    )
    .await?;
    let route = pools::admission_route(&resources.store.database, &accepted).await?;
    let grant = ServingGrant {
        resources: resources.clone(),
        principal,
        digest,
        revision: settings.revision,
        model: model.name,
        selection: model.selection,
    };
    let request = ChatRequest {
        provider_id: route.provider_id,
        account_id: Some(route.account_id),
        model_id: route.model_id,
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        api_key: String::new(),
        messages,
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: ToolChoice::Auto,
    };
    let bounds = inference::admission::IntentBounds::new(&uuid::Uuid::new_v4().to_string(), 120)?;
    let response = inference::direct::send_served_chat(resources, grant, bounds, request).await?;
    q::used(&resources.store.database, &key.id, now()?).await?;
    Ok(Some(response))
}
