//! Browser operations for one verified owner. The owner comes from the caller's
//! verified identity. An agent's rights come from the owner's saved grant, which is read
//! on every agent call and again by the session before each effect. People use the same
//! session as the agent, and their input requires that they hold input. Downloads are
//! records of the owner's profile, so they can be listed, saved and discarded while the
//! browser is closed.
use super::{
    downloads::{self, Saver, Target},
    sessions::{permits, Actor, Outcome, Person, Subscription, UploadSource},
};
use crate::{
    attachments::service as attachments,
    identity::caller::AuthenticatedCaller,
    identity::Principal,
    projects::effect::LiveAuthority,
    resources::{OwnedWork, RuntimeHandles, RuntimeResources},
    runs::context::AdmittedRunRequest,
    storage::db::{
        queries::{browser as grants, conversations as chats},
        Database,
    },
};
use kanto_contracts::{
    attachments::{Attachment, UploadStart},
    browser::*,
};
use std::{fs::File, path::Path, sync::Arc};

async fn prepare_profiles(database: &Database, owner: &str) -> BrowserResult<()> {
    grants::initialize_profiles(database, owner)
        .await
        .map_err(|_| storage_failed())
}

pub(crate) async fn require_profile(
    database: &Database,
    owner: &str,
    id: &str,
) -> BrowserResult<()> {
    if !grants::live_profile(database, owner, id)
        .await
        .map_err(|_| storage_failed())?
    {
        return Err(BrowserError::InvalidRequest);
    }
    Ok(())
}

pub async fn browser_profiles(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    principal: &Principal,
    authority: LiveAuthority,
) -> BrowserResult<BrowserProfiles> {
    let owner = principal.user_id();
    check_settings_caller(principal, &authority).await?;
    // Retry already-approved cleanup if an earlier deletion could not finish.
    let deleting = grants::deleting_profiles_for_owner(database, owner)
        .await
        .map_err(|_| storage_failed())?;
    if !deleting.is_empty() {
        let _opening = handles.browsers.opening.lock().await;
        for (id, has_unsaved_downloads) in deleting {
            if let Err(error) = handles.browsers.stop_deleted_profile(owner, &id).await {
                tracing::warn!(%error, "Browser profile could not be stopped for deletion.");
                continue;
            }
            if let Err(error) =
                finish_delete(database, data_dir, owner, &id, has_unsaved_downloads).await
            {
                tracing::warn!(%error, "Browser profile cleanup could not finish.");
            } else {
                handles.browsers.forget_deleted_profile(owner, &id);
            }
        }
        check_settings_caller(principal, &authority).await?;
    }
    prepare_profiles(database, owner).await?;
    let mut tx = database.transaction().await.map_err(|_| storage_failed())?;
    if !grants::enabled_owner(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?
    {
        return Err(BrowserError::Unauthorized);
    }
    let roster = grants::profiles_in(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?;
    Ok(with_profile_paths(roster, data_dir, owner))
}

fn with_profile_paths(
    mut roster: BrowserProfiles,
    data_dir: &Path,
    owner: &str,
) -> BrowserProfiles {
    for profile in &mut roster.profiles {
        if valid_profile(&profile.id) {
            profile.folder_path = super::profiles::dirs(data_dir, owner, &profile.id)
                .profile
                .to_str()
                .filter(|path| path.len() <= 4096)
                .map(str::to_owned);
        }
    }
    roster
}

pub(super) async fn check_settings_caller(
    principal: &Principal,
    authority: &LiveAuthority,
) -> BrowserResult<()> {
    if !principal.is_admin() || authority().await.is_err() {
        return Err(BrowserError::Unauthorized);
    }
    Ok(())
}

pub async fn change_browser_profiles(
    caller: AuthenticatedCaller,
    request: ChangeBrowserProfiles,
) -> BrowserResult<BrowserProfiles> {
    let admit_by = tokio::time::Instant::now() + BROWSER_PROFILE_ADMISSION;
    if matches!(&request.change, BrowserProfileChange::Delete { .. }) {
        let lifecycle = caller.resources().handles.lifecycle.clone();
        let task = lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                change_profiles(&caller, request, admit_by).await
            })
            .ok_or(BrowserError::Unauthorized)?;
        return task.await.map_err(|_| storage_failed())?;
    }
    change_profiles(&caller, request, admit_by).await
}

