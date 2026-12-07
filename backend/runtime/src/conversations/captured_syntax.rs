//! Custody of canonical captured tool source. No repository path is opened here.
use crate::{
    identity::Principal,
    storage::db::{queries::conversations::transcript, Database},
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::{
    conversations::{captured_syntax::*, transcript::MAX_PRESENTATION_CHARS},
    tools::{project::ProjectToolDetails, ToolPresentation, ToolPresentationKind},
};
use sha2::{Digest, Sha256};

fn digest(text: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(text.as_bytes()))
}

fn source(
    presentation: &ToolPresentation,
    file: EvidenceFile,
    side: EvidenceSide,
) -> Option<(&str, &str)> {
    match file {
        EvidenceFile::Presentation => {
            if !matches!(
                presentation.kind,
                ToolPresentationKind::Write
                    | ToolPresentationKind::Edit
                    | ToolPresentationKind::Read
            ) {
                return None;
            }
            let text = match side {
                EvidenceSide::Before => presentation.before.as_deref(),
                EvidenceSide::After => presentation.after.as_deref(),
            }?;
            Some((presentation.target.as_deref()?, text))
        }
        EvidenceFile::FileEdit { index } => {
            let Some(ProjectToolDetails::FileEdits { files, .. }) = &presentation.project_details
            else {
                return None;
            };
            let file = files.get(usize::from(index))?;
            Some((
                &file.path,
                match side {
                    EvidenceSide::Before => &file.before,
                    EvidenceSide::After => &file.after,
                },
            ))
        }
    }
}
fn usable(path: &str, text: &str) -> bool {
    path.len() <= 4096 && text.len() <= MAX_SOURCE_BYTES as usize && !text.contains('\0')
}
fn descriptors(
    raw: &str,
    chat: i64,
    message: i64,
    presentation: &ToolPresentation,
) -> Vec<CapturedEvidence> {
    let revision = digest(raw);
    let mut locators = vec![EvidenceFile::Presentation];
    if let Some(ProjectToolDetails::FileEdits { files, .. }) = &presentation.project_details {
        locators.extend(
            (0..files.len().min(MAX_EVIDENCE)).map(|index| EvidenceFile::FileEdit {
                index: index as u16,
            }),
        );
    }
    let mut result = Vec::new();
    for file in locators {
        for side in [EvidenceSide::Before, EvidenceSide::After] {
            if let Some((_, text)) = source(presentation, file, side).filter(|(p, t)| usable(p, t))
            {
                if result.len() == MAX_EVIDENCE {
                    return result;
                }
                result.push(CapturedEvidence {
                    chat_id: chat,
                    message_id: message,
                    file,
                    side,
                    presentation_revision: revision.clone(),
                    source_digest: digest(text),
                    source_bytes: text.len() as u32,
                });
            }
        }
    }
    result
}
/// Derive syntax metadata from stored source, never from stored claims. The
/// optional metadata must not make an otherwise readable preview too large.
pub(super) fn annotate(stored: String, chat: i64, message: i64) -> Result<String> {
    let Ok(serde_json::Value::Object(mut object)) = serde_json::from_str(&stored) else {
        return Ok(stored);
    };
    let had_claim = object.remove("captured_evidence").is_some();
    let evidence = serde_json::from_str::<ToolPresentation>(&stored)
        .map(|presentation| descriptors(&stored, chat, message, &presentation))
        .unwrap_or_default();
    if !evidence.is_empty() {
        object.insert("captured_evidence".into(), serde_json::to_value(evidence)?);
        let enriched = serde_json::to_string(&object)?;
        if enriched.chars().count() <= MAX_PRESENTATION_CHARS {
            return Ok(enriched);
        }
        object.remove("captured_evidence");
    }
    if had_claim {
        Ok(serde_json::to_string(&object)?)
    } else {
        Ok(stored)
    }
}

pub(crate) struct CapturedSource {
    pub text: String,
    pub language: String,
}
/// Same canonical machine-admin conversation read authority as transcript
/// paging. Ingress supplies the verified Principal; request has no such field.
pub(crate) async fn load(
    db: &Database,
    principal: &Principal,
    request: &CapturedSyntaxRequest,
) -> Result<CapturedSource> {
    ensure!(
        principal.is_admin() && request.valid(),
        "Captured syntax access denied or request invalid."
    );
    let raw =
        transcript::presentation_json(db, request.evidence.chat_id, request.evidence.message_id)
            .await?
            .context("Stored tool snapshot unavailable.")?;
    ensure!(
        digest(&raw) == request.evidence.presentation_revision,
        "Captured presentation revision changed."
    );
    let presentation: ToolPresentation =
        serde_json::from_str(&raw).context("Stored tool snapshot unsupported.")?;
    let (path, text) = source(&presentation, request.evidence.file, request.evidence.side)
        .context("Captured evidence side unavailable.")?;
    ensure!(
        usable(path, text),
        "Captured source exceeds limits or is binary."
    );
    ensure!(
        text.len() == request.evidence.source_bytes as usize
            && digest(text) == request.evidence.source_digest,
        "Captured source digest changed."
    );
    ensure!(
        text.is_char_boundary(request.range.start as usize)
            && text.is_char_boundary(request.range.end as usize),
        "Captured range is not UTF-8 aligned."
    );
    Ok(CapturedSource {
        text: text.into(),
        language: kanto_contracts::projects::language::language_id(path).into(),
    })
}
#[cfg(test)]
mod tests;
