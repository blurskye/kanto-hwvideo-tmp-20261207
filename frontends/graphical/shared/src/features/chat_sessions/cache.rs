//! Bounded authority-scoped device cache. Bytes are NOT authorization evidence.
//! The navigation path never renders disk bytes before a fresh authenticated
//! transcript succeeds. An offline/rejected read cannot reveal cached history.
use crate::features::session::OwnerIdentity;
use kanto_contracts::conversations::transcript::{TranscriptPage, PAGE_SIZE};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
const VERSION: u32 = 2;
const MAX_PAGES: usize = 8;
const MAX_PAGE_BYTES: usize = 192 * 1024;
const MAX_BYTES: usize = 1536 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Resource {
    chat: i64,
    record: Option<i64>,
    directory: Option<String>,
}
impl Resource {
    fn from_page(chat: i64, page: &TranscriptPage) -> Self {
        Self {
            chat,
            record: page
                .project
                .as_ref()
                .and_then(|p| p.record.as_ref().map(|r| r.id)),
            directory: page
                .project
                .as_ref()
                .and_then(|p| p.directory.as_ref().map(|d| d.id.clone())),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    runtime: String,
    principal: String,
    pages: Vec<CachedPage>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedPage {
    resource: Resource,
    page: TranscriptPage,
}

fn scope(binding: &OwnerIdentity) -> Option<String> {
    if !binding.is_valid() {
        return None;
    }
    // Bounded filename even for a 256-byte principal. This digest is an address,
    // NOT an authority check: the full exact identities are checked in decode.
    // Hash collisions may lose a view cache, never disclose another principal.
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    binding.principal_id.hash(&mut hash);
    Some(format!(
        "transcript-authority-v2-{}-{:016x}",
        binding.runtime_id,
        hash.finish()
    ))
}
fn valid(page: &CachedPage) -> bool {
    page.resource.chat > 0
        && page.resource == Resource::from_page(page.resource.chat, &page.page)
        && page.page.entries.len() <= PAGE_SIZE as usize
        && page
            .page
            .entries
            .iter()
            .all(|entry| entry.message.chat_id == page.resource.chat && entry.message.id > 0)
        && serde_json::to_vec(page).is_ok_and(|v| v.len() <= MAX_PAGE_BYTES)
}
fn decode(raw: &str, binding: &OwnerIdentity) -> Option<Envelope> {
    if !binding.is_valid() || raw.len() > MAX_BYTES {
        return None;
    }
    let envelope: Envelope = serde_json::from_str(raw).ok()?;
    (envelope.version == VERSION
        && envelope.runtime == binding.runtime_id
        && envelope.principal == binding.principal_id
        && envelope.pages.len() <= MAX_PAGES
        && envelope.pages.iter().all(valid))
    .then_some(envelope)
}

/// Only call with a successfully authorized canonical page. The cache's prior
/// bytes are used for bounded write deduplication, NEVER to seed a denied view.
pub(crate) async fn save_authorized(
    binding: impl Into<OwnerIdentity>,
    chat: i64,
    page: TranscriptPage,
) {
    let binding = binding.into();
    let Some(scope) = scope(&binding) else { return };
    let resource = Resource::from_page(chat, &page);
    let next = CachedPage { resource, page };
    if !valid(&next) {
        return;
    }
    let mut envelope = crate::platform::cache::load(&scope)
        .await
        .ok()
        .flatten()
        .and_then(|raw| decode(&raw, &binding))
        .unwrap_or_else(|| Envelope {
            version: VERSION,
            runtime: binding.runtime_id,
            principal: binding.principal_id,
            pages: Vec::new(),
        });
    if envelope
        .pages
        .iter()
        .any(|p| p.resource == next.resource && p.page == next.page)
    {
        return;
    }
    // A changed membership replaces only that chat's view cache. Canonical data,
    // legacy files and unrelated owner's cache are not deleted or migrated.
    envelope.pages.retain(|p| p.resource.chat != chat);
    while envelope.pages.len() >= MAX_PAGES {
        envelope.pages.remove(0);
    }
    envelope.pages.push(next);
    if let Ok(raw) = serde_json::to_string(&envelope) {
        if raw.len() <= MAX_BYTES {
            let _ = crate::platform::cache::save(&scope, raw).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(principal: &str, session: char) -> OwnerIdentity {
        kanto_contracts::identity::SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: principal.into(),
            session_id: session.to_string().repeat(64),
        }
        .into()
    }
    fn raw(owner: &OwnerIdentity) -> String {
        serde_json::to_string(&Envelope {
            version: VERSION,
            runtime: owner.runtime_id.clone(),
            principal: owner.principal_id.clone(),
            pages: vec![CachedPage {
                resource: Resource {
                    chat: 7,
                    record: None,
                    directory: None,
                },
                page: TranscriptPage {
                    started_by: None,
                    bot_ids: Vec::new(),
                    running_since: None,
                    project: None,
                    seen_through: None,
                    entries: vec![],
                    next_before: None,
                },
            }],
        })
        .unwrap()
    }
    #[test]
    fn same_runtime_different_principal_never_reads_another_envelope() {
        let a = binding("alice", 'b');
        let b = binding("bob", 'c');
        assert_ne!(scope(&a), scope(&b));
        assert!(decode(&raw(&a), &b).is_none());
        assert!(decode(&raw(&a), &a).is_some());
    }
    #[test]
    fn reconnect_keeps_owner_address_but_cannot_grant_a_render_permit() {
        let a = binding("alice", 'b');
        let reauth = binding("alice", 'c');
        assert_eq!(scope(&a), scope(&reauth));
        assert!(decode(&raw(&a), &reauth).is_some());
        // Decode has no renderer callback; fresh navigation authorization is mandatory.
    }
    #[test]
    fn legacy_unscoped_and_wrong_project_bytes_fail_closed() {
        let a = binding("alice", 'b');
        assert!(decode("{\"project\":null,\"entries\":[],\"next_before\":null}", &a).is_none());
        let mut envelope = decode(&raw(&a), &a).unwrap();
        envelope.pages[0].resource.directory = Some("not-actual-project".into());
        assert!(decode(&serde_json::to_string(&envelope).unwrap(), &a).is_none());
        assert!(decode(&"x".repeat(MAX_BYTES + 1), &a).is_none());
    }
}
