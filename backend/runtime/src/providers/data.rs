//! Backend-only, adapter-scoped non-secret JSON. Accounts and credentials have
//! separate repositories; this store is for public protocol/cache metadata.
use crate::storage::db::Database;
use serde_json::Value;

const MAX_BYTES: usize = 64 * 1024;

type TokenReceived =
    dyn Fn(String) -> futures_util::future::BoxFuture<'static, anyhow::Result<()>> + Send + Sync;

#[derive(Clone)]
pub struct AdapterData {
    database: Database,
    provider_id: &'static str,
}

pub struct Entry {
    pub revision: i64,
    pub value: Value,
}

/// Adapter requests cannot dereference to a raw client: auxiliary OAuth,
/// discovery and refresh calls must pass the same late dispatch gate as the
/// final physical request. Storage-only clients never authorize HTTP effects.
pub struct AdapterClient {
    capture: Option<crate::configuration::network::CapturedHttpClient>,
    request_timeout: std::time::Duration,
    operation_deadline: Option<tokio::time::Instant>,
    guard: Option<std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>>,
    token_received: Option<std::sync::Arc<TokenReceived>>,
    tool_request_started: std::sync::atomic::AtomicBool,
    refresh_lock: std::sync::Mutex<Option<tokio::sync::OwnedMutexGuard<()>>>,
    runtime_data_dir: Option<std::path::PathBuf>,
    pub data: AdapterData,
}

impl AdapterClient {
    pub(crate) fn credential_database(&self) -> &Database {
        &self.data.database
    }

    /// Construct a storage-only client; HTTP requires an authorized capture.
    pub fn new(
        database: Database,
        adapter: &dyn crate::providers::adapter::ProviderAdapter,
    ) -> Self {
        Self::for_provider(database, adapter.spec().id)
    }

