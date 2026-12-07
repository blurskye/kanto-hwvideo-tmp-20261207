//! Sender-scope policy. Owner admin status is one prerequisite, NOT delegated
//! authority. Current exact grant/epochs/session/binding intersect every effect.
use crate::{
    identity::{
        connector_delegation::{ConnectorRestrictions, DelegatedAuthority, GrantSession},
        Principal,
    },
    integrations::communication::{self, BindingCapture},
    storage::db::{
        queries::{
            connectors::{self as connectors, delegation as grants},
            runs::connector_admission as admissions,
        },
        Database, Transaction,
    },
};
use kanto_contracts::{
    connectors::{ConnectorAction, ConnectorRevision, ExternalDestination},
    providers::wire::ToolCall,
};

#[derive(Debug)]
pub struct GrantRefused;
impl std::fmt::Display for GrantRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connector delegation session, Bot, project or exact account grant is unavailable. No permission was saved.")
    }
}
impl std::error::Error for GrantRefused {}

fn grant_id(
    connection: &str,
    destination: &ExternalDestination,
    sender_id: &str,
) -> anyhow::Result<String> {
    Ok(format!(
        "grant_{}",
        communication::event_digest(&serde_json::to_vec(&(connection, destination, sender_id))?)
    ))
}

/// Explicit consequential save after verified session establishment. Grant
/// editors never send a principal/granting-session assertion as public intent.
pub async fn save(
    database: &Database,
    principal: &Principal,
    session: &GrantSession,
    connection: ConnectorRevision,
    expected_grant_revision: Option<i64>,
    restrictions: ConnectorRestrictions,
    confirmed: bool,
) -> anyhow::Result<(String, i64)> {
    session.require_runtime(database)?;
    anyhow::ensure!(confirmed && principal.is_admin() && principal.user_id() == session.owner_id, "Connector sender delegation requires explicit confirmation and a verified administrator session.");
    restrictions.validate()?;
    let mut tx = database.write_transaction().await?;
    session
        .require_current(&mut tx, communication::now()?)
        .await?;
    let record = connectors::get(&mut tx, principal.user_id(), &connection.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
    anyhow::ensure!(
        record.definition.revision == connection.expected_revision
            && record.status != kanto_contracts::connectors::ConnectorStatus::Retired,
        "Connector changed; delegation was not saved."
    );
    communication::validate_destination(
        record.definition.draft.service,
        &restrictions.destination,
    )?;
    anyhow::ensure!(
        record
            .definition
            .draft
            .access
            .sender_ids
            .contains(&restrictions.sender_id)
            && communication::permits(
                &record.definition.draft.access,
                &restrictions.destination,
                ConnectorAction::ReceiveText
            ),
        "Connector sender/destination is outside the saved platform access policy."
    );
    let epochs = grants::current_epochs(
        &mut tx,
        principal.user_id(),
        &record.definition.draft.bot_id,
        &session.token_hash,
        &restrictions,
        communication::now()?,
    )
    .await?
    .ok_or(GrantRefused)?;
    let id = grant_id(
        &connection.id,
        &restrictions.destination,
        &restrictions.sender_id,
    )?;
    let revision = grants::save_grant(
        &mut tx,
        &id,
        principal.user_id(),
        &connection.id,
        connection.expected_revision,
        &record.definition.draft.bot_id,
        expected_grant_revision,
        &restrictions,
        &session.token_hash,
        &epochs,
    )
    .await?;
    connectors::audit(
        &mut tx,
        &connection.id,
        "sender_grant_saved",
        communication::now()?,
        "Explicit sender-scoped Kanto grant saved; no work or external message started.",
        None,
    )
    .await?;
    tx.commit().await?;
    Ok((id, revision))
}
pub async fn revoke(
    database: &Database,
    principal: &Principal,
    session: &GrantSession,
    id: &str,
    expected: i64,
) -> anyhow::Result<()> {
    session.require_runtime(database)?;
    anyhow::ensure!(
        principal.is_admin() && principal.user_id() == session.owner_id,
        "Connector delegation revoke requires a verified administrator session."
    );
    let mut tx = database.write_transaction().await?;
    let grant = grants::grant(&mut tx, id)
        .await?
        .filter(|grant| grant.principal_id == principal.user_id())
        .ok_or_else(|| anyhow::anyhow!("Connector sender grant is unavailable."))?;
    // Use the current verified session for administrative revoke, not the old
    // grant's expired/revoked session; safe stopping must remain possible.
    session
        .require_current(&mut tx, communication::now()?)
        .await?;
    grants::revoke(&mut tx, principal.user_id(), id, expected).await?;
    connectors::audit(
        &mut tx,
        &grant.connection_id,
        "sender_grant_revoked",
        communication::now()?,
        "Sender grant revoked; later delegated effects are denied.",
        None,
    )
    .await?;
    tx.commit().await
}

/// Bounded safe configuration inspection; it never returns granting session
/// identity, hashes, provider credentials or admitted/protected execution.
pub async fn page(
    database: &Database,
    principal: &Principal,
    session: &GrantSession,
    connection: &str,
    after: Option<&str>,
    limit: u16,
) -> anyhow::Result<communication::SenderGrantPage> {
    session.require_runtime(database)?;
    anyhow::ensure!(principal.is_admin() && principal.user_id() == session.owner_id && (1..=100).contains(&limit), "Connector grant inspection requires a current verified administrator session and bounded page.");
    communication::validate_id(connection)?;
    if let Some(after) = after {
        communication::validate_id(after)?;
    }
    let mut tx = database.transaction().await?;
    session
        .require_current(&mut tx, communication::now()?)
        .await?;
    let record = connectors::get(&mut tx, principal.user_id(), connection)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
    let rows = grants::page(
        &mut tx,
        principal.user_id(),
        connection,
        after.unwrap_or(""),
        limit,
    )
    .await?;
    let epochs = grants::page_epochs(
        &mut tx,
        principal.user_id(),
        connection,
        after.unwrap_or(""),
        limit,
        communication::now()?,
    )
    .await?;
    let has_more = rows.len() > usize::from(limit);
    let mut items = Vec::new();
    for grant in rows.into_iter().take(usize::from(limit)) {
        let requires_reconfirmation = record.definition.revision != grant.connection_revision
            || record.definition.draft.bot_id != grant.bot_id
            || epochs.get(&grant.id) != Some(&grant.epochs);
        let explanation = if !grant.enabled {
            "Permission revoked."
        } else if requires_reconfirmation {
            "Connection or permissions changed. Review and save again."
        } else {
            "Permission saved."
        };
        items.push(communication::SenderGrantView {
            id: grant.id,
            revision: grant.revision,
            enabled: grant.enabled,
            restrictions: grant.restrictions,
            requires_reconfirmation,
            explanation: explanation.into(),
        });
    }
    let next_after = items.last().map(|item| item.id.clone());
    tx.commit().await?;
    Ok(communication::SenderGrantPage {
        items,
        next_after,
        has_more,
    })
}

/// Resolve from DB, ignoring every caller-provided owner/chat/text assertion.
/// Only transport adapters can commit a verified event; its ledger is proof.
pub(crate) async fn capture(
    tx: &mut Transaction<'_>,
    event: &str,
) -> anyhow::Result<(DelegatedAuthority, String, BindingCapture)> {
    let row = grants::verified_event(tx, event)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Verified connector event is unavailable."))?;
    let input = communication::verified_input(event, &row)?;
    let record = connectors::capture_current(
        tx,
        &row.owner_id,
        &row.connection_id,
        row.connection_revision,
        row.binding_revision,
    )
    .await?;
    anyhow::ensure!(
        record.definition.draft.bot_id == input.bot_id
            && record
                .definition
                .draft
                .access
                .sender_ids
                .contains(&input.sender_id)
            && communication::permits(
                &record.definition.draft.access,
                &input.reply_binding.destination,
                ConnectorAction::ReceiveText
            ),
        "Connector sender/destination grant was revoked."
    );
    // The grant key is independent of the other requested restrictions.
    let key = grant_id(
        &row.connection_id,
        &input.reply_binding.destination,
        &input.sender_id,
    )?;
    let grant = grants::grant(tx,&key).await?.ok_or_else(|| anyhow::anyhow!("Explicit sender-scoped Kanto grant is missing. External senders cannot borrow administrator authority."))?;
    let authority = DelegatedAuthority {
        event_id: event.into(),
        grant_id: key,
        grant_revision: grant.revision,
        owner_id: row.owner_id,
        bot_id: input.bot_id,
        connection_id: row.connection_id,
        connection_revision: row.connection_revision,
        binding_revision: row.binding_revision,
        conversation_key: row.conversation_key,
        owner_epoch: grant.epochs.owner,
        bot_epoch: grant.epochs.bot,
        project_epoch: grant.epochs.project,
        account_epoch: grant.epochs.account,
        account_scope_epoch: grant.epochs.account_scope,
        session_epoch: grant.epochs.session,
        restrictions: grant.restrictions,
    };
    require_current(tx, &authority).await?;
    Ok((authority, input.text, input.reply_binding))
}

pub(crate) async fn require_current(
    tx: &mut Transaction<'_>,
    authority: &DelegatedAuthority,
) -> anyhow::Result<()> {
    anyhow::ensure!(current(tx,authority).await?, "Connector sender/session/Bot/project/account/binding grant changed or was revoked; retained authority cannot restore it.");
    authority.restrictions.validate()?;
    Ok(())
}

async fn current(tx: &mut Transaction<'_>, authority: &DelegatedAuthority) -> anyhow::Result<bool> {
    if admissions::required_hooks_apply(tx, authority).await? {
        return Ok(false);
    }
    let Some(grant) = grants::grant(tx, &authority.grant_id).await? else {
        return Ok(false);
    };
    let expected = grants::GrantEpochs {
        owner: authority.owner_epoch,
        bot: authority.bot_epoch,
        project: authority.project_epoch,
        account: authority.account_epoch,
        account_scope: authority.account_scope_epoch,
        session: authority.session_epoch,
    };
    if !grant.enabled
        || grant.revision != authority.grant_revision
        || grant.principal_id != authority.owner_id
        || grant.bot_id != authority.bot_id
        || grant.connection_id != authority.connection_id
        || grant.connection_revision != authority.connection_revision
        || grant.restrictions != authority.restrictions
        || grant.epochs != expected
    {
        return Ok(false);
    }
    if grants::current_epochs(
        tx,
        &authority.owner_id,
        &authority.bot_id,
        &grant.session_hash,
        &authority.restrictions,
        communication::now()?,
    )
    .await?
    .as_ref()
        != Some(&expected)
    {
        return Ok(false);
    }
    let Some(record) = connectors::get(tx, &authority.owner_id, &authority.connection_id).await?
    else {
        return Ok(false);
    };
    let binding = connectors::binding(tx, &authority.owner_id, &authority.bot_id).await?;
    Ok(record.active
        && record.definition.revision == authority.connection_revision
        && record.check_revision == Some(authority.connection_revision)
        && record.definition.draft.bot_id == authority.bot_id
        && binding.revision == authority.binding_revision
        && binding.connection_id.as_deref() == Some(authority.connection_id.as_str())
        && record
            .definition
            .draft
            .access
            .sender_ids
            .contains(&authority.restrictions.sender_id)
        && communication::permits(
            &record.definition.draft.access,
            &authority.restrictions.destination,
            ConnectorAction::ReceiveText,
        ))
}
pub(crate) fn matches_request(
    authority: &DelegatedAuthority,
    request: &crate::runs::context::AdmittedRunRequest,
) -> bool {
    request.execution_principal.as_deref() == Some(authority.owner_id.as_str())
        && request.bot_id.as_deref() == Some(authority.bot_id.as_str())
        && request.project_directory_id == authority.restrictions.project_directory_id
        && request.access_scope == Some(authority.restrictions.access_scope())
        && request.preferred_provider_id.as_deref()
            == Some(authority.restrictions.inference.provider_id.as_str())
        && request.preferred_account_id.as_deref()
            == Some(authority.restrictions.inference.account_id.as_str())
        && request.preferred_model_id.as_deref()
            == Some(authority.restrictions.inference.model_id.as_str())
        && request.attachment_ids.is_empty()
        && request.attachments.is_empty()
        && request.tool_accounts.is_empty()
        && request.selected_pool.is_none()
        && request.installed_tools.is_empty()
        && request.instruction_bundles.is_empty()
}

/// A connector run may use the `memory` tool only when the owner's captured
/// record layer is on. Its records stay in the sender's own thread.
pub(crate) fn permits_memory(request: &crate::runs::context::AdmittedRunRequest) -> bool {
    request.connector_delegation.is_some()
        && request
            .memory_settings
            .as_ref()
            .is_some_and(|memory| memory.settings.layers.agent)
}

pub(crate) fn require_tool(authority: &DelegatedAuthority, call: &ToolCall) -> anyhow::Result<()> {
    anyhow::ensure!(authority.restrictions.permits_tool(&call.name), "Connector sender grant denies this tool. Administrative, arbitrary command, extension, network, secret and private-history actions are unavailable.");
    Ok(())
}
/// The existing tool authorization signature has a chat but no run ID. Resolve
/// ONLY the sealed event's committed run, never latest-by-chat or caller input.
/// Actual dispatch must still call require_tool for its exact semantic action.
pub(crate) async fn authorize_context<'a>(
    database: &Database,
    request: &'a crate::runs::context::AdmittedRunRequest,
    chat: i64,
) -> anyhow::Result<&'a str> {
    let authority = request
        .connector_delegation
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Connector authority is missing."))?;
    anyhow::ensure!(
        chat > 0 && chat == request.chat_id,
        "Connector tool conversation differs from its admitted thread."
    );
    let mut tx = database.transaction().await?;
    let accepted = admissions::accepted(&mut tx, &authority.event_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Connector event has no accepted work."))?;
    tx.commit().await?;
    anyhow::ensure!(
        accepted.chat_id == chat,
        "Connector event cannot borrow another chat's history."
    );
    require_bound(database, request, &accepted.run_id).await?;
    Ok(&authority.owner_id)
}
/// Must run before ordinary admin tool logic; returns an owner ID ONLY for
/// descriptor-scoped executors, never a Principal and never all-tools access.
pub(crate) async fn require_bound(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<()> {
    let authority = request
        .connector_delegation
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Connector authority is missing."))?;
    let mut tx = database.transaction().await?;
    anyhow::ensure!(
        bound_current(&mut tx, run, request, authority, true).await?,
        "Connector delegated authority was revoked, stopped or expired; no new effect is authorized."
    );
    authority.restrictions.validate()?;
    tx.commit().await
}
pub(crate) async fn require_inference(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    provider: &str,
    account: &str,
    model: &str,
) -> anyhow::Result<()> {
    require_bound(database, request, run).await?;
    let exact = &request
        .connector_delegation
        .as_ref()
        .expect("checked authority")
        .restrictions
        .inference;
    anyhow::ensure!(exact.provider_id == provider && exact.account_id == account && exact.model_id == model, "Connector inference must retain its exact granted account/model. No default/pool/grant expansion occurred.");
    Ok(())
}
/// Recovery uses the same predicate without minting a login identity. Missing
/// live grants deny new effects; database failures remain errors, not success.
pub(crate) async fn current_authority_denial(
    database: &Database,
    run: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> anyhow::Result<Option<&'static str>> {
    let authority = request
        .connector_delegation
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Connector authority is missing."))?;
    let mut tx = database.transaction().await?;
    let valid = bound_current(&mut tx, run, request, authority, false).await?;
    tx.commit().await?;
    Ok((!valid).then_some("Connector delegated authority was revoked, stopped or expired; no new effect is authorized."))
}

async fn bound_current(
    tx: &mut Transaction<'_>,
    run: &str,
    request: &crate::runs::context::AdmittedRunRequest,
    authority: &DelegatedAuthority,
    require_active: bool,
) -> anyhow::Result<bool> {
    let Some(bound) = admissions::bound(tx, run).await? else {
        return Ok(false);
    };
    Ok(bound.authority == *authority
        && bound.chat_id == request.chat_id
        && bound.deadline > communication::now()?
        && !bound.stopped
        && (!require_active || bound.active)
        && matches_request(authority, request)
        && admissions::thread_current(tx, authority, request.chat_id).await?
        && current(tx, authority).await?)
}
