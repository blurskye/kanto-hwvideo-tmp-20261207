//! Provider/runtime selection state: persisted selection, effective runtime,
//! connected accounts and the model catalog projections they authorize.
use crate::models::AppState;
use kanto_contracts::providers::accounts::ProviderAccountView;

#[derive(Clone, PartialEq)]
pub(crate) enum PersistedRuntimeSelection {
    Loading,
    SetupRequired,
    Unauthorized,
    Ready {
        accounts: Vec<kanto_contracts::providers::accounts::ProviderAccountView>,
        models: Vec<kanto_contracts::providers::catalog::CatalogModelView>,
        usage: Option<kanto_contracts::providers::usage::ProviderUsageView>,
    },
}

#[derive(Clone, PartialEq)]
pub(crate) struct RuntimeState {
    pub(crate) selection_epoch: crate::features::draft::Edit,
    pub(crate) selected_agent_id: String,
    pub(crate) provider: String,
    pub(crate) selected_model: String,
    pub(crate) model_override: Option<String>,
    /// Saved selection intent, never a fabricated provider/catalog row.
    pub(crate) model_selection: Option<kanto_contracts::providers::pools::ModelSelection>,
    pub(crate) pool_label: Option<String>,
    pub(crate) selected_thinking_variant: ThinkingVariant,
    pub(crate) thinking_override: Option<ThinkingVariant>,
    pub(crate) speed_override: Option<kanto_contracts::providers::SpeedVariant>,
    /// Open runtime picker, if any. Navigation state for provider/agent/model
    /// choices lives with the runtime selection it edits.
    pub(crate) picker: Option<RuntimePickerView>,
}

impl RuntimeState {
    pub(crate) fn set_model_override(&mut self, _provider: &str, model: String) {
        self.selection_epoch = Default::default();
        self.model_selection = None;
        self.pool_label = None;
        self.selected_model = model.clone();
        self.model_override = Some(model.clone());
        // Speed is a per-model capability; a new model starts at its default.
        self.speed_override = None;
        let previous_thinking = self
            .thinking_override
            .unwrap_or(self.selected_thinking_variant);
        let valid_thinking = previous_thinking; // Preserve explicit unavailable pins.
        self.selected_thinking_variant = valid_thinking;
        if self.thinking_override.is_some() {
            self.thinking_override = Some(valid_thinking);
        }
    }

    pub(crate) fn select_pool(
        &mut self,
        selection: kanto_contracts::providers::pools::ModelSelection,
        label: String,
    ) {
        if !matches!(
            selection,
            kanto_contracts::providers::pools::ModelSelection::PoolAlias { .. }
        ) {
            return;
        }
        self.selection_epoch = Default::default();
        self.model_selection = Some(selection);
        self.pool_label = Some(label);
        // No silently requested paid priority from an earlier direct model.
        self.speed_override = None;
    }

    pub(crate) fn set_speed_override(&mut self, variant: kanto_contracts::providers::SpeedVariant) {
        self.selection_epoch = Default::default();
        self.speed_override = Some(variant);
    }

    pub(crate) fn set_thinking_override(&mut self, variant: ThinkingVariant) {
        self.selection_epoch = Default::default();
        self.selected_thinking_variant = variant;
        self.thinking_override = Some(variant);
    }
}

impl Default for RuntimeState {
    fn default() -> Self {
        let provider = kanto_contracts::providers::inventory::default_provider();
        Self {
            selection_epoch: Default::default(),
            selected_agent_id: String::new(),
            provider: provider.id.to_owned(),
            selected_model: String::new(),
            model_override: None,
            model_selection: None,
            pool_label: None,
            selected_thinking_variant: ThinkingVariant::Default,
            thinking_override: None,
            speed_override: None,
            picker: None,
        }
    }
}

#[derive(Clone, PartialEq, Default)]
pub(crate) struct AuthStore {
    pub(crate) principal_id: Option<String>,
    pub(crate) username: Option<String>,
    pub(crate) binding: Option<kanto_contracts::identity::SessionBinding>,
    /// Only a freshly verified exact paired mount can publish this metadata.
    /// Saved bootstrap/profile bytes cannot construct it or restore grants.
    pub(crate) paired_owner: Option<crate::features::session::VerifiedPairedOwner>,
    pub(crate) selection_epoch: crate::features::draft::Edit,
    pub(crate) active_account_id: Option<String>,
    pub(crate) accounts: Vec<ProviderAccount>,
}

