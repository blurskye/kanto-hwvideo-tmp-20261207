//! Expiring local capabilities for existing-owner pairing. Remote redemption
//! is only accepted through the authenticated Iroh bootstrap transport.
use super::MachineService;
use crate::identity::{caller::AuthenticatedCaller, secrets_match};
use kanto_contracts::machines::{
    SetupPairingCode, SETUP_PAIRING_CODE_ALPHABET, SETUP_PAIRING_CODE_TTL_SECONDS,
};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

const REDEEM_WINDOW: Duration = Duration::from_secs(60);
const MAX_REDEEM_ATTEMPTS: usize = 12;

struct PendingCode {
    view: SetupPairingCode,
    issued_at: i64,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Codes {
    pending: HashMap<String, PendingCode>,
    attempts: VecDeque<Instant>,
}

impl Codes {
    fn issue(&mut self, owner: &str, now: i64) -> anyhow::Result<SetupPairingCode> {
        let instant = Instant::now();
        self.pending
            .retain(|_, code| now < code.view.expires_at && instant < code.deadline);
        anyhow::ensure!(
            self.pending.len() < 128 || self.pending.contains_key(owner),
            "Too many pending setup codes."
        );
        let chars: String = rand::random::<[u8; 8]>()
            .into_iter()
            .map(|byte| char::from(SETUP_PAIRING_CODE_ALPHABET[usize::from(byte & 31)]))
            .collect();
        let code = SetupPairingCode {
            code: format!("{} {}", &chars[..4], &chars[4..]),
            expires_at: now
                .checked_add(SETUP_PAIRING_CODE_TTL_SECONDS)
                .ok_or_else(|| anyhow::anyhow!("Clock is invalid."))?,
        };
        anyhow::ensure!(
            self.pending
                .values()
                .all(|entry| entry.view.code != code.code),
            "Couldn't create a setup code. Try again."
        );
        self.pending.insert(
            owner.to_owned(),
            PendingCode {
                view: code.clone(),
                issued_at: now,
                deadline: instant + Duration::from_secs(SETUP_PAIRING_CODE_TTL_SECONDS as u64),
            },
        );
        Ok(code)
    }

    fn consume(&mut self, owner: &str, input: &str, now: i64) -> anyhow::Result<i64> {
        let proof = normalize(input)?;
        anyhow::ensure!(
            self.pending
                .get(owner)
                .is_some_and(|code| matches_code(code, &proof, now)),
            "Invalid or expired setup code."
        );
        Ok(self
            .pending
            .remove(owner)
            .expect("checked code")
            .view
            .expires_at)
    }

    // A runtime-wide budget, not a peer-ID quota: fresh keys and distributed
    // clients share the same cap. It also bounds work under relayed connections.
    fn take_attempt(&mut self, now: Instant) -> anyhow::Result<()> {
        while self
            .attempts
            .front()
            .is_some_and(|first| now.saturating_duration_since(*first) >= REDEEM_WINDOW)
        {
            self.attempts.pop_front();
        }
        anyhow::ensure!(
            self.attempts.len() < MAX_REDEEM_ATTEMPTS,
            "Invalid or expired setup code."
        );
        self.attempts.push_back(now);
        Ok(())
    }

    fn consume_remote(
        &mut self,
        input: &str,
        now: i64,
        tick: Instant,
    ) -> anyhow::Result<(String, PendingCode)> {
        self.take_attempt(tick)?;
        let proof = normalize(input)?;
        let mut matched = None;
        for (owner, code) in &self.pending {
            if matches_code(code, &proof, now) {
                matched = Some(owner.clone());
            }
        }
        let owner = matched.ok_or_else(|| anyhow::anyhow!("Invalid or expired setup code."))?;
        let code = self.pending.remove(&owner).expect("checked code");
        Ok((owner, code))
    }
}

fn normalize(input: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(input.len() <= 32, "Invalid or expired setup code.");
    let proof: Vec<_> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| b.to_ascii_uppercase())
        .collect();
    anyhow::ensure!(
        proof.len() == 8
            && proof
                .iter()
                .all(|b| SETUP_PAIRING_CODE_ALPHABET.contains(b)),
        "Invalid or expired setup code."
    );
    Ok(proof)
}

