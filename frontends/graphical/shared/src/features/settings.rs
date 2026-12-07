//! Routed Settings composition. Features retain their own drafts and mutations.
mod appearance;
mod assembly;
pub(crate) mod autosave;
pub(crate) mod bots;
pub(crate) mod catalog;
mod chat_input;
mod consumer_catalogs;
mod general;
pub(crate) mod general_preferences;
pub(crate) mod kit;
mod navigation;
mod release;
pub(crate) use chat_input::DesktopChatPanel;
pub(crate) use navigation::Navigation;
pub(crate) use panels::SettingsFeedback;
mod about;
pub(crate) mod access;
mod machines;
mod notifications;
mod owner_password;
pub(crate) mod ownership;
mod panels;
/// Styles for the wide Machines, Projects, Secrets, Network and Data & updates pages.
pub(crate) const MACHINE_DATA_STYLE: &str = include_str!("../../assets/settings-machine-data.css");
pub(crate) mod defaults;
mod projects;
pub(crate) use defaults::MachineDefaultsPanel;
#[cfg(test)]
mod feedback_tests;
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests;
use crate::{
    models::AppState,
    primitives::controls::{Aside, Button, Div, Main, Nav, Section},
};
use assembly::AssembledPanel;
pub(crate) use assembly::{SettingsPanelAssembly, SettingsPanelProps};
pub(crate) use catalog::SettingsTab;
#[cfg(test)]
use catalog::{SettingsScope, GROUPS};
use dioxus::prelude::*;