impl AuthStore {
    pub(crate) fn owner_identity(&self) -> Option<crate::features::session::OwnerIdentity> {
        let owner = match (&self.binding, &self.paired_owner) {
            (Some(binding), None) => binding.clone().into(),
            (None, Some(paired)) => paired.clone().into(),
            _ => return None,
        };
        crate::features::session::OwnerIdentity::is_valid(&owner).then_some(owner)
    }
    /// Composition calls only after exact session/root reply validation. Names,
    /// ResourceContext and cached bootstrap are not accepted by this seam.
    pub(crate) fn set_paired_owner(
        &mut self,
        owner: crate::features::session::VerifiedPairedOwner,
    ) {
        let identity: crate::features::session::OwnerIdentity = owner.clone().into();
        self.binding = None;
        self.principal_id = Some(identity.principal_id);
        self.paired_owner = Some(owner);
        self.selection_epoch = Default::default();
    }
    pub(crate) fn clear_owner_identity(&mut self) {
        self.binding = None;
        self.paired_owner = None;
        self.selection_epoch = Default::default();
    }
    pub(crate) fn select_provider(&mut self, provider: &str, changed: bool) {
        self.selection_epoch = Default::default();
        let ready =
            |account: &&ProviderAccount| account.provider_id == provider && account.usable();
        // A removed or signed-out account stops being the selection.
        let kept = self
            .active_account_id
            .as_ref()
            .is_some_and(|id| self.accounts.iter().filter(ready).any(|a| &a.id == id));
        if !changed && kept {
            return;
        }
        let mut ready = self.accounts.iter().filter(ready);
        let first = ready.next().map(|account| account.id.clone());
        self.active_account_id = if ready.next().is_none() { first } else { None };
    }
}

pub(crate) use kanto_contracts::providers::ThinkingVariant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuntimePickerView {
    Project,
    Agent,
    Model,
    Variant,
    Speed,
    Worktree,
}

#[derive(Clone, PartialEq)]
pub(crate) struct ProviderAccount {
    pub(crate) id: String,
    pub(crate) provider_id: String,
    pub(crate) label: String,
    pub(crate) credential_present: bool,
    pub(crate) status: ProviderAccountStatus,
    /// Signed-in email and plan, when the provider reported them.
    pub(crate) detail: Option<String>,
    /// The connection method and region the account was saved with. Empty means the default method.
    pub(crate) method: String,
    pub(crate) region: String,
}

impl ProviderAccount {
    pub(crate) fn usable(&self) -> bool {
        self.status == ProviderAccountStatus::Ready && self.credential_present
    }
}

pub(crate) use kanto_frontend_shared::presentation::provider_accounts::AccountStatus as ProviderAccountStatus;

/// The account a send needs to sign in to again: the provider it runs on,
/// named for people, and the saved account to open (none when no account for
/// it is saved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SignIn {
    pub(crate) provider_id: String,
    pub(crate) provider_label: String,
    pub(crate) account_id: Option<String>,
}

impl SignIn {
    /// "<Provider> is signed out", the transcript's line under the message.
    pub(crate) fn line(&self) -> String {
        format!("{} is signed out", self.provider_label)
    }

    /// Settings › Providers at that account, or the list when none is saved.
    pub(crate) fn route(&self) -> crate::routes::AppRoute {
        match &self.account_id {
            Some(item) => crate::routes::AppRoute::SettingsDetail {
                section: "providers".into(),
                item: item.clone(),
            },
            None => crate::routes::AppRoute::SettingsSection {
                section: "providers".into(),
            },
        }
    }
}

impl From<&kanto_client::connection::ProviderSignInRequired> for SignIn {
    fn from(refusal: &kanto_client::connection::ProviderSignInRequired) -> Self {
        Self {
            provider_id: refusal.provider_id.clone(),
            provider_label: refusal.provider_label.clone(),
            account_id: Some(refusal.account_id.clone()).filter(|id| !id.is_empty()),
        }
    }
}

impl From<&kanto_contracts::conversations::transcript::SignedOutSend> for SignIn {
    fn from(kept: &kanto_contracts::conversations::transcript::SignedOutSend) -> Self {
        Self {
            provider_id: kept.provider_id.clone(),
            provider_label: kept.provider_label.clone(),
            account_id: Some(kept.account_id.clone()).filter(|id| !id.is_empty()),
        }
    }
}