/// Clear only the signed-in owner's managed browser history. Stopping the
/// browser first prevents it from rewriting the files from memory.
pub async fn clear_browsing_data(
    caller: AuthenticatedCaller,
) -> BrowserResult<ClearedBrowsingData> {
    let lifecycle = caller.resources().handles.lifecycle.clone();
    lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let resources = caller.resources();
            let database = &resources.store.database;
            let browsers = &resources.handles.browsers;
            let owner = caller.principal().user_id();
            let _opening = browsers.lock_opening().await?;
            if !caller.principal().is_admin() || caller.verify().await.is_err() {
                return Err(BrowserError::Unauthorized);
            }
            prepare_profiles(database, owner).await?;
            let profiles = {
                let mut tx = database.transaction().await.map_err(|_| storage_failed())?;
                grants::profiles_in(&mut tx, owner)
                    .await
                    .map_err(|_| storage_failed())?
                    .profiles
            };
            if profiles.iter().any(|profile| !valid_profile(&profile.id)) {
                return Err(storage_failed());
            }
            for profile in &profiles {
                caller
                    .verify()
                    .await
                    .map_err(|_| BrowserError::Unauthorized)?;
                browsers.stop_deleted_profile(owner, &profile.id).await?;
                browsers.forget_deleted_profile(owner, &profile.id);
                caller
                    .verify()
                    .await
                    .map_err(|_| BrowserError::Unauthorized)?;
                let dirs = super::profiles::dirs(&resources.data_dir, owner, &profile.id);
                tokio::task::spawn_blocking(move || super::profiles::clear_browsing_data(&dirs))
                    .await
                    .map_err(|_| storage_failed())?
                    .map_err(|_| storage_failed())?;
            }
            Ok(ClearedBrowsingData {
                profiles: profiles.len() as u32,
            })
        })
        .ok_or(BrowserError::Unauthorized)?
        .await
        .map_err(|_| storage_failed())?
}