#[component]
pub(crate) fn SettingsPage(
    app: Signal<AppState>,
    on_close: EventHandler<()>,
    #[props(default = true)] active: bool,
    #[props(default)] initial_section: String,
    #[props(default)] initial_item: Option<String>,
    #[props(default)] skills_project: Option<String>,
    #[props(default)] mobile_section_route: bool,
    #[props(default)] mobile_layout: bool,
) -> Element {
    let mut navigation = use_signal(|| Navigation::new(&initial_section, mobile_section_route));
    let query = use_signal(String::new);
    let navigator = use_navigator();
    let mut route_state = navigation;
    use_effect(use_reactive!(|(
        initial_section,
        initial_item,
        mobile_section_route,
        mobile_layout,
        active,
    )| {
        if active {
            let mut next = route_state.peek().clone();
            next.route(
                &initial_section,
                mobile_section_route,
                mobile_layout,
                initial_item.clone(),
            );
            if next != *route_state.peek() {
                route_state.set(next);
            }
        }
    }));
    let on_select = EventHandler::new(move |tab: SettingsTab| {
        if !active {
            return;
        }
        navigation.with_mut(|nav| nav.select(tab));
        navigator.push(crate::routes::AppRoute::SettingsSection {
            section: tab.slug().into(),
        });
        crate::primitives::focus::request(if mobile_layout {
            "phone-settings-section-heading"
        } else {
            "settings-release-section-heading"
        });
    });
    // Wide pages: a link to any section opens the page that shows it.
    let on_page = EventHandler::new(move |page: catalog::DesktopPage| {
        if !active {
            return;
        }
        navigation.with_mut(|nav| nav.open_page(page));
        navigator.push(crate::routes::AppRoute::SettingsSection {
            section: page.slug().into(),
        });
        crate::primitives::focus::request("settings-release-section-heading");
    });
    let on_navigate = EventHandler::new(
        move |tab: SettingsTab| match catalog::DesktopPage::holding(tab) {
            Some(page) if !mobile_layout => on_page.call(page),
            _ => on_select.call(tab),
        },
    );
    let back_project = skills_project.clone();
    let on_back = EventHandler::new(move |()| {
        if !active {
            return;
        }
        let open_item =
            (!mobile_layout && navigation.peek().item.is_some()).then(|| navigation.peek().page);
        if let Some(page) = open_item {
            // Back from an item to its list.
            let route = match (&back_project, page) {
                (Some(project), catalog::DesktopPage::Skills) => {
                    crate::routes::AppRoute::ProjectSkills {
                        project: project.clone(),
                    }
                }
                _ => crate::routes::AppRoute::SettingsSection {
                    section: page.slug().into(),
                },
            };
            navigator.push(route);
            return;
        }
        if mobile_layout && navigation.peek().item.is_some() {
            // Back from a phone item to its list.
            let selected = navigation.peek().selected;
            match &back_project {
                Some(project) if selected == SettingsTab::Skills => {
                    navigator.push(crate::routes::AppRoute::ProjectSkills {
                        project: project.clone(),
                    });
                }
                _ => close_phone_item(navigator, selected.slug()),
            }
            return;
        }
        if mobile_layout && navigation.peek().section_open {
            navigation.with_mut(Navigation::back);
            navigator.replace(crate::routes::AppRoute::Settings {});
            crate::primitives::focus::request(&format!(
                "phone-settings-destination-{}",
                navigation.peek().selected.slug()
            ));
        } else {
            on_close.call(());
        }
    });
    crate::features::back::use_back_handler(move || {
        if !active {
            return false;
        }
        on_back.call(());
        true
    });
    let nav = navigation.read().clone();
    let index_active = active && !nav.section_open;
    let section_active = active && nav.section_open;
    let selected = nav.selected;
    let scoped_skills = selected == SettingsTab::Skills && skills_project.is_some();
    let scope = selected.scope(mobile_layout && !scoped_skills);
    consumer_catalogs::provide(app, active, selected);
    let styles = rsx! {
        style { dangerous_inner_html: include_str!("../../assets/settings-kit.css") }
        if mobile_layout { style { dangerous_inner_html: include_str!("../../assets/settings-crisp.css") } }
        style { dangerous_inner_html: include_str!("../../assets/settings-desktop-integrations.css") }
        style { dangerous_inner_html: include_str!("../../assets/settings-first-half.css") }
    };
    // Phone and desktop are separate trees. Navigation, the query and each
    // feature's own drafts survive a resize; mounted panels remount.
    if !mobile_layout {
        return rsx! {
            {styles}
            crate::components::desktop::settings::DesktopSettings { app, active, navigation, query, on_page, on_navigate, on_back, on_close }
        };
    }
    rsx! {
        {styles}
        Div { class: "settings-release", "data-compact": "true", "data-section-open": nav.section_open.to_string(),
            inert: if active { None } else { Some("") }, aria_hidden: (!active).to_string(),
            Aside { class: "settings-release-index", inert: if index_active { None } else { Some("") }, aria_hidden: (!index_active).to_string(),
                crate::components::mobile::settings::PhoneSettingsIndexBar { on_close }
                Nav { class: "settings-release-nav", aria_label: "Settings sections",
                    crate::components::mobile::settings::PhoneSettingsNav { query: query(), on_select,
                        crate::components::mobile::settings::PhoneSettingsSearch { query }
                        if query().trim().is_empty() { crate::features::identity::PhoneDeviceCard {} }
                    }
                }
            }
            Main { class: "settings-release-detail", inert: if section_active { None } else { Some("") }, aria_hidden: (!section_active).to_string(),
                crate::components::mobile::settings::PhoneSettingsPageBar { tab: selected, unknown: nav.unknown_route, on_back }
                panels::SettingsFeedback { app }
                if nav.unknown_route {
                    Section { class: "settings-release-unknown", role: "status",
                        p { "This settings link doesn't match a section." }
                        Button { class: "settings-release-action", onclick: move |_| { navigation.with_mut(Navigation::back); navigator.replace(crate::routes::AppRoute::Settings {}); }, "Settings index" }
                    }
                }
                // Keep every visited destination in stable catalog order rather
                // than visit order; selected/search/layout are never keys.
                for tab in SettingsTab::all().filter(|tab| nav.visited.contains(tab)) {
                    RetainedPanel { key: "{tab.slug()}", tab, app, compact: mobile_layout,
                        item: nav.item.clone().filter(|_| selected == tab),
                        active: !scoped_skills && nav.panel_active(tab, active, mobile_layout),
                        visible: !scoped_skills && !nav.unknown_route && selected == tab, on_navigate: on_select }
                }
                if let Some(project) = skills_project {
                    // Keep the ordinary Skills editor's draft separate from the URL's project.
                    RetainedPanel { key: "skills-project-{project}", tab: SettingsTab::Skills, app,
                        compact: true, skills_project: Some(project),
                        item: nav.item.clone().filter(|_| selected == SettingsTab::Skills),
                        active: nav.panel_active(SettingsTab::Skills, active, true),
                        visible: !nav.unknown_route && selected == SettingsTab::Skills, on_navigate: on_select }
                }
            }
        }
    }
}

