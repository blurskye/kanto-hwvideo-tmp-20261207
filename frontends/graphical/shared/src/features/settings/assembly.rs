//! Narrow graphical assembly seam. A renderer is a component, never an action API.
use super::catalog::SettingsTab;
use crate::models::AppState;
use dioxus::prelude::*;

#[derive(Clone, PartialEq, Props)]
pub(crate) struct SettingsPanelProps {
    pub(crate) app: Signal<AppState>,
    pub(crate) active: bool,
    pub(crate) compact: bool,
    pub(crate) skills_project: Option<String>,
    /// The phone's open list item (`settings/bots/<id>`), for sections that open items.
    pub(crate) item: Option<String>,
    pub(crate) on_navigate: EventHandler<SettingsTab>,
}
pub(crate) type SettingsPanelRenderer = fn(SettingsPanelProps) -> Element;

/// Installed once by app composition. Wrappers compose actual sibling components
/// and own any retained editor signals. No feature state is copied into Settings.
#[derive(Clone, Default)]
pub(crate) struct SettingsPanelAssembly {
    pub(crate) quota_usage: Option<SettingsPanelRenderer>,
    pub(crate) providers_accounts: Option<SettingsPanelRenderer>,
    pub(crate) pools_models: Option<SettingsPanelRenderer>,
    pub(crate) agents: Option<SettingsPanelRenderer>,
    pub(crate) context_memory: Option<SettingsPanelRenderer>,
    pub(crate) media_voice: Option<SettingsPanelRenderer>,
    pub(crate) tools_permissions: Option<SettingsPanelRenderer>,
    pub(crate) editor_terminal: Option<SettingsPanelRenderer>,
    pub(crate) extensions_mcp: Option<SettingsPanelRenderer>,
    pub(crate) connectors: Option<SettingsPanelRenderer>,
    pub(crate) hooks: Option<SettingsPanelRenderer>,
    pub(crate) schedules: Option<SettingsPanelRenderer>,
    pub(crate) secrets: Option<SettingsPanelRenderer>,
    pub(crate) network_proxies: Option<SettingsPanelRenderer>,
    pub(crate) storage_data: Option<SettingsPanelRenderer>,
    pub(crate) backup_import: Option<SettingsPanelRenderer>,
    pub(crate) diagnostics: Option<SettingsPanelRenderer>,
}
impl SettingsPanelAssembly {
    pub(crate) fn renderer(&self, tab: SettingsTab) -> Option<SettingsPanelRenderer> {
        use SettingsTab::*;
        match tab {
            QuotaUsage => self.quota_usage,
            Providers => self.providers_accounts,
            PoolsModels => self.pools_models,
            Agents => self.agents,
            Memory => self.context_memory,
            MediaVoice => self.media_voice,
            Tools => self.tools_permissions,
            EditorTerminal => self.editor_terminal,
            ExtensionsMcp => self.extensions_mcp,
            Connectors => self.connectors,
            Hooks => self.hooks,
            Schedules => self.schedules,
            Secrets => self.secrets,
            NetworkProxies => self.network_proxies,
            Storage => self.storage_data,
            BackupImport => self.backup_import,
            Diagnostics => self.diagnostics,
            App | Appearance | ModelOverrides | Serving | Bots | Prompts | Skills | Browser
            | Machines | Projects | Devices | Notifications | Shortcuts | AboutUpdates => None,
        }
    }
}

#[component]
pub(super) fn AssembledPanel(tab: SettingsTab, props: SettingsPanelProps) -> Element {
    // Capture the constructor for this mounted destination. Updating assembly is
    // not a refresh mechanism: it must not dispose a mounted unsaved editor.
    let renderer = use_hook(|| {
        try_consume_context::<SettingsPanelAssembly>()
            .and_then(|assembly| assembly.renderer(tab))
            .or_else(|| super::release::release_panels().renderer(tab))
    });
    match renderer {
        Some(render) => rsx! {
            {dioxus::core::DynamicNode::Component(dioxus::core::VComponent::new(render, props, "SettingsFeaturePanel"))}
        },
        None => rsx! { super::panels::BuiltinPanel { tab, props } },
    }
}