async fn change_profiles(
    caller: &AuthenticatedCaller,
    request: ChangeBrowserProfiles,
    admit_by: tokio::time::Instant,
) -> BrowserResult<BrowserProfiles> {
    let resources = caller.resources();
    let database = &resources.store.database;
    let handles = &resources.handles;
    let data_dir = &resources.data_dir;
    let owner = caller.principal().user_id();
    let (_opening, mut tx) = tokio::time::timeout_at(admit_by, async {
        let opening = handles.browsers.lock_opening().await?;
        let mut tx = database
            .write_transaction()
            .await
            .map_err(|_| storage_failed())?;
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| BrowserError::Unauthorized)?;
        Ok::<_, BrowserError>((opening, tx))
    })
    .await
    .map_err(|_| BrowserError::Busy)??;
    if !grants::enabled_owner(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?
    {
        return Err(BrowserError::Unauthorized);
    }
    grants::initialize_profiles_in(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?;
    let mut roster = grants::profiles_in(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?;
    if roster.revision != request.expected_revision {
        return Err(BrowserError::Busy);
    }
    let contains = |id: &str| roster.profiles.iter().any(|profile| profile.id == id);
    let mut deleting = None;
    match request.change {
        BrowserProfileChange::Create { name } => {
            let id = format!("p{:030x}", rand::random::<u128>() & ((1u128 << 120) - 1));
            if roster.profiles.len() >= 64
                || !grants::edit_profile(
                    &mut tx,
                    owner,
                    &id,
                    BrowserProfileName::parse(&name)?.as_str(),
                    true,
                )
                .await
                .map_err(|_| storage_failed())?
            {
                return Err(BrowserError::InvalidRequest);
            }
        }
        BrowserProfileChange::Rename { id, name } if contains(&id) => {
            if !grants::edit_profile(
                &mut tx,
                owner,
                &id,
                BrowserProfileName::parse(&name)?.as_str(),
                false,
            )
            .await
            .map_err(|_| storage_failed())?
            {
                return Err(BrowserError::InvalidRequest);
            }
        }
        BrowserProfileChange::SetDefault { id } if contains(&id) => roster.default_profile = id,
        BrowserProfileChange::SetAgent { id } if id.as_deref().is_none_or(contains) => {
            roster.agent_profile = id
        }
        BrowserProfileChange::Delete { id } if contains(&id) && roster.profiles.len() > 1 => {
            if roster.default_profile == id {
                roster.default_profile = roster
                    .profiles
                    .iter()
                    .find(|profile| profile.id != id)
                    .unwrap()
                    .id
                    .clone();
            }
            if roster.agent_profile.as_deref() == Some(id.as_str()) {
                roster.agent_profile = None;
            }
            if !grants::mark_profile_deleting(&mut tx, owner, &id)
                .await
                .map_err(|_| storage_failed())?
            {
                return Err(failed(
                    "Save or discard this profile's downloads before deleting it.",
                ));
            }
            deleting = Some(id);
        }
        _ => return Err(BrowserError::InvalidRequest),
    }
    grants::save_choices(&mut tx, owner, &roster)
        .await
        .map_err(|_| storage_failed())?;
    let saved = grants::profiles_in(&mut tx, owner)
        .await
        .map_err(|_| storage_failed())?;
    // Do not start a commit unless the client still has time for SQLite's busy wait.
    if tokio::time::Instant::now() >= admit_by {
        return Err(BrowserError::Busy);
    }
    tx.commit().await.map_err(|_| storage_failed())?;
    if let Some(id) = deleting {
        // A deleted profile cannot reopen. Its tombstone lets startup finish
        // cleanup if the browser is still stopping or the runtime shuts down.
        let browsers = handles.browsers.clone();
        let owner = owner.to_owned();
        let database = database.clone();
        let data_dir = data_dir.to_owned();
        let _ = handles
            .lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                let cleanup = async {
                    let _opening = browsers.lock_opening().await?;
                    browsers.stop_deleted_profile(&owner, &id).await?;
                    finish_delete(&database, &data_dir, &owner, &id, false)
                        .await
                        .map_err(|_| storage_failed())?;
                    browsers.forget_deleted_profile(&owner, &id);
                    Ok::<(), BrowserError>(())
                };
                if let Err(error) = cleanup.await {
                    tracing::warn!(%error, "Browser profile cleanup deferred until restart");
                }
            });
    }
    Ok(with_profile_paths(
        saved,
        &caller.resources().data_dir,
        owner,
    ))
}

async fn finish_delete(
    database: &Database,
    data_dir: &Path,
    owner: &str,
    id: &str,
    has_unsaved_downloads: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        valid_profile(id) && id != DEFAULT_PROFILE,
        "Invalid profile directory."
    );
    let dirs = super::profiles::dirs(data_dir, owner, id);
    super::profiles::erase_directory(&dirs.profile)?;
    super::profiles::erase_directory(&dirs.home)?;
    if !has_unsaved_downloads {
        super::profiles::erase_directory(&dirs.downloads)?;
        grants::finish_profile_delete(database, owner, id).await?;
    }
    Ok(())
}

pub(crate) async fn recover_profile_deletions(
    database: &Database,
    data_dir: &Path,
) -> anyhow::Result<()> {
    // Older versions could mark a profile for deletion with ready files.
    // Erase its browser data now, but let the owner save or discard the files.
    for (owner, id, has_unsaved_downloads) in grants::deleting_profiles(database).await? {
        finish_delete(database, data_dir, &owner, &id, has_unsaved_downloads).await?;
    }
    Ok(())
}

pub(super) async fn resolve_profile(
    database: &Database,
    owner: &str,
    explicit: Option<&str>,
    agent: bool,
) -> BrowserResult<String> {
    if let Some(id) = explicit {
        checked_profile(id)?;
    }
    prepare_profiles(database, owner).await?;
    let id = if let Some(id) = explicit {
        id.to_owned()
    } else {
        let mut tx = database.transaction().await.map_err(|_| storage_failed())?;
        let roster = grants::profiles_in(&mut tx, owner)
            .await
            .map_err(|_| storage_failed())?;
        let selected = if agent {
            roster
                .agent_profile
                .unwrap_or_else(|| DEFAULT_PROFILE.to_owned())
        } else {
            roster.default_profile
        };
        checked_profile(&selected)?;
        selected
    };
    require_profile(database, owner, &id).await?;
    Ok(id)
}

