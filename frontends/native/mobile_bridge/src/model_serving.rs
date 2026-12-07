//! Model serving: the machine answers OpenAI-compatible requests with its own models, and
//! API keys let other apps call it.
use crate::api::{
    CreatedServingKeyRow, ServedModelRow, ServingKeyRow, ServingSettings, ServingView,
};
use crate::machines::{self, describe};
use kanto_client::service::{ServiceConnection, Transport};
use kanto_contracts::model_serving::{
    CreateServingKey, ModelServingSettings, ServedModel, ServingKeyView,
};

pub(crate) async fn load(machine_id: String) -> Result<ServingView, String> {
    load_on(&machines::connection(&machine_id)?).await
}

pub(crate) async fn save(
    machine_id: String,
    settings: ServingSettings,
) -> Result<ServingSettings, String> {
    save_on(&machines::connection(&machine_id)?, settings).await
}

pub(crate) async fn create_key(
    machine_id: String,
    label: String,
    expires_at: Option<i64>,
    models: Vec<String>,
) -> Result<CreatedServingKeyRow, String> {
    create_key_on(
        &machines::connection(&machine_id)?,
        label,
        expires_at,
        models,
    )
    .await
}

pub(crate) async fn revoke_key(machine_id: String, id: String) -> Result<(), String> {
    machines::connection(&machine_id)?
        .revoke_serving_key(id)
        .await
        .map_err(describe)
}

async fn load_on<T: Transport>(connection: &ServiceConnection<T>) -> Result<ServingView, String> {
    let view = connection.model_serving().await.map_err(describe)?;
    Ok(ServingView {
        settings: settings_row(view.settings),
        keys: view.keys.into_iter().map(key_row).collect(),
    })
}

async fn save_on<T: Transport>(
    connection: &ServiceConnection<T>,
    settings: ServingSettings,
) -> Result<ServingSettings, String> {
    let settings = ModelServingSettings {
        revision: settings.revision,
        enabled: settings.enabled,
        lan: settings.lan,
        port: settings.port,
        models: settings
            .models
            .into_iter()
            .map(|model| ServedModel {
                name: model.name,
                selection: model.selection.into(),
            })
            .collect(),
    };
    let saved = connection
        .save_model_serving(settings)
        .await
        .map_err(describe)?;
    Ok(settings_row(saved))
}

async fn create_key_on<T: Transport>(
    connection: &ServiceConnection<T>,
    label: String,
    expires_at: Option<i64>,
    models: Vec<String>,
) -> Result<CreatedServingKeyRow, String> {
    let label = label.trim().to_owned();
    if label.is_empty() {
        return Err("Name the key.".into());
    }
    let created = connection
        .create_serving_key(CreateServingKey {
            label,
            expires_at,
            models,
        })
        .await
        .map_err(describe)?;
    Ok(CreatedServingKeyRow {
        key: key_row(created.key),
        bearer: created.bearer,
    })
}

fn settings_row(settings: ModelServingSettings) -> ServingSettings {
    ServingSettings {
        revision: settings.revision,
        enabled: settings.enabled,
        lan: settings.lan,
        port: settings.port,
        models: settings
            .models
            .into_iter()
            .map(|model| ServedModelRow {
                name: model.name,
                selection: model.selection.into(),
            })
            .collect(),
    }
}

fn key_row(key: ServingKeyView) -> ServingKeyRow {
    ServingKeyRow {
        id: key.id,
        label: key.label,
        preview: key.preview,
        expires_at: key.expires_at,
        models: key.models,
        created_at: key.created_at,
        last_used: key.last_used,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{PhoneModelProtocol, PhoneModelSelection};
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::json;

    fn reply(value: serde_json::Value) -> kanto_client::in_process::InProcessDispatchFuture {
        Box::pin(async move { Ok(InProcessBody::from_bytes(value.to_string().into_bytes())) })
    }

    #[tokio::test]
    async fn serving_round_trips_settings_and_keys() {
        let connection = InProcessConnection::from_dispatch(|path, body, _| match path {
            "/api/settings/model-serving/load" => reply(json!({
                "settings": {"revision": 3, "enabled": true, "lan": false, "port": 8721,
                    "models": [{"name": "fast", "selection": {"kind": "pool_alias",
                        "pool_id": "pool", "alias_id": "fast", "revision": 2}}]},
                "keys": [{"id": "k1", "label": "Laptop", "preview": "kanto_…a1b2",
                    "expires_at": null, "models": [], "created_at": 10, "last_used": 20}]
            })),
            "/api/settings/model-serving/save" => {
                let settings = &body["settings"];
                assert_eq!(settings["revision"], 3);
                assert_eq!(settings["lan"], true);
                assert_eq!(settings["models"][0]["name"], "claude-sol");
                assert_eq!(settings["models"][0]["selection"]["kind"], "direct");
                let mut saved = settings.clone();
                saved["revision"] = json!(4);
                reply(saved)
            }
            "/api/settings/model-serving/keys/create" => {
                assert_eq!(
                    body["request"],
                    json!({"label": "CI", "expires_at": 99, "models": ["fast"]})
                );
                reply(json!({
                    "key": {"id": "k2", "label": "CI", "preview": "kanto_…ffff",
                        "expires_at": 99, "models": ["fast"], "created_at": 30, "last_used": null},
                    "bearer": "kanto_secret"
                }))
            }
            _ => panic!("unexpected route: {path}"),
        });
        let view = load_on(&connection).await.unwrap();
        assert_eq!(view.settings.port, 8721);
        assert_eq!(
            view.settings.models[0].selection,
            PhoneModelSelection::PoolAlias {
                pool_id: "pool".into(),
                alias_id: "fast".into(),
                revision: 2,
            }
        );
        assert_eq!(view.keys[0].last_used, Some(20));

        let mut settings = view.settings;
        settings.lan = true;
        settings.models = vec![ServedModelRow {
            name: "claude-sol".into(),
            selection: PhoneModelSelection::Direct {
                provider_id: "anthropic".into(),
                account_id: "acct".into(),
                model_id: "claude-sol".into(),
                protocol: PhoneModelProtocol::AnthropicMessages,
            },
        }];
        let saved = save_on(&connection, settings).await.unwrap();
        assert_eq!(saved.revision, 4);
        assert!(saved.lan);

        let created = create_key_on(&connection, " CI ".into(), Some(99), vec!["fast".into()])
            .await
            .unwrap();
        assert_eq!(created.bearer, "kanto_secret");
        assert_eq!(created.key.models, vec!["fast".to_owned()]);
        assert_eq!(
            create_key_on(&connection, "  ".into(), None, Vec::new())
                .await
                .err()
                .as_deref(),
            Some("Name the key.")
        );
    }
}