/// The sign-in a send to `provider` needs when no account for it can run.
/// `None` while an account can run, or before any provider is chosen. A
/// provider id that no longer resolves is named by its account's label.
pub(crate) fn signed_out(accounts: &[ProviderAccount], provider: &str) -> Option<SignIn> {
    if provider.is_empty() {
        return None;
    }
    let known = kanto_contracts::providers::inventory::find_provider(provider);
    // A provider that needs no key runs on any ready account.
    let keyless = known.is_some_and(|p| !p.requires_credential);
    let mut saved = accounts.iter().filter(|a| a.provider_id == provider);
    if saved
        .clone()
        .any(|a| a.usable() || (keyless && a.status == ProviderAccountStatus::Ready))
    {
        return None;
    }
    let account = saved.next();
    let provider_label = known
        .map(|p| p.label.to_owned())
        .or_else(|| account.map(|a| a.label.clone()).filter(|l| !l.is_empty()))
        .unwrap_or_else(|| provider.to_owned());
    Some(SignIn {
        provider_id: provider.to_owned(),
        provider_label,
        account_id: account.map(|a| a.id.clone()),
    })
}

pub(crate) fn thinking_options_for_model(
    app: &AppState,
    provider: &str,
    model: &str,
) -> Vec<kanto_contracts::providers::metadata::ThinkingOption> {
    let Some(reasoning) = app
        .catalog_for(provider)
        .and_then(|models| models.iter().find(|m| m.id == model))
        .and_then(|model| model.capabilities.reasoning.value())
        .cloned()
        .filter(|reasoning| reasoning.supported && reasoning.wire_format.value().is_some())
    else {
        return Vec::new();
    };
    std::iter::once(ThinkingVariant::Default)
        .chain(reasoning.variants.iter().copied())
        .enumerate()
        .map(
            |(index, variant)| kanto_contracts::providers::metadata::ThinkingOption {
                variant,
                label: variant.label(),
                sort_order: index as i64,
            },
        )
        .collect()
}

pub(crate) fn provider_account_from_auth(auth: ProviderAccountView) -> ProviderAccount {
    let status = kanto_frontend_shared::presentation::provider_accounts::account_status(&auth);
    let detail = kanto_frontend_shared::presentation::provider_accounts::account_detail(&auth);
    ProviderAccount {
        detail,
        method: auth.method,
        region: auth.region,
        id: auth.id,
        provider_id: auth.provider_id,
        label: auth.label,
        credential_present: auth.credential_present,
        status,
    }
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;

    fn account(id: &str, provider: &str, label: &str, usable: bool) -> ProviderAccount {
        ProviderAccount {
            id: id.into(),
            provider_id: provider.into(),
            label: label.into(),
            credential_present: usable,
            status: if usable {
                ProviderAccountStatus::Ready
            } else {
                ProviderAccountStatus::Unavailable
            },
            detail: None,
            method: String::new(),
            region: String::new(),
        }
    }

    fn sign_in(provider: &str, label: &str, account: Option<&str>) -> SignIn {
        SignIn {
            provider_id: provider.into(),
            provider_label: label.into(),
            account_id: account.map(Into::into),
        }
    }

    #[test]
    fn a_send_names_the_signed_out_provider_and_opens_its_account() {
        let label = kanto_contracts::providers::inventory::find_provider("openai")
            .unwrap()
            .label;
        assert_eq!(signed_out(&[], ""), None);
        assert_eq!(
            signed_out(&[account("a1", "openai", "Work", true)], "openai"),
            None
        );
        // One usable account is enough, even next to a signed-out one.
        assert_eq!(
            signed_out(
                &[
                    account("a1", "openai", "Work", false),
                    account("a2", "openai", "Home", true)
                ],
                "openai"
            ),
            None
        );
        let out = signed_out(&[account("a1", "openai", "Work", false)], "openai").unwrap();
        assert_eq!(out, sign_in("openai", label, Some("a1")));
        assert_eq!(out.line(), format!("{label} is signed out"));
        assert_eq!(
            out.route(),
            crate::routes::AppRoute::SettingsDetail {
                section: "providers".into(),
                item: "a1".into()
            }
        );
        let none = signed_out(&[], "openai").unwrap();
        assert_eq!(none, sign_in("openai", label, None));
        assert_eq!(
            none.route(),
            crate::routes::AppRoute::SettingsSection {
                section: "providers".into()
            }
        );
        // A provider id that no longer resolves is named by its account.
        assert_eq!(
            signed_out(
                &[account("a9", "gone-provider", "Old key", false)],
                "gone-provider"
            ),
            Some(sign_in("gone-provider", "Old key", Some("a9")))
        );
    }

    #[test]
    fn the_runtime_refusal_names_the_account_it_refused() {
        let refusal = kanto_client::connection::ProviderSignInRequired {
            provider_id: "anthropic".into(),
            account_id: "acct-7".into(),
            provider_label: "Anthropic".into(),
            saved: None,
        };
        assert_eq!(
            SignIn::from(&refusal),
            sign_in("anthropic", "Anthropic", Some("acct-7"))
        );
        assert_eq!(SignIn::from(&refusal).line(), "Anthropic is signed out");
    }
}