pub async fn open_human(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    explicit: Option<&str>,
) -> BrowserResult<BrowserSessionView> {
    if !caller.runtime_matches(resources) {
        return Err(BrowserError::Unauthorized);
    }
    let database = &resources.store.database;
    let owner = caller.principal().user_id();
    let id = resolve_profile(database, owner, explicit, false).await?;
    let caller = caller.clone();
    let authority: LiveAuthority = Arc::new(move || {
        let caller = caller.clone();
        Box::pin(async move { caller.verify().await })
    });
    resources
        .handles
        .browsers
        .open(
            database,
            &resources.handles.lifecycle,
            &resources.data_dir,
            owner,
            &id,
            authority,
        )
        .await
}

pub async fn view(
    database: &Database,
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
) -> BrowserResult<BrowserSessionView> {
    handles
        .browsers
        .profile_view(database, owner, checked_profile(profile)?)
        .await
}

/// Adds the requesting client's input permission to a browser view.
pub fn show_client_input(
    handles: &RuntimeHandles,
    owner: &str,
    client: &str,
    view: &mut BrowserSessionView,
) {
    view.holds_input = handles.browsers.holds_input(owner, client, view);
}

/// A person's action from one client. Input needs that client to hold the person's input.
/// Chooser uploads also carry the caller to the final attachment-scope check.
#[allow(clippy::too_many_arguments)]
pub async fn person_command(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    principal: &Principal,
    profile: &str,
    client: &str,
    authority: LiveAuthority,
    upload_caller: Option<AuthenticatedCaller>,
    lease: BrowserInputLease,
    command: BrowserCommand,
) -> BrowserResult<BrowserSessionView> {
    let profile = checked_profile(profile)?;
    command.validate()?;
    // Screenshots become attachments of an agent's run, so a person's view never takes one.
    if matches!(
        command,
        BrowserCommand::Screenshot | BrowserCommand::ReadSelection { .. }
    ) {
        return Err(BrowserError::InvalidRequest);
    }
    let mut person = Person::input(client.to_owned(), authority, lease);
    person.upload_caller = upload_caller;
    let sources = tokio::time::timeout_at(person.dispatch_by, async {
        let mut sources = Vec::new();
        if let BrowserCommand::ChooseFiles {
            project_directory_id,
            attachment_ids,
            ..
        } = &command
        {
            sources.reserve(attachment_ids.len());
            for id in attachment_ids {
                let (attachment, file) = attachments::scoped_upload_file(
                    database,
                    data_dir,
                    &handles.blobs,
                    principal,
                    project_directory_id,
                    id,
                )
                .await
                .map_err(|_| unavailable_file())?;
                sources.push(upload_source(attachment, file));
            }
        }
        Ok::<_, BrowserError>(sources)
    })
    .await
    .map_err(|_| BrowserError::Busy)??;
    let actor = Actor::Person(person);
    let outcome = handles
        .browsers
        .command(principal.user_id(), profile, actor, command, sources)
        .await?;
    Ok(outcome.view)
}

/// Reads only the current tab selection, without publishing it in a view or event.
pub async fn selection(
    handles: &RuntimeHandles,
    owner: &str,
    client: &str,
    authority: LiveAuthority,
    request: BrowserSelectionRequest,
) -> BrowserResult<Option<String>> {
    let actor = Actor::Person(Person::input(client.to_owned(), authority, request.lease));
    let outcome = handles
        .browsers
        .command(
            owner,
            checked_profile(&request.profile)?,
            actor,
            BrowserCommand::ReadSelection {
                session: request.session,
                tab: request.tab,
            },
            Vec::new(),
        )
        .await?;
    Ok(outcome.text)
}

