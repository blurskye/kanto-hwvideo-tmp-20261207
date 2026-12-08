//! A native window selects one authenticated local or paired transport.
//! The shared typed service implementation keeps all operations on that transport.
use crate::connection::ClientError;
use crate::{
    http::{HttpBody, HttpConnection, HttpTransport},
    iroh::{IrohBody, IrohConnection, IrohTransport},
    service::{Body, Deadline, ServiceConnection, Transport},
};
use serde_json::Value;

#[cfg(feature = "native-files")]
pub use kanto_platform::private_file;

pub type NativeConnection = ServiceConnection<NativeTransport>;
#[derive(Clone)]
pub enum NativeTransport {
    Local(HttpTransport),
    Remote(IrohTransport),
}
pub enum NativeBody {
    Local(HttpBody),
    Remote(IrohBody),
}
impl NativeConnection {
    /// The account bound to the saved credential, for UI scoping only.
    pub fn principal_id(&self) -> Option<&str> {
        match &self.0 {
            NativeTransport::Local(transport) => transport.local_principal(),
            NativeTransport::Remote(transport) => transport.expected_principal(),
        }
    }

    /// The endpoint the paired transport authenticates on each connection.
    pub fn paired_endpoint_id(&self) -> Option<String> {
        match &self.0 {
            NativeTransport::Remote(transport) => Some(transport.endpoint_id()),
            NativeTransport::Local(_) => None,
        }
    }

    /// Compare local session or paired device credentials without exposing secrets.
    pub fn same_authenticated_connection(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (NativeTransport::Local(a), NativeTransport::Local(b)) => a.same_session(b),
            _ => self.same_pairing(other),
        }
    }

    /// Can a fresh verification of this pairing also cover an earlier view's connection?
    pub fn same_pairing(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (NativeTransport::Remote(a), NativeTransport::Remote(b)) => a.same_pairing(b),
            _ => false,
        }
    }

    /// Transport shape only, never authentication or an execution grant.
    /// Keep protected transport internals private to the client owner.
    pub fn uses_cookie_identity(&self) -> bool {
        matches!(&self.0, NativeTransport::Local(_))
    }

    /// The account verified on the managed daemon's private socket.
    pub fn local_principal(&self) -> Option<&str> {
        match &self.0 {
            NativeTransport::Local(transport) => transport.local_principal(),
            NativeTransport::Remote(_) => None,
        }
    }
}
impl From<HttpConnection> for NativeConnection {
    fn from(value: HttpConnection) -> Self {
        Self(NativeTransport::Local(value.0))
    }
}
impl From<IrohConnection> for NativeConnection {
    fn from(value: IrohConnection) -> Self {
        Self(NativeTransport::Remote(value.0))
    }
}
impl Body for NativeBody {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        match self {
            Self::Local(body) => body.chunk().await,
            Self::Remote(body) => body.chunk().await,
        }
    }
}
impl Transport for NativeTransport {
    type Body = NativeBody;

    fn expected_principal(&self) -> Option<&str> {
        match self {
            Self::Local(transport) => transport.expected_principal(),
            Self::Remote(transport) => transport.expected_principal(),
        }
    }

    async fn bind_principal(&self) -> Result<Self, ClientError> {
        match self {
            Self::Local(transport) => transport.bind_principal().await.map(Self::Local),
            Self::Remote(transport) => transport.bind_principal().await.map(Self::Remote),
        }
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<NativeBody, ClientError> {
        self.request("POST", path, body, deadline).await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> Result<NativeBody, ClientError> {
        match self {
            Self::Local(connection) => connection
                .request(method, path, body, deadline)
                .await
                .map(NativeBody::Local),
            Self::Remote(connection) => connection
                .request(method, path, body, deadline)
                .await
                .map(NativeBody::Remote),
        }
    }
}
