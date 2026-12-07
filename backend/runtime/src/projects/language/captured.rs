//! Detached, digest-bound captured evidence cache sharing the runtime grammars.
//! Never touches Directory, editor documents, LSP or file effects.
use super::*;
use kanto_contracts::conversations::captured_syntax::*;
use std::{collections::VecDeque, time::Instant};

const MAX_CAPTURED_DOCUMENTS: usize = 8;
pub(super) struct CapturedDocument {
    principal: String,
    evidence: CapturedEvidence,
    language: String,
    document: SyntaxDocument,
    used: Instant,
}
pub(super) type CapturedCache = VecDeque<CapturedDocument>;
impl LanguageService {
    pub async fn captured_syntax(
        &self,
        caller: &LiveLanguageCaller,
        request: CapturedSyntaxRequest,
    ) -> Result<CapturedSyntaxView> {
        ensure!(
            request.runtime_id == self.runtime_id,
            "Invalid captured syntax runtime."
        );
        ensure!(
            !self.stopping.load(Ordering::Acquire) && !self.lifecycle.is_stopping(),
            "Language service is stopping."
        );
        // verify_for checks the current credential and role; load checks admin access.
        let principal = caller.verify_for(&self.runtime_id).await?;
        let captured =
            crate::conversations::captured_syntax::load(&self.database, &principal, &request)
                .await?;
        ensure!(
            !self.stopping.load(Ordering::Acquire) && !self.lifecycle.is_stopping(),
            "Language service is stopping."
        );
        let view = {
            let grammar = self.grammar(&captured.language)?;
            let mut cache = self
                .captured
                .lock()
                .map_err(|_| anyhow::anyhow!("Captured syntax cache unavailable."))?;
            cache.retain(|d| d.used.elapsed() < IDLE);
            let found = cache.iter().position(|d| {
                d.principal == principal.user_id()
                    && d.evidence == request.evidence
                    && d.language == captured.language
            });
            let entry = match found {
                Some(index) => cache.remove(index).expect("located captured document"),
                None => CapturedDocument {
                    principal: principal.user_id().into(),
                    evidence: request.evidence.clone(),
                    language: captured.language,
                    document: SyntaxDocument::new(captured.text, 0, grammar)?,
                    used: Instant::now(),
                },
            };
            let highlights = entry.document.highlights(request.range)?;
            let queried_text = entry.document.text
                [request.range.start as usize..request.range.end as usize]
                .to_owned();
            let highlights = highlights
                .into_iter()
                .map(|mut s| {
                    s.range.start = s.range.start.max(request.range.start);
                    s.range.end = s.range.end.min(request.range.end);
                    s
                })
                .collect();
            let view = CapturedSyntaxView {
                language: entry.language.clone(),
                request,
                support: entry.document.support(),
                queried_text,
                highlights,
            };
            ensure!(
                view.valid_for(&view.request),
                "Captured syntax response exceeded bounds."
            );
            cache.push_back(CapturedDocument {
                used: Instant::now(),
                ..entry
            });
            while cache.len() > MAX_CAPTURED_DOCUMENTS {
                cache.pop_front();
            }
            view
        };
        caller.verify().await?;
        Ok(view)
    }
    pub(super) fn evict_captured(&self, all: bool) -> Result<()> {
        self.captured
            .lock()
            .map_err(|_| anyhow::anyhow!("Captured syntax cache unavailable."))?
            .retain(|d| !all && d.used.elapsed() < IDLE);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
