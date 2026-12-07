//! Read-only SQLite, local files and memory-index settings.
//! No frontend filesystem access, fabricated usage, or unsafe cleanup.
pub(crate) mod maintenance;

use crate::features::settings::kit::SkSection;
use crate::features::settings_controls::SettingsInfoRow;
use crate::features::{run_view, settings_services::RequestOwner};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_contracts::infrastructure::InfrastructureSettings;

fn database_kind_label(kind: &str) -> &'static str {
    match kind {
        "postgres" => "PostgreSQL (unsupported)",
        "sqlite" => "SQLite",
        _ => "Unknown",
    }
}
fn external_storage_configured(kind: &str) -> bool {
    !kind.is_empty() && kind != "embedded"
}
#[derive(Default)]
struct StorageStatus {
    settings: Option<InfrastructureSettings>,
    error: Option<String>,
    owner: Option<RequestOwner>,
    reading: bool,
}

fn load(mut status: Signal<StorageStatus>) {
    if status.peek().reading {
        return;
    }
    let Some(owner) = status.peek().owner.clone().filter(RequestOwner::current) else {
        return;
    };
    status.write().reading = true;
    owner.clone().spawn(async move {
        let result = async {
            owner.revalidate().await?;
            let result = owner.endpoint()?.load_infrastructure_settings().await;
            owner.revalidate().await?;
            result
        }
        .await;
        let Ok(mut status) = status.try_write() else {
            return;
        };
        status.reading = false;
        if !owner.current() || matches!(&result, Err(ClientError::StaleContext)) {
            return;
        }
        match result {
            Ok(value) => {
                status.settings = Some(value);
                status.error = None;
            }
            Err(_) => status.error = Some("Couldn't read the storage settings.".into()),
        }
    });
}

#[component]
pub(crate) fn StorageSettingsPanel(
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let source = use_hook(move || RequestOwner::runtime(run_view::capture(app)));
    let mut status = use_signal(StorageStatus::default);
    if status.peek().owner.is_none() {
        status.write().owner = Some(source);
    }
    use_effect(use_reactive!(|active| {
        if active && status.peek().settings.is_none() && !status.peek().reading {
            load(status);
        }
    }));
    let Some(current) = status.read().settings.clone() else {
        let reading = status.read().reading;
        let error = status.read().error.clone();
        return if compact {
            rsx! {
                if let Some(message) = error {
                    p { class: "text-xs text-kanto-danger", role: "alert", "{message}" }
                    Button { class: "kanto-button", disabled: !active || reading, onclick: move |_| load(status), "Retry" }
                }
            }
        } else {
            rsx! {
                style { dangerous_inner_html: crate::features::settings::MACHINE_DATA_STYLE }
                SkSection { title: "Storage",
                    if let Some(message) = error {
                        p { role: "alert", class: "sk-alert", "{message} "
                            Button { r#type: "button", class: "sk-btn ghost", disabled: !active || reading, onclick: move |_| load(status), "Try again" }
                        }
                    }
                }
            }
        };
    };
    let memory_local = current.vector_kind == "edge";
    let external =
        external_storage_configured(&current.storage_kind) || current.database_kind != "sqlite";
    let _context = {
        let state = app.read();
        (
            state.runtime.selection_epoch.clone(),
            state.auth.selection_epoch.clone(),
            state.chat_sessions.authority.clone(),
        )
    };
    let original_current = status
        .read()
        .owner
        .as_ref()
        .is_some_and(RequestOwner::current);
    if !compact {
        return rsx! {
            style { dangerous_inner_html: crate::features::settings::MACHINE_DATA_STYLE }
            Div { hidden: !original_current, inert: (!original_current).then_some(""),
                if external { p { role: "alert", class: "sk-alert", style: "margin-bottom:8px", "External database: not supported here. Export it before restoring." } }
                maintenance::StorageMaintenancePanel { app, active, compact: false, external, storage_path: current.storage_path.clone(), memory_local }
            }
        };
    }
    rsx! {
        Div { class: "grid gap-2", hidden: !original_current, inert: (!original_current).then_some(""),
            h2 { class: "flex min-h-7 items-center text-[13px] font-medium text-kanto-muted", "Storage" }
            if external { p { class: "text-xs text-kanto-secondary", role: "alert", "This machine uses external storage, which Kanto doesn't support. Export your data before changing it." } }
            maintenance::StorageMaintenancePanel { app, active, storage_path: current.storage_path.clone(), memory_local }
            if external { SettingsInfoRow { label: "Database", hint: "Database on this machine", value: format!("{} · {}", database_kind_label(&current.database_kind), current.database_source) } }
            if !memory_local { SettingsInfoRow { label: "Memory index", hint: "This memory index isn't supported.", value: "Unsupported" } }
        }
    }
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> InfrastructureSettings {
        InfrastructureSettings {
            revision: 1,
            write_state: "idle".into(),
            storage_path_source: "default".into(),
            database_kind: "sqlite".into(),
            database_source: "default".into(),
            storage_kind: "embedded".into(),
            storage_source: "default".into(),
            storage_path: "/machine/blobs".into(),
            vector_kind: "unsupported".into(),
            vector_source: "bootstrap".into(),
        }
    }
}
