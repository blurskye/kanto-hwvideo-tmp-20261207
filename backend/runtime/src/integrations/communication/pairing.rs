//! Ephemeral pairing candidates. Only the settings writer can turn them into access.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const TTL: i64 = 300;
const MAX_SESSIONS: usize = 128;
const MAX_CANDIDATES: usize = 32;

#[derive(Default)]
pub(super) struct Pairs(HashMap<String, Pair>);

struct Pair {
    revision: i64,
    binding: i64,
    epochs: (i64, i64),
    expires: i64,
    digest: [u8; 32],
    candidates: Vec<ConnectorPairCandidate>,
}

/// All reserved commands are consumed, including invalid and expired codes.
pub(super) fn command(text: &str) -> Option<Option<&str>> {
    let mut words = text.split_whitespace();
    let name = words.next()?;
    if !name.eq_ignore_ascii_case("/pair") {
        return None;
    }
    Some(
        words
            .next()
            .filter(|code| words.next().is_none() && valid_code(code)),
    )
}

fn valid_code(code: &str) -> bool {
    code.len() == 16 && code.bytes().all(|b| b.is_ascii_hexdigit())
}

fn digest(code: &str) -> [u8; 32] {
    Sha256::digest(code.to_ascii_lowercase().as_bytes()).into()
}

impl Pair {
    fn current(&self, revision: i64, binding: i64, epochs: (i64, i64), now: i64) -> bool {
        self.revision == revision
            && self.binding == binding
            && self.epochs == epochs
            && self.expires > now
    }

    fn observe(&mut self, code: &str, candidate: ConnectorPairCandidate) {
        if digest(code) == self.digest
            && self.candidates.len() < MAX_CANDIDATES
            && !self.candidates.contains(&candidate)
        {
            self.candidates.push(candidate);
        }
    }
}

impl ConnectorRuntime {
    async fn pair_context(
        &self,
        caller: &AuthenticatedCaller,
        request: &ConnectorRevision,
    ) -> anyhow::Result<(i64, (i64, i64))> {
        self.require_caller(caller)?;
        validate_id(&request.id)?;
        let principal = caller.principal().user_id();
        let mut tx = self.database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let record = db::get(&mut tx, principal, &request.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Connector is unavailable."))?;
        let bot = &record.definition.draft.bot_id;
        db::authority(&mut tx, principal, Some(bot)).await?;
        let binding = db::binding(&mut tx, principal, bot).await?;
        anyhow::ensure!(
            record.definition.revision == request.expected_revision,
            ConnectorRevisionConflict
        );
        db::capture_current(
            &mut tx,
            principal,
            &request.id,
            request.expected_revision,
            binding.revision,
        )
        .await?;
        let epochs = db::transport::epochs(&mut tx, principal, bot).await?;
        tx.commit().await?;
        Ok((binding.revision, epochs))
    }

    pub async fn issue_pair_code(
        &self,
        caller: &AuthenticatedCaller,
        request: ConnectorRevision,
    ) -> anyhow::Result<ConnectorPairCode> {
        let (binding, epochs) = self.pair_context(caller, &request).await?;
        let code = format!("{:016x}", rand::random::<u64>());
        let now = now()?;
        let expires_at = now + TTL;
        let mut pairs = self
            .pairs
            .lock()
            .map_err(|_| anyhow::anyhow!("Pairing unavailable."))?;
        pairs.0.retain(|_, pair| pair.expires > now);
        anyhow::ensure!(
            pairs.0.contains_key(&request.id) || pairs.0.len() < MAX_SESSIONS,
            "Too many active pairing codes."
        );
        pairs.0.insert(
            request.id,
            Pair {
                revision: request.expected_revision,
                binding,
                epochs,
                expires: expires_at,
                digest: digest(&code),
                candidates: Vec::new(),
            },
        );
        Ok(ConnectorPairCode { code, expires_at })
    }

    pub async fn pair_candidates(
        &self,
        caller: &AuthenticatedCaller,
        request: ConnectorRevision,
    ) -> anyhow::Result<Vec<ConnectorPairCandidate>> {
        let (binding, epochs) = self.pair_context(caller, &request).await?;
        let now = now()?;
        let pairs = self
            .pairs
            .lock()
            .map_err(|_| anyhow::anyhow!("Pairing unavailable."))?;
        Ok(pairs
            .0
            .get(&request.id)
            .filter(|pair| pair.current(request.expected_revision, binding, epochs, now))
            .map(|pair| pair.candidates.clone())
            .unwrap_or_default())
    }

    pub(super) fn observe_pair(
        &self,
        record: &db::ConnectionRecord,
        binding: i64,
        epochs: (i64, i64),
        code: &str,
        sender_id: String,
        destination: ExternalDestination,
    ) -> anyhow::Result<()> {
        let now = now()?;
        let mut pairs = self
            .pairs
            .lock()
            .map_err(|_| anyhow::anyhow!("Pairing unavailable."))?;
        if let Some(pair) = pairs.0.get_mut(&record.definition.id) {
            if pair.current(record.definition.revision, binding, epochs, now) {
                pair.observe(
                    code,
                    ConnectorPairCandidate {
                        sender_id,
                        destination,
                    },
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_commands_are_reserved_even_without_an_acceptable_code() {
        assert_eq!(command("/pair"), Some(None));
        assert_eq!(command("/pair hello"), Some(None));
        assert_eq!(command("/pair 0123456789abcdef extra"), Some(None));
        assert_eq!(
            command("/pair 0123456789abcdef"),
            Some(Some("0123456789abcdef"))
        );
        assert_eq!(command("say /pair 0123456789abcdef"), None);
    }

    #[test]
    fn candidates_are_deduplicated_and_bound_to_current_authority() {
        let mut pair = Pair {
            revision: 3,
            binding: 2,
            epochs: (1, 4),
            expires: 10,
            digest: digest("0123456789abcdef"),
            candidates: Vec::new(),
        };
        let candidate = ConnectorPairCandidate {
            sender_id: "17".into(),
            destination: ExternalDestination {
                source_id: "17".into(),
                conversation_id: "17".into(),
                thread_id: None,
                direct: true,
            },
        };
        pair.observe("0123456789abcdee", candidate.clone());
        assert!(pair.candidates.is_empty());
        pair.observe("0123456789ABCDEF", candidate.clone());
        pair.observe("0123456789abcdef", candidate.clone());
        assert_eq!(pair.candidates, [candidate]);
        assert!(pair.current(3, 2, (1, 4), 9));
        assert!(!pair.current(3, 2, (1, 4), 10));
        assert!(!pair.current(3, 2, (1, 5), 9));
    }
}