/// Fit a watched browser without taking its keyboard or pointer control.
pub async fn resize(
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    client: &str,
    authority: LiveAuthority,
    command: BrowserCommand,
) -> BrowserResult<BrowserSessionView> {
    if !matches!(command, BrowserCommand::Resize { .. }) {
        return Err(BrowserError::InvalidRequest);
    }
    let actor = Actor::Person(Person::new(client.to_owned(), authority));
    Ok(handles
        .browsers
        .command(owner, checked_profile(profile)?, actor, command, Vec::new())
        .await?
        .view)
}

/// Takes input for `client`, or hands it back to the agent. The change is queued behind
/// any effect already dispatched, so the reply means the handoff has taken effect.
pub async fn control(
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    client: &str,
    authority: LiveAuthority,
    control: BrowserControl,
) -> BrowserResult<BrowserSessionView> {
    let person = Person::new(client.to_owned(), authority);
    handles
        .browsers
        .control(owner, checked_profile(profile)?, person, control)
        .await
}

/// Asks for a key picture for the live picture `client` watches, when its data channel
/// is not open. Only a viewing client may ask, at most every 250 ms.
pub async fn key_picture(
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    client: &str,
    authority: LiveAuthority,
) -> BrowserResult<BrowserSessionView> {
    let person = Person::new(client.to_owned(), authority);
    handles
        .browsers
        .key_picture(owner, checked_profile(profile)?, person)
        .await
}

pub async fn close(
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    authority: LiveAuthority,
) -> BrowserResult<BrowserSessionView> {
    handles
        .browsers
        .close(owner, checked_profile(profile)?, authority)
        .await
}

/// Records the owner's grant for the agent. Only the owner may call this.
pub async fn set_grant(
    caller: &AuthenticatedCaller,
    profile: &str,
    grant: BrowserGrant,
) -> BrowserResult<BrowserGrant> {
    if !caller.principal().is_admin() {
        return Err(BrowserError::Unauthorized);
    }
    let profile = checked_profile(profile)?;
    caller
        .verify()
        .await
        .map_err(|_| BrowserError::Unauthorized)?;
    let resources = caller.resources();
    prepare_profiles(&resources.store.database, caller.principal().user_id()).await?;
    resources
        .handles
        .browsers
        .set_agent_grant(caller, profile, grant)
        .await?;
    Ok(grant)
}

/// Answers `client`'s WebRTC input offer for a session it is watching. Its input over
/// the connection still needs the current input lease.
pub async fn video(
    handles: &RuntimeHandles,
    owner: &str,
    client: &str,
    authority: LiveAuthority,
    offer: &BrowserVideoRequest,
) -> BrowserResult<BrowserVideoAnswer> {
    checked_profile(&offer.profile)?;
    handles
        .browsers
        .video(owner, client, authority, offer)
        .await
}

/// A viewer's stream for `client`. Watching never takes input; when the client's last
/// stream closes, any input it holds is returned to the agent.
pub fn subscribe(
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    client: &str,
) -> BrowserResult<Subscription> {
    handles
        .browsers
        .subscribe(owner, checked_profile(profile)?, client)
}

/// Request human input in an existing tab without navigating or taking control.
pub(super) async fn agent_request_takeover(
    database: &Database,
    handles: &RuntimeHandles,
    owner: &str,
    run_id: &str,
    request: &AdmittedRunRequest,
    profile: &str,
    reason: String,
) -> BrowserResult<()> {
    if request.connector_delegation.is_some() || request.chat_id <= 0 {
        return Err(BrowserError::Unauthorized);
    }
    if let Some(authority) = crate::tools::dispatch::current_effect_authority() {
        authority().await.map_err(|_| BrowserError::Unauthorized)?;
    }
    super::sessions::agent_may_act(
        database,
        &handles.lifecycle,
        owner,
        profile,
        run_id,
        &BrowserCommand::Snapshot,
    )
    .await?;
    handles
        .browsers
        .request_takeover(owner, profile, database, request, reason)
}

