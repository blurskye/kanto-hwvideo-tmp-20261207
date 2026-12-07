//! Owned loopback fixture probe for malformed upload requests. No client-private
//! transport access or production generic endpoint API is exposed.
use kanto_client::{connection::ClientError, http::HttpConnection};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub(super) struct FixtureConnection {
    connection: HttpConnection,
    origin: url::Url,
    token: String,
    probe: reqwest::Client,
}
impl FixtureConnection {
    pub(super) fn new(origin: &str, token: &str) -> Self {
        let connection = HttpConnection::new(origin, token).unwrap();
        let origin = url::Url::parse(origin).unwrap();
        assert_eq!(origin.scheme(), "http");
        assert!(origin
            .host_str()
            .unwrap()
            .parse::<std::net::IpAddr>()
            .unwrap()
            .is_loopback());
        let probe = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .unwrap();
        Self {
            connection,
            origin,
            token: token.into(),
            probe,
        }
    }
    pub(super) async fn rpc<T: DeserializeOwned>(
        &self,
        path: &'static str,
        value: Value,
    ) -> Result<T, ClientError> {
        assert!(path.starts_with("/api/attachments/"));
        let mut response = self
            .probe
            .post(self.origin.join(path).unwrap())
            .bearer_auth(&self.token)
            .header("origin", self.origin.origin().ascii_serialization())
            .json(&value)
            .send()
            .await
            .map_err(|_| ClientError::Offline)?;
        let code = response.status().as_u16();
        if !response.status().is_success() {
            return Err(match code {
                401 => ClientError::Unauthorized,
                403 => ClientError::Forbidden,
                409 => ClientError::Conflict,
                _ => ClientError::Rejected(code),
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ClientError::Offline)? {
            if chunk.len() > kanto_client::service::MAX_RESPONSE.saturating_sub(bytes.len()) {
                return Err(ClientError::ResponseTooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| ClientError::InvalidResponse)
    }
}
impl std::ops::Deref for FixtureConnection {
    type Target = HttpConnection;
    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}
