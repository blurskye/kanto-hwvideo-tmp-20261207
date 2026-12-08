//! Owner settings for the separate model serving listener.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::model_serving::*;
use serde_json::json;

impl<T: Transport> ServiceConnection<T> {
    pub async fn model_serving(&self) -> Result<ModelServingView, ClientError> {
        self.json("/api/settings/model-serving/load", json!({}))
            .await
    }
    pub async fn save_model_serving(
        &self,
        mut settings: ModelServingSettings,
    ) -> Result<ModelServingSettings, ClientError> {
        let saved = self
            .json(
                "/api/settings/model-serving/save",
                json!({"settings":settings}),
            )
            .await?;
        settings.revision = settings
            .revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        if saved != settings {
            return Err(ClientError::InvalidResponse);
        }
        Ok(saved)
    }
    pub async fn create_serving_key(
        &self,
        request: CreateServingKey,
    ) -> Result<CreatedServingKey, ClientError> {
        self.json(
            "/api/settings/model-serving/keys/create",
            json!({"request":request}),
        )
        .await
    }
    pub async fn revoke_serving_key(&self, id: String) -> Result<(), ClientError> {
        self.json("/api/settings/model-serving/keys/revoke", json!({"id":id}))
            .await
    }
}
