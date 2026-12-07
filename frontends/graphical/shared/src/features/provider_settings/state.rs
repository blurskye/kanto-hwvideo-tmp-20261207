//! Protected mounted form and retained intent. Equal bytes after A-B-A or IME
//! completion do not acknowledge a newer draft. Never Debug/serialize secrets.
use super::*;
use crate::features::connections::new_account_operation_id;
use crate::features::{
    draft::{Activity, Edit},
    run_view::Source,
};
use kanto_contracts::providers::accounts::*;

/// Unsaved Add-provider drafts stay with the provider and method that own the key.
#[derive(Default)]
pub(super) struct CredentialDrafts(std::collections::BTreeMap<String, AccountDraft>);

impl CredentialDrafts {
    pub fn switch(&mut self, current: &mut AccountDraft, provider: &str) {
        if current.provider == provider {
            return;
        }
        let next = self.0.remove(provider).unwrap_or_else(|| {
            let mut draft = AccountDraft {
                enabled: true,
                source: current.source.clone(),
                ..Default::default()
            };
            draft.choose_provider(provider);
            draft
        });
        let previous = std::mem::replace(current, next);
        self.0.insert(previous.provider.clone(), previous);
        current.edited();
    }
}

#[derive(Default)]
pub(super) struct AccountDraft {
    pub id: String,
    pub provider: String,
    /// The connection method and region. A new connection starts with the default method; an
    /// existing account keeps what it was saved with.
    pub method: String,
    pub region: String,
    pub label: String,
    pub baseline_label: String,
    pub secret: String,
    pub enabled: bool,
    pub revision: Option<i64>,
    pub activity: Activity,
    pub uncertain: bool,
    pub confirmed: bool,
    pub source: Option<Source>,
    pub connect_operation: Option<(String, Edit)>,
    pub oauth_id: Option<String>,
    pub oauth_edit: Option<Edit>,
    /// The sign-in method picked in the dialog; the provider's default until then.
    pub flow: Option<OAuthFlow>,
    pub metadata_operation: Option<(UpdateProviderAccountRequest, Edit)>,
}
impl AccountDraft {
    pub fn existing(account: &ProviderAccount) -> Self {
        Self {
            id: account.id.clone(),
            provider: account.provider_id.clone(),
            method: account.method.clone(),
            region: account.region.clone(),
            label: account.label.clone(),
            baseline_label: account.label.clone(),
            enabled: account.status != ProviderAccountStatus::Disabled,
            ..Default::default()
        }
    }
    pub fn scope_current(&self) -> bool {
        self.source.as_ref().is_some_and(Source::current)
    }
    pub fn retained(&self) -> bool {
        self.connect_operation.is_some()
            || self.metadata_operation.is_some()
            || self.oauth_id.is_some()
    }
    pub fn dirty(&self) -> bool {
        self.id.is_empty() || self.label != self.baseline_label || !self.secret.is_empty()
    }
    pub fn edited(&mut self) {
        self.activity.edited();
    }
    pub fn begin_connect(&mut self) -> Option<ConnectProviderAccountRequest> {
        if self.uncertain
            || self.retained()
            || self.activity.composing
            || (!self.id.is_empty() && self.revision.is_none())
        {
            return None;
        }
        let operation_id = new_account_operation_id().ok()?;
        self.confirmed = false;
        self.connect_operation = Some((operation_id.clone(), self.activity.edit.clone()));
        Some(ConnectProviderAccountRequest {
            region: self.region.clone(),
            method: self.method.clone(),
            operation_id,
            expected_revision: self.revision,
            id: self.id.clone(),
            provider_id: self.provider.clone(),
            label: self.label.clone(),
            credential: self.secret.clone(),
        })
    }
    pub fn metadata(&self) -> Option<UpdateProviderAccountRequest> {
        Some(UpdateProviderAccountRequest {
            region: self.region.clone(),
            method: self.method.clone(),
            operation_id: self
                .metadata_operation
                .as_ref()
                .map(|(r, _)| r.operation_id.clone())
                .unwrap_or_default(),
            expected_revision: self.revision?,
            id: self.id.clone(),
            provider_id: self.provider.clone(),
            label: self.label.clone(),
            enabled: self.enabled,
        })
    }
    pub fn begin_metadata(&mut self) -> Option<UpdateProviderAccountRequest> {
        if self.uncertain || self.retained() || self.activity.composing {
            return None;
        }
        let mut request = self.metadata()?;
        request.operation_id = new_account_operation_id().ok()?;
        self.confirmed = false;
        self.metadata_operation = Some((request.clone(), self.activity.edit.clone()));
        Some(request)
    }
    pub fn acknowledges(&self, view: &ProviderAccountView) -> bool {
        self.connect_operation.as_ref().is_some_and(|(id, edit)| {
            view.operation_id.as_ref() == Some(id)
                && self.activity.accepts(edit)
                && view.provider_id == self.provider
                && view.label == self.label
                && (self.id.is_empty() || self.id == view.id)
                && view
                    .revision
                    .is_some_and(|r| self.revision.is_none_or(|old| r > old))
        })
    }
    pub fn acknowledges_metadata(&self, view: &ProviderAccountView) -> bool {
        self.metadata_operation
            .as_ref()
            .is_some_and(|(request, edit)| {
                self.activity.accepts(edit)
                    && view.operation_id.as_deref() == Some(request.operation_id.as_str())
                    && view.id == request.id
                    && view.provider_id == request.provider_id
                    && view.revision == request.expected_revision.checked_add(1)
                    && view.label == request.label
                    && view.enabled == request.enabled
            })
    }
    /// A new connection for this company, starting with its default method.
    pub fn adding(provider: &str, source: Source) -> Self {
        let mut draft = Self {
            enabled: true,
            source: Some(source),
            ..Default::default()
        };
        draft.choose_provider(provider);
        draft
    }
    /// Picks the company. Its default method and that method's first region start the
    /// connection, and an earlier method or flow does not carry over.
    pub fn choose_provider(&mut self, provider: &str) {
        let method = find_provider(provider).map(|p| p.default_method());
        self.provider = provider.to_owned();
        self.method = method.map_or("", |m| m.id).to_owned();
        self.region = method.map_or("", default_region).to_owned();
        self.flow = None;
    }
    /// The method this draft connects with: the one picked, or the company's default.
    pub fn method_spec(&self) -> Option<&'static ConnectionMethod> {
        find_method(&self.provider, &self.method)
    }
    /// Picks another method of the same company, with its first region. A saved account keeps its
    /// own method, and a started sign-in keeps the one it began with.
    pub fn choose_method(&mut self, method: &str) -> bool {
        if !self.id.is_empty() || self.retained() {
            return false;
        }
        let Some(found) = find_method(&self.provider, method) else {
            return false;
        };
        if self.method == found.id {
            return false;
        }
        // A key typed for one method is never sent to another.
        self.secret.clear();
        self.method = found.id.to_owned();
        self.region = default_region(found).to_owned();
        self.flow = None;
        true
    }
    /// Picks one of the method's regions.
    pub fn choose_region(&mut self, region: &str) -> bool {
        if !self.id.is_empty()
            || self.retained()
            || !self
                .method_spec()
                .is_some_and(|m| region_choices(m).iter().any(|r| r.id == region))
        {
            return false;
        }
        if self.region == region {
            return false;
        }
        self.secret.clear();
        self.region = region.to_owned();
        true
    }
    pub fn oauth_flow(&self) -> OAuthFlow {
        self.flow
            .unwrap_or_else(|| default_oauth_flow(&self.provider, &self.method))
    }
    /// The method the sign-in starts with, always named so the server never has to guess.
    pub fn oauth_method(&self) -> &'static str {
        self.method_spec().map_or("", |m| m.id)
    }
    /// Picks the sign-in flow. The method of a sign-in already started stays.
    pub fn choose_flow(&mut self, flow: OAuthFlow) -> bool {
        let supported = self
            .method_spec()
            .is_some_and(|m| m.auth.supports_oauth_flow(flow));
        if !supported || self.retained() {
            return false;
        }
        self.flow = Some(flow);
        true
    }
    /// Starts a sign-in: a new account, or signing a saved one in again once
    /// its current version is known.
    pub fn begin_oauth(&mut self) -> Option<String> {
        if self.uncertain
            || (!self.id.is_empty() && self.revision.is_none())
            || self.retained()
            || self.activity.composing
        {
            return None;
        }
        let id = new_account_operation_id().ok()?;
        self.confirmed = false;
        self.oauth_id = Some(id.clone());
        self.oauth_edit = Some(self.activity.edit.clone());
        Some(id)
    }
    /// The saved account a sign-in renews, at the version it was read at;
    /// `None` for a new account.
    pub fn oauth_target(&self) -> Option<OAuthTarget> {
        (!self.id.is_empty()).then(|| OAuthTarget {
            account_id: self.id.clone(),
            expected_revision: self.revision.unwrap_or_default(),
        })
    }
    /// Capture the exact typed read BEFORE await; never re-send Connect/Update.
    pub fn original_status(
        &self,
    ) -> Option<
        impl std::future::Future<
                Output = Result<AccountOperationView, kanto_client::connection::ClientError>,
            > + 'static,
    > {
        let source = self.source.clone()?;
        let id = if let Some((id, _)) = &self.connect_operation {
            format!("credential-edit:{id}")
        } else {
            format!(
                "account-metadata:{}",
                self.metadata_operation.as_ref()?.0.operation_id
            )
        };
        Some(crate::features::connections::read_account_operation(
            source, id,
        ))
    }
    pub fn original_oauth_status(
        &self,
    ) -> Option<
        impl std::future::Future<
                Output = Result<OAuthAttemptView, kanto_client::connection::ClientError>,
            > + 'static,
    > {
        Some(crate::features::connections::read_oauth_status(
            self.source.clone()?,
            self.oauth_id.clone()?,
        ))
    }
    /// An exact known receipt releases only the original pointer, never newer
    /// text or its edit/IME identity. Unknown/malformed outcomes stay retained.
    /// Caller must freshly verify the typed read owner before invoking this.
    pub fn reconcile_account(
        &mut self,
        receipt: &AccountOperationView,
        view: &ProviderAccountView,
    ) -> bool {
        let (id, edit, kind, expected, account) = if let Some((id, edit)) = &self.connect_operation
        {
            (
                format!("credential-edit:{id}"),
                edit.clone(),
                AccountOperationKind::CredentialReplacement,
                self.revision,
                self.id.clone(),
            )
        } else if let Some((request, edit)) = &self.metadata_operation {
            (
                format!("account-metadata:{}", request.operation_id),
                edit.clone(),
                AccountOperationKind::MetadataUpdate,
                Some(request.expected_revision),
                request.id.clone(),
            )
        } else {
            return false;
        };
        if receipt.id != id
            || receipt.kind != kind
            || receipt.status != "connected"
            || receipt.provider_id != self.provider
            || view.provider_id != self.provider
            || view.id.is_empty()
            || receipt.account_id.as_ref() != Some(&view.id)
            || (!account.is_empty() && account != view.id)
            || view.claim_required
            || !view
                .revision
                .is_some_and(|r| r >= 0 && expected.is_none_or(|old| r > old))
        {
            return false;
        }
        let untouched =
            self.source.as_ref().is_some_and(Source::current) && self.activity.accepts(&edit);
        self.id = view.id.clone();
        self.revision = view.revision;
        self.baseline_label = view.label.clone();
        if untouched {
            self.secret.clear();
            self.enabled = view.enabled;
        }
        self.connect_operation = None;
        self.metadata_operation = None;
        self.uncertain = false;
        self.confirmed = true;
        true
    }
    pub fn release_failed_account(&mut self, receipt: &AccountOperationView) -> bool {
        let matches = self.connect_operation.as_ref().is_some_and(|(id, _)| {
            receipt.id == format!("credential-edit:{id}")
                && receipt.kind == AccountOperationKind::CredentialReplacement
        }) || self
            .metadata_operation
            .as_ref()
            .is_some_and(|(request, _)| {
                receipt.id == format!("account-metadata:{}", request.operation_id)
                    && receipt.kind == AccountOperationKind::MetadataUpdate
            });
        if !matches
            || receipt.provider_id != self.provider
            || receipt.status != "failed"
            || !self.id.is_empty() && receipt.account_id.as_ref() != Some(&self.id)
        {
            return false;
        }
        self.connect_operation = None;
        self.metadata_operation = None;
        self.uncertain = false;
        true
    }
    /// A sign-in that failed or expired is over; the user may start another.
    pub fn release_ended_oauth(&mut self, receipt: &OAuthAttemptView) -> bool {
        self.release_oauth(receipt, &["failed", "expired"])
    }
    /// A sign-in still waiting for the browser or the device code may be
    /// replaced by a new one; the runtime ends the old one.
    pub fn release_waiting_oauth(&mut self, receipt: &OAuthAttemptView) -> bool {
        self.release_oauth(
            receipt,
            &["browser_authorization_required", "device_code_required"],
        )
    }
    fn release_oauth(&mut self, receipt: &OAuthAttemptView, statuses: &[&str]) -> bool {
        if self.oauth_id.as_ref() != Some(&receipt.id)
            || receipt.provider_id != self.provider
            || !statuses.contains(&receipt.status.as_str())
        {
            return false;
        }
        self.oauth_id = None;
        self.oauth_edit = None;
        self.uncertain = false;
        true
    }
    /// OAuth status alone is not an account or permission grant. Only its exact
    /// allocated row settles the saved attempt; OAuth never consumes API-key input.
    pub fn reconcile_oauth(
        &mut self,
        receipt: &OAuthAttemptView,
        view: &ProviderAccountView,
    ) -> bool {
        if self.oauth_id.as_ref() != Some(&receipt.id)
            || receipt.provider_id != self.provider
            || receipt.status != "connected"
            || receipt.account_id.as_ref() != Some(&view.id)
            || view.provider_id != self.provider
            || view.id.is_empty()
            || (!self.id.is_empty() && self.id != view.id)
            || view.claim_required
            || !view.revision.is_some_and(|r| r >= 0)
        {
            return false;
        }
        self.id = view.id.clone();
        self.revision = view.revision;
        self.baseline_label = view.label.clone();
        if self.source.as_ref().is_some_and(Source::current)
            && self
                .oauth_edit
                .as_ref()
                .is_some_and(|edit| self.activity.accepts(edit))
        {
            self.enabled = view.enabled;
        }
        self.oauth_id = None;
        self.oauth_edit = None;
        self.uncertain = false;
        self.confirmed = true;
        true
    }
    /// DELIBERATE post-reconciliation gesture only. This creates next-intent
    /// custody under the existing current Source, never re-admits the old effect.
    /// An ACK/status callback must not call this automatically.
    pub fn resume_confirmed_input(&mut self, source: Source) -> bool {
        if !self.confirmed
            || self.retained()
            || self.uncertain
            || self.activity.composing
            || !source.current()
        {
            return false;
        }
        let Some(original) = self.source.as_ref().and_then(Source::identity) else {
            return false;
        };
        if !source.identity().is_some_and(|now| {
            now.is_valid()
                && original.is_valid()
                && now.runtime_id == original.runtime_id
                && now.principal_id == original.principal_id
        }) {
            return false;
        }
        self.source = Some(source);
        true
    }
}