    /// Bind directly to a provider id when no adapter instance is at hand.
    pub fn for_provider(database: Database, provider_id: &'static str) -> Self {
        Self {
            capture: None,
            runtime_data_dir: None,
            request_timeout: std::time::Duration::from_secs(15),
            operation_deadline: None,
            guard: None,
            token_received: None,
            tool_request_started: std::sync::atomic::AtomicBool::new(false),
            refresh_lock: std::sync::Mutex::new(None),
            data: AdapterData {
                database,
                provider_id,
            },
        }
    }
    /// Exact provider-tool/account capture. Caller must not hold custody's
    /// operations lock: proxy resolution uses that SAME lock before rotation.
    pub async fn capture_account(
        database: &Database,
        custody: &crate::credentials::CredentialCustody,
        operation: &tokio::sync::Mutex<()>,
        principal: &str,
        adapter: &dyn crate::providers::adapter::ProviderAdapter,
        account: &str,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            std::ptr::eq(custody.operations().as_ref(), operation),
            "Provider credential and network custody owners do not match."
        );
        let provider = adapter.spec().id;
        let consumer = (provider == "zai")
            .then(|| kanto_contracts::network_settings::NetworkScope::Mcp(provider.into()));
        let capture =
            crate::configuration::network::NetworkSettings::new(database.clone(), custody.clone())
                .http_client(
                    principal,
                    None,
                    &crate::configuration::network::NetworkTarget {
                        provider_id: Some(provider.into()),
                        account_id: Some(account.into()),
                        consumer,
                    },
                    i64::try_from(crate::storage::unix_timestamp()?)?,
                )
                .await?
                .require_ready_account();
        Ok(Self::from_captured(capture, database.clone(), adapter))
    }
    pub fn from_captured(
        capture: crate::configuration::network::CapturedHttpClient,
        database: Database,
        adapter: &dyn crate::providers::adapter::ProviderAdapter,
    ) -> Self {
        Self {
            capture: Some(capture),
            runtime_data_dir: None,
            request_timeout: std::time::Duration::from_secs(15),
            operation_deadline: None,
            guard: None,
            token_received: None,
            tool_request_started: std::sync::atomic::AtomicBool::new(false),
            refresh_lock: std::sync::Mutex::new(None),
            data: AdapterData {
                database,
                provider_id: adapter.spec().id,
            },
        }
    }
    pub(crate) fn with_runtime_data_dir(mut self, path: &std::path::Path) -> Self {
        self.runtime_data_dir = Some(path.to_owned());
        self
    }

    pub(crate) fn runtime_data_dir(&self) -> anyhow::Result<&std::path::Path> {
        self.runtime_data_dir
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Provider runtime data directory is unavailable."))
    }

    pub(crate) fn with_request_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    pub(crate) fn set_operation_deadline(&mut self, deadline: tokio::time::Instant) {
        self.operation_deadline = Some(deadline);
    }

    /// The caller's deadline for the full exchange, not the per-request timeout.
    pub(crate) fn operation_deadline(&self) -> Option<tokio::time::Instant> {
        self.operation_deadline
    }

    pub(crate) fn with_refresh_lock(self, lock: tokio::sync::OwnedMutexGuard<()>) -> Self {
        *self
            .refresh_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(lock);
        self
    }
    /// Rotation callbacks have completed; utility network work no longer needs the account lock.
    pub(crate) fn finish_authentication(&self) {
        self.refresh_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
    pub fn with_dispatch_guard(
        mut self,
        guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    ) -> Self {
        self.guard = Some(guard);
        self
    }
    /// The operation owns how a received token is saved, before discovery or
    /// another request can fail. This callback is never shared across operations.
    pub(crate) fn with_token_received(
        mut self,
        callback: impl Fn(String) -> futures_util::future::BoxFuture<'static, anyhow::Result<()>>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.token_received = Some(std::sync::Arc::new(callback));
        self
    }
    /// Returns whether the operation saved the token; otherwise the adapter
    /// must still return it to its caller for persistence.
    pub(crate) async fn token_received(&self, credential: String) -> anyhow::Result<bool> {
        let Some(callback) = &self.token_received else {
            return Ok(false);
        };
        callback(credential).await?;
        Ok(true)
    }
    pub fn capture(&self) -> Option<&crate::configuration::network::CapturedHttpClient> {
        self.capture.as_ref()
    }
    pub(crate) async fn authorize_dispatch(&self) -> anyhow::Result<()> {
        let capture = self
            .capture
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Adapter transport capture is unavailable."))?;
        capture
            .for_dispatch(i64::try_from(crate::storage::unix_timestamp()?)?)
            .await?;
        // Auxiliary sign-in, refresh and metadata requests check current authority only.
        // The one generation claim belongs to the inference body or frame.
        if let Some(guard) = &self.guard {
            guard
                .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
                .await?;
        }
        Ok(())
    }
    pub(crate) fn public_metadata_get(&self, url: impl reqwest::IntoUrl) -> AdapterRequest {
        let request = self.capture.as_ref().map(|capture| {
            let request = capture
                .public_metadata_get(url)
                .current()
                .timeout(self.request_timeout);
            match &self.guard {
                Some(guard) => request.guarded(guard.clone()),
                None => request,
            }
        });
        AdapterRequest(request)
    }
    pub fn request(&self, method: reqwest::Method, url: impl reqwest::IntoUrl) -> AdapterRequest {
        self.effect_request(method, url).current()
    }
    /// A media or embedding request is the operation's own paid effect, so the
    /// guard authorizes it as such instead of checking current authority only.
    pub(crate) fn effect_request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
    ) -> AdapterRequest {
        let request = self.capture.as_ref().map(|capture| {
            let request = capture.request(method, url).timeout(self.request_timeout);
            match &self.guard {
                Some(guard) => request.guarded(guard.clone()),
                None => request,
            }
        });
        AdapterRequest(request)
    }
    pub fn get(&self, url: impl reqwest::IntoUrl) -> AdapterRequest {
        self.request(reqwest::Method::GET, url).current()
    }
    pub fn post(&self, url: impl reqwest::IntoUrl) -> AdapterRequest {
        self.request(reqwest::Method::POST, url)
    }

    pub(crate) fn tool_request_started(&self) -> bool {
        self.tool_request_started
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Record possible execution only after setup and final dispatch checks.
    pub(crate) async fn send_tool(
        &self,
        request: AdapterRequest,
    ) -> anyhow::Result<reqwest::Response> {
        use crate::integrations::mcp::DispatchGuard;

        request
            .captured()?
            .send_with_final_guard(
                || async { Ok(()) },
                || async {
                    self.mark_tool_request_started();
                    Ok(())
                },
            )
            .await
    }
}