/// An agent's action for one run under the owner's grant. Opens the owner's browser for
/// the profile when none is running, the same session a person would open. A file chooser
/// answer uses the attachments of the run's own project and root.
#[allow(clippy::too_many_arguments)]
pub async fn agent_command(
    database: &Database,
    handles: &RuntimeHandles,
    data_dir: &Path,
    owner: &str,
    run_id: &str,
    request: &AdmittedRunRequest,
    profile: &str,
    command: BrowserCommand,
) -> BrowserResult<Outcome> {
    let profile = checked_profile(profile)?;
    command.validate()?;
    let grant = stored_grant(database, owner, profile).await?;
    if !permits(grant, &command) {
        return Err(BrowserError::NoGrant);
    }
    if matches!(
        command,
        BrowserCommand::Screenshot | BrowserCommand::ChooseFiles { .. }
    ) {
        agent_principal(owner, request)?;
    }
    if matches!(command, BrowserCommand::Screenshot) && request.project_directory_id.is_none() {
        return Err(failed("A screenshot needs a project to be saved into."));
    }
    let sources = match &command {
        BrowserCommand::ChooseFiles { attachment_ids, .. } => {
            let mut sources = Vec::with_capacity(attachment_ids.len());
            for id in attachment_ids {
                let (attachment, file) = attachments::run_upload_file(
                    database,
                    data_dir,
                    &handles.blobs,
                    request,
                    run_id,
                    id,
                )
                .await
                .map_err(|_| unavailable_file())?;
                sources.push(upload_source(attachment, file));
            }
            sources
        }
        _ => Vec::new(),
    };
    let authority = crate::tools::dispatch::current_effect_authority();
    match handles.browsers.view(owner, profile) {
        Ok(_) => {}
        Err(BrowserError::NotRunning) => {
            let may_open: LiveAuthority = {
                let database = database.clone();
                let lifecycle = handles.lifecycle.clone();
                let owner = owner.to_owned();
                let profile = profile.to_owned();
                let run_id = run_id.to_owned();
                let command = command.clone();
                let authority = authority.clone();
                Arc::new(move || {
                    let database = database.clone();
                    let lifecycle = lifecycle.clone();
                    let owner = owner.clone();
                    let profile = profile.clone();
                    let run_id = run_id.clone();
                    let command = command.clone();
                    let authority = authority.clone();
                    Box::pin(async move {
                        if let Some(authority) = authority {
                            authority().await?;
                        }
                        super::sessions::agent_may_act(
                            &database, &lifecycle, &owner, &profile, &run_id, &command,
                        )
                        .await
                        .map_err(|error| anyhow::anyhow!("{error}"))
                    })
                })
            };
            handles
                .browsers
                .open(
                    database,
                    &handles.lifecycle,
                    data_dir,
                    owner,
                    profile,
                    may_open,
                )
                .await?;
        }
        Err(error) => return Err(error),
    }
    let screenshot_chat_project =
        if matches!(&command, BrowserCommand::Screenshot) && request.chat_id > 0 {
            chats::chat_project_id(database, request.chat_id)
                .await
                .map_err(|_| failed(SCREENSHOT_FAILED))?
        } else {
            None
        };
    let actor = Actor::Agent {
        run: run_id.to_owned(),
        authority: authority.clone(),
    };
    let mut outcome = handles
        .browsers
        .command(owner, profile, actor, command, sources)
        .await?;
    if let Some(path) = outcome.screenshot.take() {
        let attachment = store_screenshot(
            database,
            data_dir,
            handles,
            owner,
            profile,
            run_id,
            request,
            screenshot_chat_project,
            authority,
            &path,
        )
        .await?;
        outcome.text = Some(format!(
            "Saved a screenshot as attachment {} ({} bytes).",
            attachment.file.id, attachment.file.size
        ));
    }
    Ok(outcome)
}

/// Downloads for this profile, plus ready files from profiles no longer in the roster.
pub async fn list_downloads(
    database: &Database,
    owner: &str,
    profile: &str,
) -> BrowserResult<Vec<BrowserDownload>> {
    let profile = checked_profile(profile)?;
    require_profile(database, owner, profile).await?;
    downloads::list_for_owner(database, owner, profile).await
}

