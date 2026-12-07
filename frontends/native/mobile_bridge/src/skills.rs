//! Skill copies and actions on the selected paired machine.

use crate::api::{
    PhoneSkillCopy, PhoneSkillListingScope, PhoneSkillPage, PhoneSkillScope, PhoneSkillTarget,
};
use crate::machines::{self, describe};
use kanto_client::{connection::ClientError, skills::SkillsConnection};
use kanto_contracts::skills::{
    SetSkillEnabled, SkillListingEntry, SkillListingRequest, SkillListingScope, SkillScope,
    SkillTarget, TransferSkill,
};
use kanto_frontend_shared::presentation::skills::skill_scope_label;

impl From<PhoneSkillScope> for SkillScope {
    fn from(scope: PhoneSkillScope) -> Self {
        match scope {
            PhoneSkillScope::Personal => Self::Personal,
            PhoneSkillScope::Project => Self::Project,
        }
    }
}

impl TryFrom<PhoneSkillTarget> for SkillTarget {
    type Error = ClientError;

    fn try_from(target: PhoneSkillTarget) -> Result<Self, Self::Error> {
        let scope = target.scope.into();
        match (scope, target.project_directory_id.as_deref()) {
            (SkillScope::Personal, None) => {}
            (SkillScope::Project, Some(id)) if !id.is_empty() => {}
            _ => return Err(ClientError::InvalidRequest),
        }
        Ok(Self {
            name: target.name,
            scope,
            project_directory_id: target.project_directory_id,
        })
    }
}

fn copy(entry: SkillListingEntry) -> PhoneSkillCopy {
    PhoneSkillCopy {
        target: PhoneSkillTarget {
            name: entry.target.name,
            scope: match entry.target.scope {
                SkillScope::Personal => PhoneSkillScope::Personal,
                SkillScope::Project => PhoneSkillScope::Project,
            },
            project_directory_id: entry.target.project_directory_id,
        },
        project_id: entry.project_id,
        path: entry.path,
        precedence: entry.precedence,
        description: entry.description,
        enabled: entry.enabled,
        updatable: entry.updatable,
        scope_label: skill_scope_label(entry.target.scope).to_owned(),
    }
}

pub(crate) async fn list(
    machine_id: String,
    scope: PhoneSkillListingScope,
    limit: u16,
    cursor: Option<String>,
) -> Result<PhoneSkillPage, String> {
    let scope = match scope {
        PhoneSkillListingScope::Personal => SkillListingScope::Personal,
        PhoneSkillListingScope::Project { directory_id } => {
            SkillListingScope::Project(directory_id)
        }
        PhoneSkillListingScope::AllProjects => SkillListingScope::AllProjects,
    };
    let connection = machines::connection(&machine_id)?;
    let page = connection
        .list_skills(SkillListingRequest {
            scope,
            limit,
            cursor,
        })
        .await
        .map_err(describe)?;
    Ok(PhoneSkillPage {
        entries: page.entries.into_iter().map(copy).collect(),
        next_cursor: page.next_cursor,
    })
}

pub(crate) async fn update(machine_id: String, target: PhoneSkillTarget) -> Result<(), String> {
    let target = target.try_into().map_err(describe)?;
    machines::connection(&machine_id)?
        .update_skill(target)
        .await
        .map_err(describe)
}

pub(crate) async fn remove(machine_id: String, target: PhoneSkillTarget) -> Result<(), String> {
    let target = target.try_into().map_err(describe)?;
    machines::connection(&machine_id)?
        .remove_skill(target)
        .await
        .map_err(describe)
}

fn transfer_request(
    source: PhoneSkillTarget,
    destination: PhoneSkillTarget,
    remove_original: bool,
) -> Result<TransferSkill, ClientError> {
    let source = SkillTarget::try_from(source)?;
    let destination = SkillTarget::try_from(destination)?;
    if source.name != destination.name || source.scope == destination.scope {
        return Err(ClientError::InvalidRequest);
    }
    Ok(TransferSkill {
        name: source.name,
        from: source.scope,
        to: destination.scope,
        project_directory_id: source
            .project_directory_id
            .or(destination.project_directory_id),
        remove_original,
    })
}

pub(crate) async fn transfer(
    machine_id: String,
    source: PhoneSkillTarget,
    destination: PhoneSkillTarget,
    remove_original: bool,
) -> Result<(), String> {
    let request = transfer_request(source, destination, remove_original).map_err(describe)?;
    machines::connection(&machine_id)?
        .transfer_skill(request)
        .await
        .map_err(describe)
}

pub(crate) async fn preview(machine_id: String, source: String) -> Result<String, String> {
    let connection = machines::connection(&machine_id)?;
    let previews = connection
        .preview_skills(kanto_contracts::skills::SkillSource { source })
        .await
        .map_err(describe)?;
    serde_json::to_string(&previews).map_err(|e| e.to_string())
}

pub(crate) async fn install(machine_id: String, request: String) -> Result<(), String> {
    let request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    machines::connection(&machine_id)?
        .install_skill(request)
        .await
        .map_err(describe)
}

pub(crate) async fn set_enabled(
    machine_id: String,
    name: String,
    enabled: bool,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .set_skill_enabled(SetSkillEnabled { name, enabled })
        .await
        .map_err(describe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_copies_keep_their_exact_targets_and_precedence() {
        let entry = |id: Option<i64>| {
            copy(SkillListingEntry {
                target: SkillTarget {
                    name: "review".into(),
                    scope: if id.is_some() {
                        SkillScope::Project
                    } else {
                        SkillScope::Personal
                    },
                    project_directory_id: id.map(|id| format!("dir-{id}")),
                },
                project_id: id,
                path: format!("/skills/{id:?}/review"),
                precedence: u8::from(id.is_none()),
                description: "Review".into(),
                enabled: true,
                updatable: false,
                personal_copy: None,
            })
        };
        let (personal, project, other) = (entry(None), entry(Some(42)), entry(Some(43)));
        assert_eq!((personal.precedence, project.precedence), (1, 0));
        assert_eq!(project.project_id, Some(42));
        assert_eq!(other.project_id, Some(43));
        assert_eq!(
            SkillTarget::try_from(project.target.clone())
                .unwrap()
                .project_directory_id
                .as_deref(),
            Some("dir-42")
        );
        let moved = transfer_request(project.target, personal.target, true).unwrap();
        assert_eq!(moved.project_directory_id.as_deref(), Some("dir-42"));
        assert_eq!(moved.from, SkillScope::Project);
        assert!(transfer_request(other.target.clone(), other.target, true).is_err());
    }
}
