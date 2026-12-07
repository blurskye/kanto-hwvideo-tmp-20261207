//! Concrete Settings composition of the existing feature owners.
use super::{catalog::SettingsTab, SettingsPanelAssembly, SettingsPanelProps};
use dioxus::prelude::*;

pub(super) fn release_panels() -> SettingsPanelAssembly {
    SettingsPanelAssembly {
        quota_usage: Some(quota),
        providers_accounts: Some(providers),
        pools_models: Some(pools),
        agents: Some(agents),
        tools_permissions: Some(tools),
        storage_data: Some(storage),
        backup_import: Some(backup),
        diagnostics: Some(diagnostics),
        connectors: Some(connectors),
        hooks: Some(hooks),
        schedules: Some(schedules),
        secrets: Some(secrets),
        network_proxies: Some(network),
        context_memory: Some(context_memory),
        editor_terminal: Some(editor),
        media_voice: Some(media),
        extensions_mcp: Some(extensions_mcp),
    }
}
fn quota(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::quota_usage::QuotaUsagePanel { app: props.app, active: props.active, compact: props.compact } }
}
fn providers(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::provider_settings::ProvidersAccountsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn pools(props: SettingsPanelProps) -> Element {
    if !props.compact {
        return rsx! { crate::features::pools::DesktopPools { app: props.app, active: props.active } };
    }
    rsx! {
        crate::features::pools::PoolsModelsPanel { app: props.app, active: props.active, compact: props.compact }
        super::MachineDefaultsPanel { app: props.app }
        crate::features::context_settings::ContextCompaction { app: props.app }
    }
}
fn agents(props: SettingsPanelProps) -> Element {
    let page = use_signal(crate::features::agents::state::AgentsPage::default);
    rsx! { crate::features::agents::AgentsSettings { app: props.app, page, compact: props.compact, active: props.active } }
}
fn tools(props: SettingsPanelProps) -> Element {
    rsx! {
        crate::features::permissions_settings::PermissionsSettingsPanel {
            app: props.app, active: props.active, compact: props.compact,
            on_connect: Some(EventHandler::new(move |_provider_id: String| props.on_navigate.call(SettingsTab::Providers))),
        }
        // Wide layout: Codemode lives on Models › All models, as in the design.
        if props.compact {
            crate::features::codemode::ToolCallingSettings { app: props.app, compact: props.compact }
        }
    }
}
fn storage(props: SettingsPanelProps) -> Element {
    rsx! {
        crate::features::storage::StorageSettingsPanel { active: props.active, compact: props.compact }
    }
}
fn backup(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::backup_import::BackupImportSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn diagnostics(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::diagnostics::DiagnosticsSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn connectors(props: SettingsPanelProps) -> Element {
    if props.compact {
        rsx! { crate::features::connectors::ConnectorsSettingsPanel { app: props.app, active: props.active } }
    } else {
        rsx! { crate::features::connectors::desktop::AllConnections { app: props.app } }
    }
}
fn hooks(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::hooks::HooksSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn schedules(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::schedules::SchedulesSettingsPanel { app: props.app, active: props.active, desktop: !props.compact } }
}
fn secrets(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::secrets::SecretsSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn extensions_mcp(props: SettingsPanelProps) -> Element {
    rsx! {
        div { class: if props.compact { "grid gap-7" } else { "ext-mcp" },
            crate::features::extensions::ExtensionsSettingsPanel { app: props.app, active: props.active, compact: props.compact }
            crate::features::mcp_settings::McpSettingsPanel { app: props.app, active: props.active, compact: props.compact }
        }
    }
}
fn context_memory(props: SettingsPanelProps) -> Element {
    let chat_id = props.app.read().chat.selected_chat as i64;
    rsx! { crate::features::memory_settings::MemorySettingsPanel { chat_id, compact: props.compact } }
}
fn editor(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::editor_settings::EditorSettingsPanel { app: props.app, compact: props.compact } }
}
fn media(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::media_settings::MediaSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
fn network(props: SettingsPanelProps) -> Element {
    rsx! { crate::features::network_settings::NetworkSettingsPanel { app: props.app, active: props.active, compact: props.compact } }
}