/// Saves one of the person's downloads as an attachment of the project and chat in the
/// request. `caller` is the person's original session or device, captured at ingress. The save
/// checks it before the copy and again inside the writer that records the attachment.
pub async fn save_download(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    principal: &Principal,
    caller: &AuthenticatedCaller,
    request: &BrowserDownloadSaveRequest,
) -> BrowserResult<Attachment> {
    let profile = checked_profile(&request.profile)?;
    checked_download_id(&request.id)?;
    let target = Target {
        project: checked_project(&request.project_directory_id)?,
        chat: checked_chat(request.chat_id)?,
        run: None,
    };
    downloads::save(
        database,
        data_dir,
        &handles.blobs,
        principal,
        profile,
        &request.id,
        target,
        Saver::Person(caller),
    )
    .await
}

/// Removes one of the person's unsaved downloads.
pub async fn discard_download(
    caller: &AuthenticatedCaller,
    profile: &str,
    id: &str,
) -> BrowserResult<()> {
    let profile = checked_profile(profile)?;
    checked_download_id(id)?;
    let resources = caller.resources();
    downloads::discard(
        &resources.store.database,
        &resources.data_dir,
        caller.principal().user_id(),
        profile,
        id,
        Some(caller),
    )
    .await
}

/// An agent lists the owner's downloads. Listing needs at least a read-only grant.
pub async fn agent_list_downloads(
    database: &Database,
    owner: &str,
    profile: &str,
) -> BrowserResult<Vec<BrowserDownload>> {
    let profile = checked_profile(profile)?;
    if !stored_grant(database, owner, profile)
        .await?
        .allows_observation()
    {
        return Err(BrowserError::NoGrant);
    }
    downloads::list(database, owner, profile).await
}

/// An agent saves a download into the project and chat of its run. The save is rechecked
/// against the run and the owner's full grant before the copy, after it and in its commit.
#[allow(clippy::too_many_arguments)]
pub async fn agent_save_download(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    owner: &str,
    run_id: &str,
    request: &AdmittedRunRequest,
    profile: &str,
    id: &str,
) -> BrowserResult<Attachment> {
    let profile = checked_profile(profile)?;
    checked_download_id(id)?;
    require_full_grant(database, owner, profile).await?;
    let principal = agent_principal(owner, request)?;
    let project = request
        .project_directory_id
        .as_deref()
        .ok_or_else(|| failed("This run has no project to save into."))?;
    let target = Target {
        project,
        chat: (request.chat_id > 0).then_some(request.chat_id),
        run: Some(run_id),
    };
    downloads::save(
        database,
        data_dir,
        &handles.blobs,
        &principal,
        profile,
        id,
        target,
        Saver::Agent {
            run: run_id,
            lifecycle: &handles.lifecycle,
            authority: crate::tools::dispatch::current_effect_authority(),
            policy_revision: request.tool_policy_revision.unwrap_or(0),
            grant_allows: BrowserGrant::allows_input,
        },
    )
    .await
}

/// An agent discards one of the owner's unsaved downloads. Discarding needs a full grant.
pub async fn agent_discard_download(
    database: &Database,
    data_dir: &Path,
    owner: &str,
    profile: &str,
    id: &str,
) -> BrowserResult<()> {
    let profile = checked_profile(profile)?;
    checked_download_id(id)?;
    require_full_grant(database, owner, profile).await?;
    downloads::discard(database, data_dir, owner, profile, id, None).await
}

