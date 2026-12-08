//! Exposes the Skills panel: listing, previewing, installing, updating,
//! moving, copying, removing and switching skills, plus the agents loaded
//! from files. `kanto_runtime::skills::settings` owns the rules.
use dioxus::prelude::*;
use kanto_contracts::skills::*;
#[post("/api/settings/skills/list", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_skills(request: SkillListingRequest) -> Result<SkillListingPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .list_page(&principal, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/preview", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn preview_skills(source: SkillSource) -> Result<Vec<SkillPreview>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .preview(&principal, source)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = source;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/install", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn install_skill(request: InstallSkill) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .install(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/update", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn update_skill(target: SkillTarget) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.update(&caller, target).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = target;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/remove", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn remove_skill(target: SkillTarget) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner().await?.remove(&caller, target).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = target;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/transfer", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn transfer_skill(request: TransferSkill) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .transfer(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/skills/enable", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn set_skill_enabled(request: SetSkillEnabled) -> Result<(), ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .set_enabled(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = request;
        unreachable!("generated transport")
    }
}
#[post("/api/settings/agents/files", principal: dioxus::server::axum::Extension<kanto_runtime::identity::Principal>)]
pub async fn list_file_agents(
    project_directory_id: Option<String>,
) -> Result<Vec<FileAgent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        owner()
            .await?
            .file_agents(&principal, project_directory_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    {
        let _ = project_directory_id;
        unreachable!("generated transport")
    }
}
#[cfg(feature = "server")]
async fn owner() -> Result<kanto_runtime::skills::settings::SkillSettings, ServerFnError> {
    let store = crate::resources::store().await.map_err(error)?;
    let data_dir = crate::resources::data_dir().map_err(error)?;
    Ok(kanto_runtime::skills::settings::SkillSettings::new(
        store.database.clone(),
        data_dir,
    ))
}
#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    ServerFnError::ServerError {
        code: 400,
        message: error.to_string(),
        details: None,
    }
}
