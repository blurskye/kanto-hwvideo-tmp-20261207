//! The rules that pick a provider and its account for a chat. The web and the native app both
//! use these, so a fresh install starts on the same provider, account and model in each.

use kanto_contracts::providers::accounts::ProviderAccountView;
use kanto_contracts::providers::inventory;

/// An account whose models can be used without more setup.
pub fn is_ready(account: &ProviderAccountView) -> bool {
    account.is_ready()
}

/// The account a provider's models are read through: its only ready account. With none, or
/// several, nothing is picked on the user's behalf.
pub fn ready_account(accounts: &[ProviderAccountView]) -> Option<&ProviderAccountView> {
    let mut ready = accounts.iter().filter(|account| is_ready(account));
    let first = ready.next()?;
    ready.next().is_none().then_some(first)
}

/// The provider a chat starts with when the daemon stores no default: the default provider when
/// it has a ready account, else the first provider that has one, else the default provider.
/// `accounts` lists the accounts of every provider, in inventory order.
pub fn starting_provider(accounts: &[ProviderAccountView]) -> String {
    let default = inventory::default_provider().id;
    let ready: Vec<&ProviderAccountView> = accounts
        .iter()
        .filter(|account| is_ready(account))
        .collect();
    ready
        .iter()
        .find(|account| account.provider_id == default)
        .or_else(|| ready.first())
        .map_or_else(|| default.to_owned(), |account| account.provider_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(
        provider: &str,
        id: &str,
        enabled: bool,
        credential_present: bool,
        claim_required: bool,
    ) -> ProviderAccountView {
        ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(1),
            operation_id: None,
            claim_required,
            id: id.into(),
            provider_id: provider.into(),
            label: id.into(),
            enabled,
            credential_present,
            signed_in_as: None,
            plan: None,
        }
    }

    #[test]
    fn only_a_single_ready_account_is_picked() {
        let one = [
            account("openai", "a", true, true, false),
            account("openai", "b", false, true, false),
        ];
        assert_eq!(ready_account(&one).map(|a| a.id.as_str()), Some("a"));
        let two = [
            account("openai", "a", true, true, false),
            account("openai", "b", true, true, false),
        ];
        assert!(ready_account(&two).is_none());
        let claim = [account("openai", "a", true, true, true)];
        assert!(ready_account(&claim).is_none());
        let no_credential = [account("openai", "a", true, false, false)];
        assert!(ready_account(&no_credential).is_none());
    }

    #[test]
    fn starting_provider_prefers_the_default_then_the_first_connected() {
        let default = inventory::default_provider().id;
        let codex = account("openai", "codex", true, true, false);
        assert_eq!(starting_provider(std::slice::from_ref(&codex)), "openai");
        let default_ready = account(default, "zen", true, true, false);
        assert_eq!(starting_provider(&[codex.clone(), default_ready]), default);
        let unready = account("openai", "codex", true, false, false);
        assert_eq!(starting_provider(&[unready]), default);
        assert_eq!(starting_provider(&[]), default);
    }
}