/// Stages a screenshot before checking current permission and publishing its attachment.
#[allow(clippy::too_many_arguments)]
async fn store_screenshot(
    database: &Database,
    data_dir: &Path,
    handles: &RuntimeHandles,
    owner: &str,
    profile: &str,
    run_id: &str,
    request: &AdmittedRunRequest,
    chat_project: Option<i64>,
    authority: Option<LiveAuthority>,
    path: &Path,
) -> BrowserResult<Attachment> {
    let principal = agent_principal(owner, request)?;
    let project = request
        .project_directory_id
        .as_deref()
        .ok_or_else(|| failed(SCREENSHOT_FAILED))?;
    let target = Target {
        project,
        chat: (request.chat_id > 0).then_some(request.chat_id),
        run: Some(run_id),
    };
    let directory = path.parent().ok_or_else(|| failed(SCREENSHOT_FAILED))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| failed(SCREENSHOT_FAILED))?;
    let file = downloads::open_file_in(directory, name).map_err(|_| failed(SCREENSHOT_FAILED))?;
    let size = file
        .metadata()
        .map_err(|_| failed(SCREENSHOT_FAILED))?
        .len();
    let start = UploadStart {
        project_directory_id: project.into(),
        chat_id: target.chat,
        name: "screenshot.png".into(),
        content_type: "image/png".into(),
        size,
    };
    let prepared =
        attachments::prepare_file(database, data_dir, &handles.blobs, &principal, start, file)
            .await
            .map_err(|_| failed(SCREENSHOT_FAILED))?;
    let saver = Saver::Agent {
        run: run_id,
        lifecycle: &handles.lifecycle,
        authority,
        policy_revision: request.tool_policy_revision.unwrap_or(0),
        grant_allows: BrowserGrant::allows_observation,
    };
    saver.check(database, owner, profile).await?;
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| failed(SCREENSHOT_FAILED))?;
    saver.check_in(&mut tx, owner, profile).await?;
    downloads::check_target_in(&mut tx, owner, &target)
        .await
        .map_err(|_| failed(SCREENSHOT_FAILED))?;
    if let Some(chat) = target.chat {
        if !chats::chat_project_matches_in(&mut tx, chat, chat_project)
            .await
            .map_err(|_| failed(SCREENSHOT_FAILED))?
        {
            return Err(failed(SCREENSHOT_FAILED));
        }
    }
    attachments::insert_prepared_in(&mut tx, owner, &prepared, target.run)
        .await
        .map_err(|_| failed(SCREENSHOT_FAILED))?;
    tx.commit().await.map_err(|_| failed(SCREENSHOT_FAILED))?;
    Ok(prepared.attachment)
}

const SCREENSHOT_FAILED: &str = "The screenshot could not be saved.";

/// The principal an agent run's attachment operations act as. Connector senders have no
/// attachment authority here, so their runs neither publish nor receive files.
fn agent_principal(owner: &str, request: &AdmittedRunRequest) -> BrowserResult<Principal> {
    if request.connector_delegation.is_some() {
        return Err(failed(
            "Browser files are not available to connector senders.",
        ));
    }
    Ok(Principal::verified(owner.to_owned(), "admin".into()))
}

async fn require_full_grant(database: &Database, owner: &str, profile: &str) -> BrowserResult<()> {
    if stored_grant(database, owner, profile).await?.allows_input() {
        Ok(())
    } else {
        Err(BrowserError::NoGrant)
    }
}

fn upload_source(attachment: Attachment, file: Arc<File>) -> UploadSource {
    UploadSource {
        name: attachment.file.name,
        size: attachment.file.size,
        file,
    }
}

/// One refusal for every attachment a file chooser cannot receive. It never says which
/// project or run the attachment belongs to.
pub(super) fn unavailable_file() -> BrowserError {
    failed("An attached file is not available here.")
}

fn checked_project(project: &str) -> BrowserResult<&str> {
    if !project.is_empty() && project.len() <= 256 {
        Ok(project)
    } else {
        Err(BrowserError::InvalidRequest)
    }
}

fn checked_chat(chat: Option<i64>) -> BrowserResult<Option<i64>> {
    if chat.is_none_or(|chat| chat > 0) {
        Ok(chat)
    } else {
        Err(BrowserError::InvalidRequest)
    }
}

fn checked_download_id(id: &str) -> BrowserResult<()> {
    if valid_download_id(id) {
        Ok(())
    } else {
        Err(BrowserError::InvalidRequest)
    }
}

async fn stored_grant(
    database: &Database,
    owner: &str,
    profile: &str,
) -> BrowserResult<BrowserGrant> {
    require_profile(database, owner, profile).await?;
    grants::profile_grant(database, owner, profile)
        .await
        .map_err(|_| storage_failed())
}

pub(super) fn checked_profile(profile: &str) -> BrowserResult<&str> {
    if valid_profile(profile) {
        Ok(profile)
    } else {
        Err(BrowserError::InvalidRequest)
    }
}

fn failed(detail: &str) -> BrowserError {
    BrowserError::Failed {
        detail: detail.into(),
    }
}

pub(super) fn storage_failed() -> BrowserError {
    BrowserError::Failed {
        detail: "The browser grant could not be read or saved.".into(),
    }
}