impl crate::integrations::mcp::DispatchGuard for AdapterClient {
    fn before_dispatch(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.authorize_dispatch())
    }

    fn mark_tool_request_started(&self) {
        self.tool_request_started
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn http_dispatch_guard(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>> {
        self.guard.clone()
    }
}

/// No Debug, Deref, build or execute escape hatch for credential-bearing requests.
pub struct AdapterRequest(Option<crate::configuration::network::CapturedRequest>);
impl AdapterRequest {
    pub fn current(mut self) -> Self {
        self.0 = self.0.map(|request| request.current());
        self
    }
    pub fn header(mut self, key: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        self.0 = self.0.map(|r| r.header(key, value));
        self
    }
    pub fn headers(mut self, value: reqwest::header::HeaderMap) -> Self {
        self.0 = self.0.map(|r| r.headers(value));
        self
    }
    pub fn bearer_auth<T: std::fmt::Display>(mut self, value: T) -> Self {
        self.0 = self.0.map(|r| r.bearer_auth(value));
        self
    }
    pub fn json<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.0 = self.0.map(|r| r.json(value));
        self
    }
    pub fn form<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.0 = self.0.map(|r| r.form(value));
        self
    }
    pub fn query<T: serde::Serialize + ?Sized>(mut self, value: &T) -> Self {
        self.0 = self.0.map(|r| r.query(value));
        self
    }
    pub fn body<T: Into<reqwest::Body>>(mut self, value: T) -> Self {
        self.0 = self.0.map(|r| r.body(value));
        self
    }
    pub fn timeout(mut self, value: std::time::Duration) -> Self {
        self.0 = self.0.map(|r| r.timeout(value));
        self
    }
    fn captured(self) -> anyhow::Result<crate::configuration::network::CapturedRequest> {
        self.0.ok_or_else(|| {
            anyhow::anyhow!(
                "Adapter HTTP requires an authorized captured transport; no request was sent."
            )
        })
    }

    pub async fn send(self) -> anyhow::Result<reqwest::Response> {
        self.captured()?.send().await
    }

    /// Bound the start of dispatch, not the time spent waiting for the response.
    pub(crate) async fn send_before(
        self,
        deadline: tokio::time::Instant,
        expired: &str,
    ) -> anyhow::Result<reqwest::Response> {
        self.captured()?
            .send_with_final_guard(
                || async { Ok(()) },
                || async move {
                    anyhow::ensure!(tokio::time::Instant::now() < deadline, "{expired}");
                    Ok(())
                },
            )
            .await
    }
}

impl AdapterData {
    pub async fn migrate(database: &Database) -> anyhow::Result<()> {
        crate::storage::db::queries::providers::migrate_adapter_data(database).await
    }

    pub async fn load(&self, key: &str) -> anyhow::Result<Option<Entry>> {
        validate_key(key)?;
        let row = crate::storage::db::queries::providers::load_adapter_data(
            &self.database,
            self.provider_id,
            key,
        )
        .await?;
        row.map(|(revision, json)| {
            anyhow::ensure!(
                revision > 0 && json.len() <= MAX_BYTES,
                "invalid adapter data record"
            );
            Ok(Entry {
                revision,
                value: serde_json::from_str(&json)?,
            })
        })
        .transpose()
    }

    /// Atomically publish only if the caller still owns the observed revision.
    /// None means create-if-absent. No process-global cache or lock is involved.
    pub async fn compare_exchange(
        &self,
        key: &str,
        expected: Option<i64>,
        value: &Value,
    ) -> anyhow::Result<bool> {
        validate_key(key)?;
        anyhow::ensure!(
            expected.is_none_or(|revision| revision > 0 && revision < i64::MAX),
            "invalid adapter data revision"
        );
        let json = serde_json::to_string(value)?;
        anyhow::ensure!(json.len() <= MAX_BYTES, "adapter data exceeds 64 KiB");
        crate::storage::db::queries::providers::compare_exchange_adapter_data(
            &self.database,
            self.provider_id,
            key,
            expected,
            &json,
        )
        .await
    }
}

fn validate_key(key: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !key.is_empty()
            && key.len() <= 64
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
        "invalid adapter data key"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn utility_authentication_releases_refresh_lock_before_network_work() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let lock = std::sync::Arc::new(tokio::sync::Mutex::new(()));
        let client = AdapterClient::for_provider(database, "google")
            .with_refresh_lock(lock.clone().lock_owned().await);
        assert!(lock.try_lock().is_err());
        client.finish_authentication();
        assert!(lock.try_lock().is_ok());
    }

    #[tokio::test]
    async fn adapter_data_is_scoped_bounded_and_revisioned() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::providers::migrate_adapter_data(&database)
            .await
            .unwrap();
        let client = AdapterClient::for_provider(database.clone(), "openai");
        let other = AdapterClient::for_provider(database.clone(), "google");
        let value = json!({"version":"1.2.3"});
        assert!(client
            .data
            .compare_exchange("release", None, &value)
            .await
            .unwrap());
        assert!(!client
            .data
            .compare_exchange("release", None, &json!({}))
            .await
            .unwrap());
        assert!(other.data.load("release").await.unwrap().is_none());
        assert!(!client
            .data
            .compare_exchange("release", Some(2), &json!({}))
            .await
            .unwrap());
        assert!(client
            .data
            .compare_exchange("release", Some(1), &value)
            .await
            .unwrap());
        assert_eq!(
            client.data.load("release").await.unwrap().unwrap().revision,
            2
        );
        assert!(client
            .data
            .compare_exchange("release", Some(2), &json!("x".repeat(MAX_BYTES)))
            .await
            .is_err());
        assert_eq!(
            client.data.load("release").await.unwrap().unwrap().value,
            value
        );
        assert!(client.data.load("../other").await.is_err());
        let another = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::queries::providers::migrate_adapter_data(&another)
            .await
            .unwrap();
        let another = AdapterClient::for_provider(another, "openai");
        assert!(another.data.load("release").await.unwrap().is_none());
    }
}
