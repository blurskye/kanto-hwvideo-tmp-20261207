//! Skills panel and agent-file requests. The daemon owns every rule; this only
//! calls it and checks the shape of what comes back.
use crate::connection::ClientError;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{Deadline, MAX_RESPONSE};
use kanto_contracts::skills::*;
use std::future::Future;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use std::time::Duration;

/// A git source may take up to the backend's 120-second clone limit.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
const SOURCE_DEADLINE: Duration = Duration::from_secs(150);

pub trait SkillsConnection {
    fn list_skills(
        &self,
        request: SkillListingRequest,
    ) -> impl Future<Output = Result<SkillListingPage, ClientError>>;
    fn preview_skills(
        &self,
        source: SkillSource,
    ) -> impl Future<Output = Result<Vec<SkillPreview>, ClientError>>;
    fn install_skill(&self, request: InstallSkill)
        -> impl Future<Output = Result<(), ClientError>>;
    fn update_skill(&self, target: SkillTarget) -> impl Future<Output = Result<(), ClientError>>;
    fn remove_skill(&self, target: SkillTarget) -> impl Future<Output = Result<(), ClientError>>;
    fn transfer_skill(
        &self,
        request: TransferSkill,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn set_skill_enabled(
        &self,
        request: SetSkillEnabled,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn list_file_agents(
        &self,
        project_directory_id: Option<String>,
    ) -> impl Future<Output = Result<Vec<FileAgent>, ClientError>>;
}

/// Maximum number of skill copies retained by an eager listing.
pub const MAX_LISTED_SKILL_COPIES: usize = 10_000;

/// Collects a single personal or project listing before grouping copies by name.
pub async fn list_skill_views(
    connection: &impl SkillsConnection,
    scope: SkillListingScope,
) -> Result<Vec<SkillView>, ClientError> {
    const MAX_PAGES: usize = 256;
    let mut request = scope.first_page();
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..MAX_PAGES {
        let page = connection.list_skills(request.clone()).await?;
        if page.entries.len() > MAX_LISTED_SKILL_COPIES.saturating_sub(entries.len()) {
            return Err(ClientError::InvalidResponse);
        }
        entries.extend(page.entries);
        let Some(cursor) = page.next_cursor else {
            return Ok(SkillListingPage {
                entries,
                next_cursor: None,
            }
            .into_skill_views());
        };
        if cursor.is_empty() || !seen.insert(cursor.clone()) {
            return Err(ClientError::InvalidResponse);
        }
        request.cursor = Some(cursor);
    }
    Err(ClientError::InvalidResponse)
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> SkillsConnection for crate::service::ServiceConnection<T> {
    async fn list_skills(
        &self,
        request: SkillListingRequest,
    ) -> Result<SkillListingPage, ClientError> {
        let page: SkillListingPage = self
            .json(
                "/api/settings/skills/list",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.entries.len() > usize::from(request.limit)
            || page.next_cursor.as_ref().is_some_and(|cursor| {
                cursor.is_empty() || cursor.len() > 512 || request.cursor.as_ref() == Some(cursor)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn preview_skills(&self, source: SkillSource) -> Result<Vec<SkillPreview>, ClientError> {
        self.json_with(
            "/api/settings/skills/preview",
            serde_json::json!({"source":source}),
            Deadline::Unary(SOURCE_DEADLINE),
            MAX_RESPONSE,
        )
        .await
    }
    async fn install_skill(&self, request: InstallSkill) -> Result<(), ClientError> {
        self.json_with(
            "/api/settings/skills/install",
            serde_json::json!({"request":request}),
            Deadline::Unary(SOURCE_DEADLINE),
            MAX_RESPONSE,
        )
        .await
    }
    async fn update_skill(&self, target: SkillTarget) -> Result<(), ClientError> {
        self.json_with(
            "/api/settings/skills/update",
            serde_json::json!({"target":target}),
            Deadline::Unary(SOURCE_DEADLINE),
            MAX_RESPONSE,
        )
        .await
    }
    async fn remove_skill(&self, target: SkillTarget) -> Result<(), ClientError> {
        self.json(
            "/api/settings/skills/remove",
            serde_json::json!({"target":target}),
        )
        .await
    }
    async fn transfer_skill(&self, request: TransferSkill) -> Result<(), ClientError> {
        self.json(
            "/api/settings/skills/transfer",
            serde_json::json!({"request":request}),
        )
        .await
    }
    async fn set_skill_enabled(&self, request: SetSkillEnabled) -> Result<(), ClientError> {
        self.json(
            "/api/settings/skills/enable",
            serde_json::json!({"request":request}),
        )
        .await
    }
    async fn list_file_agents(
        &self,
        project_directory_id: Option<String>,
    ) -> Result<Vec<FileAgent>, ClientError> {
        self.json(
            "/api/settings/agents/files",
            serde_json::json!({"project_directory_id":project_directory_id}),
        )
        .await
    }
}
