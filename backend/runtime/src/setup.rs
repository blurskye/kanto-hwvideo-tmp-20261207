//! Setup observes stored metadata and only writes preferences and completion.
//! No setup function creates a chat, submits a run, or invokes inference.
use crate::{
    configuration::service as configuration,
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    storage::db::{queries, Transaction},
};
use kanto_contracts::{
    conversations::sessions::DefaultRuntimeSelection,
    events::{AppEvent, ChangeDomain},
    setup::{SetupDefaults, SetupOutcome, SetupState},
};

pub async fn status(caller: &AuthenticatedCaller) -> anyhow::Result<SetupState> {
    caller.verify().await?;
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    let (outcome, default_access) = queries::setup::read(database, principal.user_id()).await?;
    let (stored, claude_code) =
        queries::providers::setup_account_candidates(database, principal.user_id()).await?;
    let account_connected = stored
        || (claude_code
            && crate::providers::adapters::claude::claude_code::readiness()
                .await
                .is_ok());
    let has_project = !crate::projects::Projects::new(database.clone())
        .list(principal)
        .await?
        .is_empty();
    let default_model = configuration::load(database, principal)
        .await?
        .default_runtime
        .filter(has_model);
    Ok(SetupState {
        outcome,
        account_connected,
        machine_paired: caller.is_paired_device(),
        has_project,
        defaults_set: default_model.is_some() && default_access.is_some(),
        default_model,
        default_access,
        machine_name: configuration::machine_name(database).await,
        machine_os: std::env::consts::OS.to_owned(),
    })
}

pub async fn suggest_project_folders(
    caller: &AuthenticatedCaller,
) -> anyhow::Result<Vec<kanto_contracts::setup::SuggestedProjectFolder>> {
    caller.verify().await?;
    anyhow::ensure!(
        caller.principal().is_admin(),
        "Administrator access is required."
    );
    let registered = crate::projects::Projects::new(caller.resources().store.database.clone())
        .list(caller.principal())
        .await?
        .into_iter()
        .map(|project| project.path)
        .collect();
    let suggestions = tokio::task::spawn_blocking(move || {
        dirs::home_dir().map_or_else(Vec::new, |home| find_project_folders(&home, &registered))
    })
    .await?;
    caller.verify().await?;
    Ok(suggestions)
}

fn find_project_folders(
    home: &std::path::Path,
    registered: &std::collections::HashSet<String>,
) -> Vec<kanto_contracts::setup::SuggestedProjectFolder> {
    use kanto_contracts::setup::SuggestedProjectFolder;
    use std::{fs, time::UNIX_EPOCH};
    let mut folders = Vec::new();
    const ROOTS: &[&str] = &[
        "Code",
        "code",
        "Development",
        "dev",
        "Projects",
        "projects",
        "repos",
        "src",
        "notes",
    ];
    for root in std::iter::once(home.to_owned()).chain(ROOTS.iter().map(|name| home.join(name))) {
        if !fs::symlink_metadata(&root).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.take(128).flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || name.len() > 256
                || (root == home && ROOTS.contains(&name.as_str()))
            {
                continue;
            }
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            let git = fs::symlink_metadata(path.join(".git"))
                .is_ok_and(|meta| meta.is_dir() || meta.is_file());
            if root == home && !git {
                continue;
            }
            let Some(display) = path
                .to_str()
                .filter(|s| s.len() <= 4096 && !registered.contains(*s))
            else {
                continue;
            };
            let modified_at = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok());
            folders.push(SuggestedProjectFolder {
                name,
                path: display.to_owned(),
                git,
                modified_at,
            });
        }
    }
    folders.sort_unstable_by(|a, b| {
        b.git
            .cmp(&a.git)
            .then(b.modified_at.cmp(&a.modified_at))
            .then(a.path.cmp(&b.path))
    });
    folders.truncate(12);
    folders
}

fn has_model(model: &DefaultRuntimeSelection) -> bool {
    model.model_selection.is_some()
        || (!model.provider_id.trim().is_empty() && !model.model_id.trim().is_empty())
}

/// A reset is explicit and resets only the outcome, not anything already configured.
pub async fn set_outcome(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    outcome: Option<SetupOutcome>,
) -> anyhow::Result<()> {
    let database = &resources.store.database;
    let user = caller.principal().user_id();
    let _admission = caller
        .admit_for(database, user, &resources.credentials)
        .await?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    queries::setup::set_outcome(&mut tx, user, outcome).await?;
    publish(&mut tx, user);
    tx.commit().await
}

/// Use the normal configuration writer for the default model. The access choice
/// is a personal New chat preference, not a grant of execution authority.
pub async fn save_defaults(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    defaults: SetupDefaults,
) -> anyhow::Result<()> {
    anyhow::ensure!(has_model(&defaults.model), "Choose a model.");
    let database = &resources.store.database;
    let user = caller.principal().user_id();
    let _admission = caller
        .admit_for(database, user, &resources.credentials)
        .await?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let mut current = queries::configuration::load_configuration_in(&mut tx).await?;
    current.default_runtime = Some(defaults.model);
    configuration::stage_verified(&mut tx, caller, &mut current).await?;
    queries::setup::save_access(&mut tx, user, defaults.access).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await
}

fn publish(tx: &mut Transaction<'_>, user: &str) {
    tx.publish(
        user,
        AppEvent::DataChanged {
            domain: ChangeDomain::Configuration,
        },
    );
}

#[cfg(test)]
mod tests;