/// The phone opens a list item (a bot, a project) over its section by route,
/// so Back closes it first.
pub(crate) fn open_phone_item(navigator: dioxus::router::Navigator, section: &str, item: String) {
    navigator.push(crate::routes::AppRoute::SettingsDetail {
        section: section.into(),
        item,
    });
}
pub(crate) fn close_phone_item(navigator: dioxus::router::Navigator, section: &str) {
    navigator.push(crate::routes::AppRoute::SettingsSection {
        section: section.into(),
    });
}

/// Tables and lists that need more room than the reading column.
/// Usage reports and pool tables need room (DESIGN.md); every other page uses
/// the standard reading column.
fn wide_panel(tab: SettingsTab) -> bool {
    matches!(tab, SettingsTab::QuotaUsage | SettingsTab::Providers)
}

#[component]
fn RetainedPanel(
    tab: SettingsTab,
    app: Signal<AppState>,
    active: bool,
    visible: bool,
    compact: bool,
    #[props(default)] skills_project: Option<String>,
    #[props(default)] item: Option<String>,
    on_navigate: EventHandler<SettingsTab>,
) -> Element {
    let wide = wide_panel(tab);
    rsx! {
        Div { class: "settings-release-panel", "data-destination": tab.slug(), "data-wide": wide.to_string(),
            hidden: !visible, inert: if active { None } else { Some("") }, aria_hidden: (!active).to_string(),
            RetainedSection { tab, app, active, compact, skills_project, item, on_navigate }
        }
    }
}

/// One section with its owner guard: edits made for a machine or project you
/// left are never applied to the current one.
#[component]
pub(crate) fn RetainedSection(
    tab: SettingsTab,
    app: Signal<AppState>,
    active: bool,
    compact: bool,
    #[props(default)] skills_project: Option<String>,
    #[props(default)] item: Option<String>,
    on_navigate: EventHandler<SettingsTab>,
) -> Element {
    // The scoped Skills component is keyed by its project rather than chat selection.
    let scope = tab.scope(compact && skills_project.is_none());
    let mut owner = use_signal(|| ownership::PanelOwner::capture(app, scope));
    let mut generation = use_signal(|| 0u64);
    let mut confirm_discard = use_signal(|| false);
    let current = owner.read().current(&app.read(), scope);
    rsx! {
            if !current {
                Section { class: "settings-release-scope-guard", role: "status",
                    p { "This page is for a machine or project you left. Its edits weren't applied." }
                    Button { class: "settings-release-action", onclick: move |_| if active { confirm_discard.set(true); }, "Discard these edits and open the current one…" }
                }
            }
            Div { class: "settings-release-body", hidden: !current, inert: if active && current { None } else { Some("") }, aria_hidden: (!(active && current)).to_string(),
                // Only deliberate scope-discard can change this key. Navigation,
                // refresh, resize, filters and close never do.
                AssembledPanel { key: "settings-owner-{generation}", tab, props: SettingsPanelProps { app, active: active && current, compact, skills_project, item, on_navigate } }
            }
            crate::primitives::motion::Presented { open: confirm_discard() && active,
            if confirm_discard() && active {
                crate::features::dialogs::ConfirmSettingsActionDialog {
                    title: "Discard these unsaved settings?".to_owned(),
                    description: "Discard this page's changes and open the current machine or project? Chat drafts and open files aren't affected.".to_owned(),
                    action: "Discard edits and open current".to_owned(),
                    on_cancel: move |_| confirm_discard.set(false),
                    on_confirm: move |_| {
                        if !active { return; }
                        owner.set(ownership::PanelOwner::capture(app, scope));
                        generation += 1;
                        confirm_discard.set(false);
                    },
                }
            }
            }
    }
}
