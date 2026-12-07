//! Named settings operations use the same bound transport as chat and accounts.
use crate::connection::ClientError;
use crate::service::{ServiceConnection, Transport};
use kanto_contracts::infrastructure::InfrastructureSettings;
use kanto_contracts::inspection::{InspectionPage, InspectionRequest};
use kanto_contracts::memory::{EmbeddingDescriptor, VectorBackendStatus};

macro_rules! operation {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $result:ty, $path:literal $(,)?) => {
        #[cfg(any(feature = "native-client", feature = "browser-client", feature = "iroh-client", feature = "in-process-client"))]
        impl<T: Transport> ServiceConnection<T> {
            pub async fn $name(&self, $($arg: $ty),*) -> Result<$result, ClientError> {
                self.json($path, serde_json::json!({$(stringify!($arg): $arg),*})).await
            }
        }
    };
}
operation!(
    inspect_context(request: InspectionRequest) -> InspectionPage,
    "/api/agent/context/inspect"
);
operation!(load_infrastructure_settings() -> InfrastructureSettings, "/api/infrastructure/settings");
operation!(list_embedding_descriptors() -> Vec<EmbeddingDescriptor>, "/api/embeddings/descriptors");
operation!(vector_backend_status() -> VectorBackendStatus, "/api/vectors/status");
