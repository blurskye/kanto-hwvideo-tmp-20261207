//! Prompt assembly, authorized attachment hydration and exact model selection.

use crate::attachments::blob_store::BlobStore;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use base64::Engine as _;
use kanto_contracts::providers::wire::{ChatContentPart, ChatMessage, ChatRole};
use kanto_contracts::runs::AgentRunMode;
use std::path::Path;

pub fn mode_instructions(mode: AgentRunMode) -> &'static str {
    match mode {
        AgentRunMode::Build => "",
        AgentRunMode::Plan => {
            "Planning mode: inspect, then output only a decision-complete plan: objective, ordered steps, files, verification, risks. Use propose_plan only if captured access scope permits it; otherwise present the plan as text. Do not edit files, run commands, or delegate work; no implementation or request answering. Write/execute tools fail; do not ask whether to proceed."
        }
    }
}

pub(crate) const SECRET_RULE: &str =
    "Saved secrets are used by name. Never print, write or send their values.";

/// Point restricted runs to current shell-secret availability, not the frozen policy list.
pub fn secret_prompt_line(names: &[String], has_namespace: bool) -> Option<&'static str> {
    (!names.is_empty() || has_namespace).then_some(
        "In Codemode, use secret.list() inside exec to find saved secrets for shell.execute(). For direct calls, use secret_list to find saved secrets for command_run. Pass only the names in the secrets argument.",
    )
}

/// Model-visible upload references; the authorized reader hydrates image parts.
pub(super) fn attachment_message(request: &AdmittedRunRequest) -> Option<ChatMessage> {
    if request.attachment_ids.is_empty() {
        return None;
    }
    let attachments = request
        .attachments
        .iter()
        .filter(|a| request.attachment_ids.contains(&a.file.id))
        .map(|a| &a.file)
        .collect::<Vec<_>>();
    let references = attachments
        .iter()
        .map(|attachment| {
            format!(
                "- {} ({}, {} bytes): {}",
                attachment.name, attachment.content_type, attachment.size, attachment.id
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut message = ChatMessage::text(
        ChatRole::User,
        format!(
            "Uploaded files:\n{references}\nUse read_attachment for UTF-8 text, or encoding=base64 for bounded exact binary bytes. Only supported images are supplied as native image input. Audio, video, PDF and other binary files are not automatically transcribed or understood; use appropriate authorized tools and never claim to have inspected content from its filename alone."
        ),
    );
    message.injected = !request.prompt().trim().is_empty();
    message.content_parts.extend(
        attachments
            .into_iter()
            .filter(|attachment| attachment.is_image())
            .map(|attachment| ChatContentPart::ImageUrl {
                url: format!("attachment://{}", attachment.id),
            }),
    );
    Some(message)
}

/// Replace retained image references within the remaining prompt budget.
pub async fn hydrate_attachment_parts(
    database: &Database,
    data_dir: &Path,
    blobs: &BlobStore,
    request: &AdmittedRunRequest,
    message: &mut ChatMessage,
) -> anyhow::Result<()> {
    if request.text_only {
        message.content_parts.retain(|part| {
            !matches!(
                part,
                ChatContentPart::Image { .. } | ChatContentPart::ImageUrl { .. }
            )
        });
        return Ok(());
    }
    if !message.content_parts.iter().any(|part| {
        matches!(part, ChatContentPart::ImageUrl { url } if url.starts_with("attachment://"))
    }) {
        return Ok(());
    }
    let attachments = &request.attachments;
    let mut hydrated = Vec::with_capacity(message.content_parts.len());
    for part in std::mem::take(&mut message.content_parts) {
        let ChatContentPart::ImageUrl { url } = &part else {
            hydrated.push(part);
            continue;
        };
        let Some(id) = url.strip_prefix("attachment://") else {
            hydrated.push(part);
            continue;
        };
        let Some(attachment) = attachments.iter().find(|a| a.file.id == id) else {
            anyhow::ensure!(
                !request.attachment_ids.iter().any(|selected| selected == id),
                "Selected attachment was not authorized at admission."
            );
            // Admission may omit retired or unavailable historical inputs.
            // Do not reopen or replay a file outside this run's manifest.
            continue;
        };
        let bytes =
            crate::attachments::service::run_bytes(database, data_dir, blobs, request, id).await?;
        // TODO(exposure 5): exclude or sanitize sensitive browser screenshot pixels before model input.
        hydrated.push(ChatContentPart::Image {
            media_type: attachment.file.content_type.clone(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }
    message.content_parts = hydrated;
    Ok(())
}

pub fn cache_identity(namespace: &str, principal: &str, account: &str, chat: i64) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in [namespace, principal, account, &chat.to_string()] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    data_encoding::HEXLOWER.encode(&hash.finalize())
}

pub fn restrict_to_selected_model(
    provider_id: &str,
    model_ids: &mut Vec<String>,
    preferred_provider: Option<&str>,
    preferred_model: Option<&str>,
) -> anyhow::Result<()> {
    let Some(preferred) = preferred_model.filter(|_| preferred_provider == Some(provider_id))
    else {
        return Ok(());
    };
    if !model_ids.iter().any(|model| model == preferred) {
        anyhow::bail!("Selected model '{provider_id}/{preferred}' is unavailable.");
    }
    model_ids.clear();
    model_ids.push(preferred.to_owned());
    Ok(())
}