use kanto_contracts::providers::{inventory::find_provider, metadata::ConnectionMethod};
pub(super) use kanto_frontend_shared::presentation::connection_methods::{
    default_region, find_method, method_kind, region_choices, ConfirmedMethods, MethodKind,
};
pub(super) use kanto_frontend_shared::presentation::provider_accounts::{
    blocks_connection, default_oauth_flow,
};

#[derive(Clone)]
pub(crate) struct RetainedRefresh {
    pub request: RefreshProviderAccountRequest,
    pub source: Source,
    pub confirmed: bool,
}
pub(crate) type Refreshes = std::collections::BTreeMap<(String, String), RetainedRefresh>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credential_drafts_are_provider_local_and_do_not_require_global_state() {
        let mut drafts = CredentialDrafts::default();
        let mut draft = AccountDraft::default();
        draft.choose_provider("zai");
        assert!(draft.choose_method("coding_plan"));
        let region = region_choices(draft.method_spec().unwrap())[1].id;
        assert!(draft.choose_region(region));
        draft.label = "A".into();
        draft.secret = "synthetic-a".into();
        drafts.switch(&mut draft, "openai");
        assert!(draft.label.is_empty() && draft.secret.is_empty());
        draft.label = "B".into();
        draft.secret = "synthetic-b".into();
        drafts.switch(&mut draft, "zai");
        assert_eq!((&*draft.label, &*draft.secret), ("A", "synthetic-a"));
        assert_eq!((&*draft.method, &*draft.region), ("coding_plan", region));
        draft.secret = "new-a".into();
        drafts.switch(&mut draft, "openai");
        assert_eq!((&*draft.label, &*draft.secret), ("B", "synthetic-b"));
    }

    #[test]
    fn unknown_connect_does_not_mint_retry_and_old_ack_cannot_clear_equal_new_bytes() {
        let mut draft = AccountDraft {
            provider: "custom".into(),
            label: " 字\r\n\n".into(),
            secret: "protected\r\nvalue\n".into(),
            ..Default::default()
        };
        let request = draft.begin_connect().unwrap();
        assert_eq!(request.label, " 字\r\n\n");
        assert_eq!(request.credential, "protected\r\nvalue\n");
        let view = ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(2),
            operation_id: Some(request.operation_id.clone()),
            claim_required: false,
            id: "allocated".into(),
            provider_id: "custom".into(),
            label: request.label.clone(),
            enabled: true,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        };
        assert!(draft.acknowledges(&view));
        draft.edited(); // equal text after edit/Undo is NOT the original edit.
        assert!(!draft.acknowledges(&view));
        draft.uncertain = true;
        assert!(draft.begin_connect().is_none());
        assert_eq!(
            draft.connect_operation.as_ref().unwrap().0,
            request.operation_id
        );
        assert_eq!(draft.secret, "protected\r\nvalue\n");
    }
    #[test]
    fn retained_connect_cannot_be_bypassed_by_clearing_input_and_sending_metadata() {
        let mut draft = AccountDraft {
            id: "stable".into(),
            provider: "custom".into(),
            label: " 字\r\n".into(),
            revision: Some(7),
            ..Default::default()
        };
        let original = draft.begin_connect().unwrap();
        draft.secret.clear();
        draft.edited();
        assert!(draft.begin_metadata().is_none());
        assert_eq!(
            draft.connect_operation.as_ref().unwrap().0,
            original.operation_id
        );
        let mut metadata = AccountDraft {
            id: "stable".into(),
            provider: "custom".into(),
            label: " 字\r\n".into(),
            revision: Some(7),
            ..Default::default()
        };
        let request = metadata.begin_metadata().unwrap();
        assert!(metadata.begin_connect().is_none());
        let view = ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(8),
            operation_id: Some(request.operation_id),
            claim_required: false,
            id: "stable".into(),
            provider_id: "custom".into(),
            label: request.label,
            enabled: false,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        };
        assert!(metadata.acknowledges_metadata(&view));
        metadata.edited();
        assert!(!metadata.acknowledges_metadata(&view));
    }
    #[test]
    fn actual_revision_is_required_and_oauth_identity_retained_before_send() {
        let mut draft = AccountDraft {
            id: "stable".into(),
            provider: "custom".into(),
            enabled: false,
            ..Default::default()
        };
        assert!(draft.begin_connect().is_none());
        assert!(draft.metadata().is_none());
        draft.revision = Some(7);
        assert_eq!(draft.begin_connect().unwrap().expected_revision, Some(7));
        assert!(!draft.metadata().unwrap().enabled);
        let mut oauth = AccountDraft::default();
        let id = oauth.begin_oauth().unwrap();
        assert_eq!(oauth.oauth_target(), None);
        oauth.uncertain = true;
        assert!(oauth.begin_oauth().is_none());
        assert_eq!(oauth.oauth_id.as_deref(), Some(id.as_str()));
        // A saved account signs in again only at a known version.
        let mut saved = AccountDraft {
            id: "account-1".into(),
            ..Default::default()
        };
        assert!(saved.begin_oauth().is_none());
        saved.revision = Some(4);
        assert!(saved.begin_oauth().is_some());
        assert_eq!(
            saved.oauth_target(),
            Some(OAuthTarget {
                account_id: "account-1".into(),
                expected_revision: 4
            })
        );
    }
    #[test]
    fn chosen_sign_in_flow_is_kept_until_a_sign_in_starts_and_unsupported_flows_are_refused() {
        let mut draft = AccountDraft {
            provider: "claude".into(),
            ..Default::default()
        };
        assert_eq!(draft.oauth_method(), "claude_code");
        assert_eq!(draft.oauth_flow(), OAuthFlow::Browser);
        // Claude's sign-in offers only the browser flow.
        assert!(!draft.choose_flow(OAuthFlow::DeviceCode));
        assert!(draft.choose_flow(OAuthFlow::Browser));
        assert_eq!(draft.oauth_flow(), OAuthFlow::Browser);
        // Changing provider clears the choice back to that provider's default.
        draft.flow = None;
        assert_eq!(draft.oauth_flow(), OAuthFlow::Browser);
        let mut device = AccountDraft {
            provider: "github_copilot".into(),
            ..Default::default()
        };
        assert_eq!(device.oauth_flow(), OAuthFlow::DeviceCode);
        assert!(!device.choose_flow(OAuthFlow::Browser));
        let mut api_key = AccountDraft {
            provider: "custom".into(),
            ..Default::default()
        };
        assert!(!api_key.choose_flow(OAuthFlow::DeviceCode));
        draft.begin_oauth().unwrap();
        assert!(
            !draft.choose_flow(OAuthFlow::Browser),
            "the started sign-in keeps its method"
        );
        assert_eq!(draft.oauth_flow(), OAuthFlow::Browser);
    }
    #[test]
    fn a_new_connection_starts_with_the_default_method_and_can_pick_another() {
        let mut draft = AccountDraft::default();
        draft.choose_provider("claude");
        assert_eq!(draft.oauth_method(), "claude_code");
        assert!(draft.choose_method("api_key"));
        assert_eq!(draft.method, "api_key");
        assert_eq!(draft.method_spec().map(method_kind), Some(MethodKind::Key));
        assert!(
            !draft.choose_method("unlisted"),
            "an unknown method is refused"
        );
        assert_eq!(draft.method, "api_key");
        // A method with regions starts at the first and takes another of its own.
        draft.choose_provider("zai");
        assert!(draft.choose_method("coding_plan"));
        let regions = region_choices(draft.method_spec().unwrap());
        assert!(regions.len() > 1);
        assert_eq!(draft.region, regions[0].id);
        assert!(draft.choose_region(regions[1].id));
        assert!(!draft.choose_region("nowhere"));
        draft.secret = "synthetic-key".into();
        let request = draft.begin_connect().unwrap();
        assert_eq!(request.method, "coding_plan");
        assert_eq!(request.region, regions[1].id);
        // Picking the company again drops the earlier method.
        draft.connect_operation = None;
        draft.choose_provider("claude");
        assert_eq!(
            (draft.method.as_str(), draft.region.as_str()),
            ("claude_code", "")
        );
    }

    #[test]
    fn the_chosen_method_reaches_the_sign_in_and_its_flow() {
        let mut draft = AccountDraft::default();
        draft.choose_provider("openai");
        assert_eq!(draft.oauth_method(), "api_key");
        assert!(draft.choose_method("codex_signin"));
        assert_eq!(draft.oauth_method(), "codex_signin");
        assert_eq!(draft.oauth_flow(), OAuthFlow::Browser);
        assert!(draft.choose_flow(OAuthFlow::DeviceCode));
        // Changing the method clears the flow; a started sign-in keeps its method.
        assert!(draft.choose_method("api_key"));
        assert_eq!(draft.flow, None);
        assert!(draft.choose_method("codex_signin"));
        draft.begin_oauth().unwrap();
        assert!(!draft.choose_method("api_key"));
        assert_eq!(draft.oauth_method(), "codex_signin");
    }

    #[test]
    fn a_saved_account_keeps_its_stored_method_and_region() {
        let account = ProviderAccount {
            id: "stable".into(),
            provider_id: "zai".into(),
            label: "Work".into(),
            credential_present: true,
            status: ProviderAccountStatus::Ready,
            detail: None,
            method: "coding_plan".into(),
            region: "cn".into(),
        };
        let mut draft = AccountDraft::existing(&account);
        draft.revision = Some(3);
        // A saved account never picks another method here, and never falls back to the default.
        assert!(!draft.choose_method("api_key"));
        assert!(!draft.choose_region("global"));
        let metadata = draft.metadata().unwrap();
        assert_eq!(
            (metadata.method.as_str(), metadata.region.as_str()),
            ("coding_plan", "cn")
        );
        draft.secret = "replacement".into();
        let request = draft.begin_connect().unwrap();
        assert_eq!(
            (request.method.as_str(), request.region.as_str()),
            ("coding_plan", "cn")
        );
    }

    #[test]
    fn a_waiting_sign_in_can_be_replaced_and_does_not_block_a_new_one() {
        let mut draft = AccountDraft {
            provider: "openai".into(),
            ..Default::default()
        };
        let id = draft.begin_oauth().unwrap();
        draft.uncertain = true;
        let mut receipt = OAuthAttemptView {
            id,
            provider_id: "openai".into(),
            status: "outcome_unknown".into(),
            verification_uri: None,
            user_code: None,
            account_id: None,
            error: None,
        };
        assert!(
            !draft.release_waiting_oauth(&receipt),
            "an unconfirmed start stays retained"
        );
        receipt.status = "browser_authorization_required".into();
        assert!(draft.release_waiting_oauth(&receipt));
        assert!(draft.begin_oauth().is_some());
        let page = AccountOperationPage {
            has_more: false,
            operations: vec![AccountOperationView {
                kind: AccountOperationKind::OAuthSignIn,
                id: "oauth-abandoned".into(),
                provider_id: "openai".into(),
                account_id: None,
                status: "browser_authorization_required".into(),
                error: None,
            }],
        };
        assert!(!blocks_connection(&page, "openai", ""));
    }
    #[test]
    fn a_failed_or_expired_sign_in_releases_the_draft_to_start_again() {
        let mut draft = AccountDraft {
            provider: "openai".into(),
            ..Default::default()
        };
        let id = draft.begin_oauth().unwrap();
        draft.uncertain = true;
        let mut receipt = OAuthAttemptView {
            id: id.clone(),
            provider_id: "openai".into(),
            status: "device_code_required".into(),
            verification_uri: None,
            user_code: None,
            account_id: None,
            error: None,
        };
        assert!(
            !draft.release_ended_oauth(&receipt),
            "a pending sign-in stays retained"
        );
        receipt.status = "expired".into();
        receipt.id = "someone-else".into();
        assert!(
            !draft.release_ended_oauth(&receipt),
            "only the original attempt releases it"
        );
        receipt.id = id;
        assert!(draft.release_ended_oauth(&receipt));
        assert!(!draft.uncertain && !draft.retained());
        assert!(draft.begin_oauth().is_some());
    }
    #[derive(Default)]
    struct MountedProbe {
        app: Option<Signal<AppState>>,
        draft: Option<Signal<AccountDraft>>,
    }
    fn mounted_root(probe: std::rc::Rc<std::cell::RefCell<MountedProbe>>) -> Element {
        let app = use_signal(|| {
            let mut state = AppState::default();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "account-owner".into(),
                session_id: "b".repeat(64),
            });
            state.auth.principal_id = Some("account-owner".into());
            state
        });
        crate::features::authority_retirement::fixtures::provide(app);
        let draft = use_signal(|| AccountDraft {
            provider: "custom".into(),
            label: "字\r\n末\n".into(),
            secret: "write-only\r\n".into(),
            source: Some(crate::features::run_view::capture(app)),
            ..Default::default()
        });
        use_hook(|| {
            let mut p = probe.borrow_mut();
            p.app = Some(app);
            p.draft = Some(draft);
        });
        rsx! { Input { r#type: "password", value: draft.read().secret.clone() } }
    }
    #[test]
    fn mounted_draft_retains_exact_bytes_but_cannot_send_after_runtime_session_aba() {
        let probe = std::rc::Rc::new(std::cell::RefCell::new(MountedProbe::default()));
        let mut dom = VirtualDom::new_with_props(mounted_root, probe.clone());
        dom.rebuild_in_place();
        crate::features::authority_retirement::fixtures::settle(&mut dom);
        let mut app = probe.borrow().app.unwrap();
        let draft = probe.borrow().draft.unwrap();
        assert!(draft.peek().scope_current());
        let original = app.peek().auth.binding.clone();
        app.with_mut(|s| {
            s.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "b".repeat(32),
                principal_id: "other".into(),
                session_id: "b".repeat(64),
            });
            s.runtime.selection_epoch = Default::default();
        });
        app.with_mut(|s| {
            s.auth.binding = original;
            s.runtime.selection_epoch = Default::default();
        });
        dom.render_immediate_to_vec();
        assert!(!draft.peek().scope_current());
        assert_eq!(draft.peek().label, "字\r\n末\n");
        assert_eq!(draft.peek().secret, "write-only\r\n");
    }
    #[test]
    fn unknown_outcomes_do_not_block_new_connection_intent() {
        let mut page = AccountOperationPage {
            has_more: false,
            operations: vec![AccountOperationView {
                kind: AccountOperationKind::CredentialReplacement,
                id: "credential-edit:old".into(),
                provider_id: "custom".into(),
                account_id: Some("original".into()),
                status: "outcome_unknown".into(),
                error: None,
            }],
        };
        assert!(!blocks_connection(&page, "custom", "original"));
        assert!(!blocks_connection(&page, "custom", ""));
        assert!(!blocks_connection(&page, "other", "original"));
        page.has_more = true;
        assert!(!blocks_connection(&page, "other", "new"));
        page.operations[0].status = "in_progress".into();
        assert!(blocks_connection(&page, "custom", "original"));
    }
    #[test]
    fn known_original_receipt_releases_pointer_without_acknowledging_newer_secret_or_ime() {
        let mut draft = AccountDraft {
            provider: "custom".into(),
            label: "old".into(),
            secret: "original\r\n".into(),
            ..Default::default()
        };
        let request = draft.begin_connect().unwrap();
        draft.label = "newer 字\r\n\rlast\n".into();
        draft.secret = "newer protected\r\n".into();
        draft.activity.composition(true);
        draft.uncertain = true;
        let edit = draft.activity.edit.clone();
        let mut receipt = AccountOperationView {
            kind: AccountOperationKind::CredentialReplacement,
            id: format!("credential-edit:{}", request.operation_id),
            provider_id: "custom".into(),
            account_id: Some("allocated".into()),
            status: "outcome_unknown".into(),
            error: None,
        };
        let view = ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(2),
            operation_id: None,
            claim_required: false,
            id: "allocated".into(),
            provider_id: "custom".into(),
            label: "old".into(),
            enabled: true,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        };
        assert!(!draft.reconcile_account(&receipt, &view));
        assert!(draft.retained() && draft.uncertain);
        receipt.status = "connected".into();
        let mut wrong = receipt.clone();
        wrong.account_id = Some("replacement".into());
        assert!(!draft.reconcile_account(&wrong, &view));
        assert!(draft.reconcile_account(&receipt, &view));
        assert!(!draft.retained() && !draft.uncertain);
        assert_eq!(draft.id, "allocated");
        assert_eq!(draft.label, "newer 字\r\n\rlast\n");
        assert_eq!(draft.secret, "newer protected\r\n");
        assert!(draft.activity.composing && draft.activity.edit == edit);
        assert!(draft.begin_connect().is_none());
        assert!(
            !draft.reconcile_account(&receipt, &view),
            "settlement occurs once; a read cannot replay the effect"
        );
    }
    #[test]
    fn oauth_read_requires_exact_original_attempt_and_never_consumes_api_key_input() {
        let mut draft = AccountDraft {
            provider: "custom".into(),
            label: "newer 字\r\n".into(),
            secret: "protected\r\n".into(),
            ..Default::default()
        };
        let original = draft.begin_oauth().unwrap();
        draft.activity.edited();
        draft.uncertain = true;
        let view = ProviderAccountView {
            region: String::new(),
            connection_message: None,
            method: String::new(),
            revision: Some(4),
            operation_id: None,
            claim_required: false,
            id: "allocated".into(),
            provider_id: "custom".into(),
            label: "upstream".into(),
            enabled: true,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        };
        let mut receipt = OAuthAttemptView {
            id: original.clone(),
            provider_id: "custom".into(),
            status: "outcome_unknown".into(),
            account_id: Some("allocated".into()),
            verification_uri: None,
            user_code: None,
            error: None,
        };
        assert!(!draft.reconcile_oauth(&receipt, &view));
        receipt.status = "connected".into();
        receipt.id = "other".into();
        assert!(!draft.reconcile_oauth(&receipt, &view));
        receipt.id = original;
        assert!(draft.reconcile_oauth(&receipt, &view));
        assert!(!draft.retained() && !draft.uncertain);
        assert_eq!(draft.secret, "protected\r\n");
        assert_eq!(draft.label, "newer 字\r\n");
        assert_eq!(draft.id, "allocated");
    }
    #[test]
    fn confirmed_newer_input_requires_a_deliberate_non_composing_same_owner_resume() {
        let probe = std::rc::Rc::new(std::cell::RefCell::new(MountedProbe::default()));
        let mut dom = VirtualDom::new_with_props(mounted_root, probe.clone());
        dom.rebuild_in_place();
        crate::features::authority_retirement::fixtures::settle(&mut dom);
        let mut app = probe.borrow().app.unwrap();
        let mut draft = probe.borrow().draft.unwrap();
        dom.in_scope(ScopeId::APP, || {
            assert!(
                !draft
                    .write()
                    .resume_confirmed_input(crate::features::run_view::capture(app)),
                "an unsubmitted form has no confirmed original outcome to resume"
            );
            let request = draft.write().begin_connect().unwrap();
            let original_source = draft.peek().source.clone().unwrap();
            assert!(
                !draft
                    .write()
                    .resume_confirmed_input(original_source.clone()),
                "Unknown cannot become a replacement intent"
            );
            draft.with_mut(|d| {
                d.label = "newer 字\r\n\rlast\n".into();
                d.secret = "newer protected\r\n".into();
                d.activity.composition(true);
                d.uncertain = true;
            });
            let receipt = AccountOperationView {
                kind: AccountOperationKind::CredentialReplacement,
                id: format!("credential-edit:{}", request.operation_id),
                provider_id: "custom".into(),
                account_id: Some("allocated".into()),
                status: "connected".into(),
                error: None,
            };
            let view = ProviderAccountView {
                region: String::new(),
                connection_message: None,
                method: String::new(),
                revision: Some(2),
                operation_id: None,
                claim_required: false,
                id: "allocated".into(),
                provider_id: "custom".into(),
                label: request.label,
                enabled: true,
                credential_present: true,
                signed_in_as: None,
                plan: None,
            };
            assert!(draft.write().reconcile_account(&receipt, &view));
            assert!(!draft.write().resume_confirmed_input(original_source));
            draft.write().activity.composition(false);
            assert!(draft
                .write()
                .resume_confirmed_input(crate::features::run_view::capture(app)));
            let edit = draft.peek().activity.edit.clone();
            app.write().auth.binding.as_mut().unwrap().principal_id = "other-owner".into();
            assert!(!draft
                .write()
                .resume_confirmed_input(crate::features::run_view::capture(app)));
            assert_eq!(draft.peek().label, "newer 字\r\n\rlast\n");
            assert_eq!(draft.peek().secret, "newer protected\r\n");
            assert!(draft.peek().activity.edit == edit);
            assert!(!draft.peek().retained());
        });
    }
    #[test]
    fn ime_never_submits_and_newline_unicode_bytes_stay_untouched() {
        let mut draft = AccountDraft {
            label: "名\r\n末\n".into(),
            secret: "\r\n".into(),
            ..Default::default()
        };
        draft.activity.composition(true);
        assert!(draft.begin_connect().is_none());
        draft.activity.composition(false);
        assert!(draft.begin_connect().is_some());
        assert_eq!(draft.label.as_bytes(), "名\r\n末\n".as_bytes());
        assert_eq!(draft.secret.as_bytes(), b"\r\n");
    }
}