fn matches_code(code: &PendingCode, proof: &[u8], now: i64) -> bool {
    now < code.view.expires_at
        && Instant::now() < code.deadline
        && secrets_match(
            code.view
                .code
                .bytes()
                .filter(|b| *b != b' ')
                .collect::<Vec<_>>(),
            proof,
        )
}

impl MachineService {
    async fn verify_setup_caller(&self, caller: &AuthenticatedCaller) -> anyhow::Result<()> {
        caller.require_resources(
            &self.database,
            caller.principal().user_id(),
            &caller.custody(),
        )?;
        caller.verify().await?;
        self.require_admin(caller.principal()).await
    }

    pub async fn issue_setup_code(
        &self,
        caller: &AuthenticatedCaller,
    ) -> anyhow::Result<SetupPairingCode> {
        self.verify_setup_caller(caller).await?;
        let mut codes = self.setup_codes.lock().await;
        codes.issue(
            caller.principal().user_id(),
            i64::try_from(crate::storage::unix_timestamp()?)?,
        )
    }

    /// Transport must supply its authenticated peer endpoint, never a claimed ID.
    pub async fn pair_device_by_setup_code(
        &self,
        code: &str,
        endpoint: &str,
        device: &str,
        name: &str,
        secret: &[u8; 32],
    ) -> anyhow::Result<crate::identity::Principal> {
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let (owner, proof) =
            self.setup_codes
                .lock()
                .await
                .consume_remote(code, now, Instant::now())?;
        super::pairing::validate_new_device_id(device)?;
        anyhow::ensure!(
            endpoint.len() == 64
                && endpoint.bytes().all(|b| b.is_ascii_hexdigit())
                && *secret != [0; 32],
            "Invalid device identity."
        );
        let name = kanto_contracts::machines::parse_device_name(name)
            .ok_or_else(|| anyhow::anyhow!("Invalid device name."))?;
        crate::storage::db::queries::machines::enroll_setup_code_device(
            &self.database,
            &owner,
            endpoint,
            device,
            name,
            &super::pairing::secret_hash(secret),
            proof.issued_at,
            proof.view.expires_at,
            proof.deadline,
        )
        .await?;
        self.authenticate_device(
            endpoint,
            device,
            secret,
            i64::try_from(crate::storage::unix_timestamp()?)?,
        )
        .await
    }

    pub async fn consume_setup_code(
        &self,
        caller: &AuthenticatedCaller,
        code: &str,
    ) -> anyhow::Result<i64> {
        self.verify_setup_caller(caller).await?;
        let mut codes = self.setup_codes.lock().await;
        codes.consume(
            caller.principal().user_id(),
            code,
            i64::try_from(crate::storage::unix_timestamp()?)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_peers_share_one_rate_budget_and_cannot_replay() {
        let mut codes = Codes::default();
        let code = codes.issue("owner", 20).unwrap();
        let start = Instant::now();
        for _ in 0..MAX_REDEEM_ATTEMPTS {
            assert!(codes.consume_remote("!", 21, start).is_err());
        }
        assert!(codes.consume_remote(&code.code, 21, start).is_err());
        assert!(codes.pending.contains_key("owner"));
        let (owner, _) = codes
            .consume_remote(&code.code, 21, start + REDEEM_WINDOW)
            .unwrap();
        assert_eq!(owner, "owner");
        assert!(codes.consume("owner", &code.code, 21).is_err());
    }

    #[test]
    fn a_code_is_grouped_owner_bound_expiring_and_single_use() {
        let mut codes = Codes::default();
        let issued = codes.issue("owner", 20).unwrap();
        assert_eq!(issued.code.len(), 9);
        assert_eq!(issued.code.as_bytes()[4], b' ');
        assert!(codes.consume("foreign", &issued.code, 21).is_err());
        let compact = issued.code.replace(' ', "").to_ascii_lowercase();
        assert_eq!(codes.consume("owner", &compact, 21).unwrap(), 620);
        assert!(codes.consume("owner", &compact, 21).is_err());
        let issued = codes.issue("owner", 50).unwrap();
        assert!(codes.consume("owner", &issued.code, 650).is_err());
    }
}
