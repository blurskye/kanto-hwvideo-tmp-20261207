//! Settings pages composed directly from their feature owners.
use super::{assembly::SettingsPanelProps, catalog::SettingsTab};
use dioxus::prelude::*;

#[component]
pub(super) fn BuiltinPanel(tab: SettingsTab, props: SettingsPanelProps) -> Element {
    let app = props.app;
    use SettingsTab::*;
    match tab {
        App => {
            rsx! { super::general::GeneralProfilePanel { app, active: props.active, compact: props.compact } }
        }
        Appearance => {
            rsx! { super::appearance::DeviceAppearancePanel { compact: props.compact } }
        }
        ModelOverrides => {
            rsx! { crate::features::model_rules::ModelRulesPanel { app, active: props.active, compact: props.compact, phone_item: props.item.clone() } }
        }
        Serving => {
            rsx! { crate::features::model_serving::ModelServingPanel { app, active: props.active, compact: props.compact } }
        }
        Bots => {
            rsx! { super::bots::BotsPanel { app, active: props.active, compact: props.compact, phone_item: props.item.clone() } }
        }
        Projects => {
            rsx! { super::projects::ProjectsPanel { app, active: props.active, compact: props.compact, phone_item: props.item.clone() } }
        }
        Prompts => {
            rsx! { crate::features::prompts::PromptsPanel { app, active: props.active, compact: props.compact } }
        }
        Notifications => {
            rsx! { super::notifications::NotificationsPanel { compact: props.compact } }
        }
        Shortcuts => {
            rsx! { crate::features::shortcuts::ShortcutSettingsPanel { app, compact: props.compact } }
        }
        Machines if !props.compact => {
            rsx! { super::machines::DesktopMachinesPanel { app, active: props.active } }
        }
        // The phone's Machines page: its name, the connection rows, then paired devices.
        Machines => rsx! {
            div { class: "phone-machines",
                crate::features::configuration::MachineNameSettings { app, active: props.active, compact: true }
                PhoneConnection { panel: props.clone() }
                super::access::PairedDevices { app, active: props.active, compact: true }
            }
        },
        Devices => {
            rsx! { super::access::PairedDevices { app, active: props.active, compact: props.compact } }
        }
        Browser => {
            rsx! { crate::features::browser::PhoneBrowserSettings { app, active: props.active } }
        }
        Skills => {
            rsx! { crate::features::skills::SkillsPage { app, active: props.active, compact: props.compact, phone_item: props.item.clone(), scoped_project: props.skills_project } }
        }
        AboutUpdates => {
            rsx! { super::about::AboutUpdatesPanel { app, active: props.active, compact: props.compact } }
        }
        QuotaUsage | Providers | PoolsModels | Agents | Memory | MediaVoice | Tools
        | EditorTerminal | ExtensionsMcp | Connectors | Hooks | Schedules | Secrets
        | NetworkProxies | Storage | BackupImport | Diagnostics => {
            unreachable!("release Settings tabs have their own renderer")
        }
    }
}

#[component]
pub(crate) fn SettingsFeedback(app: Signal<crate::models::AppState>) -> Element {
    rsx! { crate::features::configuration::ConfigurationPending { app } }
}

/// The owner password and network & proxies as rows that open what they set, as
/// the mock opens anything with fields: a sheet for the password, a page for the
/// network. That page stays mounted while closed, so an unsaved draft survives Back.
#[component]
fn PhoneConnection(panel: SettingsPanelProps) -> Element {
    use super::kit::{PhoneDetailPage, SkCard, SkRow, SkSection};
    let app = panel.app;
    let mut network = use_signal(|| false);
    crate::features::back::use_back_handler(move || {
        if !*network.peek() {
            return false;
        }
        network.set(false);
        true
    });
    rsx! {
        SkSection { title: "Connection",
            SkCard {
                super::owner_password::OwnerPassword { app, active: panel.active, compact: true }
                SkRow { title: "Network & proxies", icon: "globe", onclick: move |()| network.set(true) }
            }
        }
        div { hidden: !network(),
            PhoneDetailPage { title: "Network & proxies", hero: false, on_back: move |()| network.set(false),
                super::assembly::AssembledPanel { tab: SettingsTab::NetworkProxies, props: panel.clone() }
            }
        }
    }
}
