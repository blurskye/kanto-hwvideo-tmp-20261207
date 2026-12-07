//! Allocate the exact non-destructive import in preview; recheck it in the
//! writer instead of choosing a different identity/name at apply time.
use super::Failure;
use crate::configuration::service::import_profiles::{self, StoredConfiguration};
use crate::storage::db::{queries::data_maintenance::transfer, Transaction};
use kanto_contracts::data_maintenance::{
    ImportChoice, ImportCollision, ImportItemKey, ImportItemKind, PortableData,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct CopyTarget {
    pub(super) name: String,
    pub(super) agent_id: Option<String>,
    /// The existing agent a Replace swaps out, when Replace is possible.
    pub(super) replaces: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(super) configuration_revision: Option<i64>,
    pub(super) copies: BTreeMap<u16, CopyTarget>,
}

fn normalized(name: &str) -> String {
    name.trim_matches(' ').to_ascii_lowercase()
}

fn copy_name(name: &str, suffix: &str, max: usize) -> String {
    let mut len = name.len().min(max - suffix.len());
    while !name.is_char_boundary(len) {
        len -= 1;
    }
    format!("{}{}", name[..len].trim_end(), suffix)
}

impl Plan {
    pub(super) async fn allocate(
        tx: &mut Transaction<'_>,
        owner: &str,
        preview_id: &str,
        data: &PortableData,
    ) -> anyhow::Result<(Self, Option<StoredConfiguration>)> {
        let (existing, ids, names, items, limit, stored) = match data {
            PortableData::AgentProfiles(agents) => {
                let stored = import_profiles::load_in(tx).await?;
                let config = &stored.config;
                (
                    config
                        .agents
                        .iter()
                        .map(|a| (a.id.clone(), normalized(&a.name)))
                        .collect::<Vec<_>>(),
                    config.agents.iter().map(|a| a.id.clone()).collect(),
                    config.agents.iter().map(|a| normalized(&a.name)).collect(),
                    agents
                        .iter()
                        .map(|a| (a.id.clone(), a.name.as_str()))
                        .collect::<Vec<_>>(),
                    512,
                    Some(stored),
                )
            }
            PortableData::Transcripts(chats) => {
                let ids: Vec<_> = chats.iter().map(|chat| chat.source_id).collect();
                let titles: Vec<_> = chats.iter().map(|chat| chat.title.as_str()).collect();
                let (ids, names) = transfer::transcript_conflicts(tx, owner, &ids, &titles).await?;
                (
                    Vec::new(),
                    ids,
                    names,
                    chats
                        .iter()
                        .map(|c| (c.source_id.to_string(), c.title.as_str()))
                        .collect(),
                    8192,
                    None,
                )
            }
        };
        let revision = stored.as_ref().map(|stored| stored.config.revision);
        let reserve_names: BTreeSet<_> = items.iter().map(|(_, n)| normalized(n)).collect();
        let reserve_ids: BTreeSet<_> = items.iter().map(|(id, _)| id.as_str()).collect();
        let mut seen = names;
        let mut copies = BTreeMap::new();
        // Replace needs one clear target: an existing agent matching by id or
        // name, the first imported item with that name, and no other item
        // replacing the same agent.
        let mut earlier = BTreeSet::new();
        let mut claimed = BTreeSet::new();
        for (position, (id, name)) in items.iter().enumerate() {
            let first = earlier.insert(normalized(name));
            if !ids.contains(id) && seen.insert(normalized(name)) {
                continue;
            }
            let mut targets = existing
                .iter()
                .filter(|(existing, key)| existing == id || *key == normalized(name));
            let replaces = match (targets.next(), targets.next()) {
                (Some((target, _)), None) if first && !claimed.contains(target) => {
                    Some(target.clone())
                }
                _ => None,
            };
            if let Some(target) = &replaces {
                claimed.insert(target.clone());
            }
            let identity = format!("import-{preview_id}-{position}");
            let suffix = format!(
                " (copy {}-{position})",
                preview_id.get(..8).unwrap_or(preview_id)
            );
            let target = copy_name(name, &suffix, limit);
            anyhow::ensure!(
                !reserve_names.contains(&normalized(&target)) && seen.insert(normalized(&target)),
                Failure::Conflict
            );
            let agent_id = if revision.is_some() {
                anyhow::ensure!(
                    !ids.contains(&identity) && !reserve_ids.contains(identity.as_str()),
                    Failure::Conflict
                );
                Some(identity)
            } else {
                None
            };
            copies.insert(
                u16::try_from(position)?,
                CopyTarget {
                    name: target,
                    agent_id,
                    replaces,
                },
            );
        }
        if matches!(data, PortableData::Transcripts(_)) && !copies.is_empty() {
            let titles: Vec<_> = copies.values().map(|copy| copy.name.as_str()).collect();
            let (_, existing) = transfer::transcript_conflicts(tx, owner, &[], &titles).await?;
            anyhow::ensure!(existing.is_empty(), Failure::Conflict);
        }
        Ok((
            Self {
                configuration_revision: revision,
                copies,
            },
            stored,
        ))
    }

    pub(super) async fn recheck(
        &self,
        tx: &mut Transaction<'_>,
        owner: &str,
        preview_id: &str,
        data: &PortableData,
    ) -> anyhow::Result<Option<StoredConfiguration>> {
        let (current, stored) = Self::allocate(tx, owner, preview_id, data).await?;
        anyhow::ensure!(*self == current, Failure::Conflict);
        Ok(stored)
    }

    pub(super) fn collisions(
        &self,
        id: &str,
        revision: i64,
        data: &PortableData,
    ) -> Vec<ImportCollision> {
        self.copies
            .iter()
            .map(|(&position, copy)| {
                let (kind, name) = match data {
                    PortableData::AgentProfiles(items) => (
                        ImportItemKind::AgentProfile,
                        &items[usize::from(position)].name,
                    ),
                    PortableData::Transcripts(items) => (
                        ImportItemKind::Transcript,
                        &items[usize::from(position)].title,
                    ),
                };
                ImportCollision {
                    key: ImportItemKey {
                        preview_id: id.to_owned(),
                        revision,
                        position,
                        kind,
                    },
                    name: name.clone(),
                    copy_name: copy.name.clone(),
                    can_replace: copy.replaces.is_some(),
                }
            })
            .collect()
    }

    /// The items to write, and the existing agents they replace.
    pub(super) fn resolve(
        &self,
        data: &PortableData,
        choices: &BTreeMap<u16, ImportChoice>,
    ) -> anyhow::Result<(PortableData, BTreeSet<String>)> {
        anyhow::ensure!(self.copies.keys().eq(choices.keys()), Failure::Conflict);
        let mut replaced = BTreeSet::new();
        let resolved = match data {
            PortableData::AgentProfiles(agents) => {
                let mut kept = Vec::with_capacity(agents.len());
                for (i, mut a) in agents.iter().cloned().enumerate() {
                    let position = u16::try_from(i)?;
                    match choices.get(&position) {
                        None => {}
                        Some(ImportChoice::Skip) => continue,
                        Some(ImportChoice::KeepBoth) => {
                            let target = &self.copies[&position];
                            a.id = target.agent_id.clone().ok_or(Failure::Invalid)?;
                            a.name = target.name.clone();
                        }
                        Some(ImportChoice::Replace) => {
                            a.id = self.copies[&position]
                                .replaces
                                .clone()
                                .ok_or(Failure::Invalid)?;
                            replaced.insert(a.id.clone());
                        }
                    }
                    kept.push(a);
                }
                PortableData::AgentProfiles(kept)
            }
            PortableData::Transcripts(chats) => {
                let mut kept = Vec::with_capacity(chats.len());
                for (i, mut c) in chats.iter().cloned().enumerate() {
                    let position = u16::try_from(i)?;
                    match choices.get(&position) {
                        None => {}
                        Some(ImportChoice::Skip) => continue,
                        Some(ImportChoice::KeepBoth) => {
                            c.title = self.copies[&position].name.clone();
                        }
                        // A chat is never replaced; only agent profiles can be.
                        Some(ImportChoice::Replace) => return Err(Failure::Invalid.into()),
                    }
                    kept.push(c);
                }
                PortableData::Transcripts(kept)
            }
        };
        Ok((resolved, replaced))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::data_maintenance::PortableChat;

    #[test]
    fn skip_omits_one_item_and_keep_both_uses_the_previewed_title() {
        let plan = Plan {
            configuration_revision: None,
            copies: BTreeMap::from([(
                0,
                CopyTarget {
                    name: "Chat (copy)".into(),
                    agent_id: None,
                    replaces: None,
                },
            )]),
        };
        let data = PortableData::Transcripts(vec![
            PortableChat {
                source_id: 1,
                title: "Chat".into(),
                messages: vec![],
            },
            PortableChat {
                source_id: 2,
                title: "Other".into(),
                messages: vec![],
            },
        ]);
        let (PortableData::Transcripts(skipped), _) = plan
            .resolve(&data, &BTreeMap::from([(0, ImportChoice::Skip)]))
            .unwrap()
        else {
            panic!("expected transcripts");
        };
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].title, "Other");
        let (PortableData::Transcripts(kept), _) = plan
            .resolve(&data, &BTreeMap::from([(0, ImportChoice::KeepBoth)]))
            .unwrap()
        else {
            panic!("expected transcripts");
        };
        assert_eq!(kept[0].title, "Chat (copy)");
        assert!(plan.resolve(&data, &BTreeMap::new()).is_err());
        assert!(plan
            .resolve(&data, &BTreeMap::from([(0, ImportChoice::Replace)]))
            .is_err());
    }

    #[test]
    fn replace_keeps_the_existing_id_and_the_imported_name() {
        use kanto_contracts::data_maintenance::PortableAgent;
        let agent = |id: &str, name: &str| PortableAgent {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            instructions: "new".into(),
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
        };
        let plan = Plan {
            configuration_revision: Some(3),
            copies: BTreeMap::from([
                (
                    0,
                    CopyTarget {
                        name: "Review (copy)".into(),
                        agent_id: Some("import-p-0".into()),
                        replaces: Some("review".into()),
                    },
                ),
                (
                    1,
                    CopyTarget {
                        name: "Ask (copy)".into(),
                        agent_id: Some("import-p-1".into()),
                        replaces: None,
                    },
                ),
            ]),
        };
        let data =
            PortableData::AgentProfiles(vec![agent("from-backup", "Review"), agent("x", "Ask")]);
        let choices = BTreeMap::from([(0, ImportChoice::Replace), (1, ImportChoice::KeepBoth)]);
        let (PortableData::AgentProfiles(agents), replaced) =
            plan.resolve(&data, &choices).unwrap()
        else {
            panic!("expected agents");
        };
        assert_eq!(replaced, BTreeSet::from(["review".to_owned()]));
        assert_eq!(
            (agents[0].id.as_str(), agents[0].name.as_str()),
            ("review", "Review")
        );
        assert_eq!(agents[1].id, "import-p-1");
        // Replace is refused where the preview did not offer it.
        let both = BTreeMap::from([(0, ImportChoice::Replace), (1, ImportChoice::Replace)]);
        assert!(plan.resolve(&data, &both).is_err());
    }
}
