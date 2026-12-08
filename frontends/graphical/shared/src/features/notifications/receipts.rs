//! Bounded deduplication of OS attempts, not a second event cursor. The retained
//! reader advances only after settlement; reconnect starts from that cursor and
//! restart establishes a NEW baseline. Durable per-recipient high-water claims
//! survive detail eviction so a lagging second process cannot redispatch them.
use super::{Journal, Receipt, ReceiptCursor};
const COUNT: usize = 64;
const SCOPES: usize = 16;
// Leave headroom below the existing device-record store's 16 KiB bound.
const BYTES: usize = 15 * 1024;
fn identity(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
pub(super) fn valid(journal: &Journal) -> bool {
    if journal.receipts.len() > COUNT || journal.cursors.len() > SCOPES {
        return false;
    }
    let mut keys = std::collections::HashSet::new();
    let mut scopes = std::collections::HashSet::new();
    journal.receipts.iter().all(|r| {
        identity(&r.runtime, 128)
            && identity(&r.principal, 256)
            && identity(&r.event_id, 128)
            && keys.insert((&r.runtime, &r.principal, &r.event_id))
    }) && journal.cursors.iter().all(|c| {
        identity(&c.runtime, 128)
            && identity(&c.principal, 256)
            && c.through > 0
            && c.through <= i64::MAX as u64
            && scopes.insert((&c.runtime, &c.principal))
    })
}
pub(super) fn through(journal: &Journal, runtime: &str, principal: &str) -> Option<u64> {
    journal
        .cursors
        .iter()
        .find(|c| c.runtime == runtime && c.principal == principal)
        .map(|c| c.through)
}
pub(super) fn claim(
    journal: &mut Journal,
    runtime: &str,
    principal: &str,
    cursor: u64,
) -> Result<(), String> {
    if !identity(runtime, 128)
        || !identity(principal, 256)
        || cursor == 0
        || cursor > i64::MAX as u64
    {
        return Err("Couldn't read notification history.".into());
    }
    if let Some(c) = journal
        .cursors
        .iter_mut()
        .find(|c| c.runtime == runtime && c.principal == principal)
    {
        c.through = c.through.max(cursor);
        return Ok(());
    }
    // Never evict a recipient watermark: another process can still hold that
    // exact authenticated source. Bounded capacity fails closed, not duplicate.
    if journal.cursors.len() == SCOPES {
        return Err("Too many saved notifications. No new notification was shown.".into());
    }
    journal.cursors.push(ReceiptCursor {
        runtime: runtime.into(),
        principal: principal.into(),
        through: cursor,
    });
    Ok(())
}
pub(super) fn retain(journal: &mut Journal, receipt: Receipt) {
    journal.receipts.push(receipt);
    while journal.receipts.len() > 1
        && (journal.receipts.len() > COUNT
            || serde_json::to_vec(journal).is_ok_and(|raw| raw.len() > BYTES))
    {
        journal.receipts.remove(0);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::notifications::ReceiptState;
    fn receipt(event: String) -> Receipt {
        Receipt {
            runtime: "r".repeat(128),
            principal: "人".repeat(85),
            event_id: event,
            state: ReceiptState::Unknown,
        }
    }
    #[test]
    fn dedup_is_bounded_by_encoded_bytes_as_well_as_count_without_changing_identity() {
        let mut journal = Journal::default();
        for i in 0..100 {
            retain(&mut journal, receipt(format!("{i}:{}", "Ω".repeat(60))));
        }
        assert!(valid(&journal));
        assert!(journal.receipts.len() < COUNT);
        assert!(serde_json::to_vec(&journal).unwrap().len() <= BYTES);
        assert_eq!(
            journal.receipts.last().unwrap().event_id,
            format!("99:{}", "Ω".repeat(60))
        );
        assert!(journal
            .receipts
            .iter()
            .all(|r| r.state == ReceiptState::Unknown));
    }
    #[test]
    fn duplicate_invalid_or_control_identities_do_not_become_new_attempts() {
        let mut journal = Journal {
            receipts: vec![receipt("exact:Ω".into())],
            ..Default::default()
        };
        assert!(valid(&journal));
        journal.receipts.push(journal.receipts[0].clone());
        assert!(!valid(&journal));
        journal.receipts.pop();
        journal.receipts[0].principal.clear();
        assert!(!valid(&journal));
        journal.receipts[0].principal = "owner\r\nother".into();
        assert!(!valid(&journal));
    }
    #[test]
    fn durable_watermarks_survive_detail_eviction_and_never_evict_a_live_recipient() {
        let mut journal = Journal::default();
        for cursor in 1..=100 {
            claim(&mut journal, "runtime", "owner", cursor).unwrap();
            retain(
                &mut journal,
                Receipt {
                    runtime: "runtime".into(),
                    principal: "owner".into(),
                    event_id: format!("event:{cursor}"),
                    state: ReceiptState::Unknown,
                },
            );
        }
        assert_eq!(journal.receipts.len(), COUNT);
        assert!(!journal.receipts.iter().any(|r| r.event_id == "event:1"));
        let raw = serde_json::to_string(&journal).unwrap();
        let restored: Journal = serde_json::from_str(&raw).unwrap();
        assert_eq!(through(&restored, "runtime", "owner"), Some(100));
        assert!(1 <= through(&restored, "runtime", "owner").unwrap());
        for i in 1..SCOPES {
            claim(&mut journal, &format!("runtime:{i}"), "owner", 1).unwrap();
        }
        assert!(claim(&mut journal, "one-too-many", "owner", 1).is_err());
        assert_eq!(through(&journal, "runtime", "owner"), Some(100));
        assert!(valid(&journal));
    }
}
