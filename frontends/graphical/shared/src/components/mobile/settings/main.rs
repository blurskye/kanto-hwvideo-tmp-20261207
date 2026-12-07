//! Phone-only settings navigation. Feature panels and drafts stay in SettingsPage.
mod connectors;
use crate::{
    features::settings::{catalog, kit::SkIcon, SettingsTab},
    primitives::controls::{Button, Div, Header, Input, Section},
};
pub(crate) use connectors::PhoneConnectorServices;
use dioxus::prelude::*;

pub(crate) fn title(tab: SettingsTab) -> &'static str {
    tab.title()
}

#[component]
pub(crate) fn PhoneSettingsIndexBar(on_close: EventHandler<()>) -> Element {
    rsx! {
        style { {include_str!("phone.css")} }
        style { {include_str!("panels.css")} }
        Header { class: "phone-settings-bar phone-settings-index-bar",
            Button { class: "phone-settings-back", aria_label: "Back to app", onclick: move |_| on_close.call(()), SkIcon { name: "back", size: 20 } }
            h1 { class: "phone-bar-title", "Settings" }
        }
    }
}

/// The search that leads the phone settings list.
#[component]
pub(crate) fn PhoneSettingsSearch(mut query: Signal<String>) -> Element {
    rsx! {
        label { class: "phone-settings-search",
            SkIcon { name: "search", size: 16 }
            Input { r#type: "search", aria_label: "Search settings", placeholder: "Search settings", value: query(),
                autocomplete: "off", spellcheck: "false",
                oninput: move |event: FormEvent| query.set(event.value()) }
        }
    }
}

#[component]
pub(crate) fn PhoneSettingsPageBar(
    tab: SettingsTab,
    unknown: bool,
    on_back: EventHandler<()>,
) -> Element {
    rsx! {
        Header { class: "phone-settings-bar phone-settings-page-bar",
            Button { class: "phone-settings-back", aria_label: "Back to settings", onclick: move |_| on_back.call(()), SkIcon { name: "back", size: 20 } }
            h1 { id: "phone-settings-section-heading", class: "phone-bar-title", tabindex: "-1",
                if unknown { "Settings section not found" } else { "{title(tab)}" }
            }
        }
    }
}

/// The index: whatever leads the list (search, this device), then each group's
/// sections. Shortcuts show only with a keyboard and pointer attached (CSS).
#[component]
pub(crate) fn PhoneSettingsNav(
    query: String,
    on_select: EventHandler<SettingsTab>,
    #[props(default)] children: Element,
) -> Element {
    let visible = |destination: &&catalog::Destination| catalog::matches(&query, destination);
    let count = catalog::GROUPS
        .iter()
        .flat_map(|group| group.destinations)
        .filter(visible)
        .count();
    rsx! {
        Div { class: "phone-settings-list",
            {children}
            for group in catalog::GROUPS.iter().filter(|group| group.destinations.iter().filter(visible).count() > 0) {
                Section { key: "{group.title}", class: "phone-settings-group", aria_label: group.title,
                    h2 { "{group.title}" }
                    Div { class: "phone-settings-card",
                        for destination in group.destinations.iter().filter(visible) {
                            Button { key: "{destination.slug}", id: "phone-settings-destination-{destination.slug}", class: "phone-settings-link",
                                onclick: { let tab = destination.tab; move |_| on_select.call(tab) },
                                span { class: "phone-settings-icon", SkIcon { name: destination.icon, size: 18 } }
                                span { "{title(destination.tab)}" }
                                SkIcon { name: "right", size: 16 }
                            }
                        }
                    }
                }
            }
            if count == 0 { p { class: "phone-settings-note", role: "status", "No settings found" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(query: String) -> Element {
        rsx! { PhoneSettingsNav { query, on_select: |_| {} } }
    }

    fn render(query: &str) -> String {
        let mut dom = VirtualDom::new_with_props(scene, query.to_owned());
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn phone_index_lists_the_mock_groups_in_order() {
        let html = render("");
        assert_eq!(html.matches("class=\"phone-settings-card\"").count(), 5);
        assert_eq!(html.matches("class=\"phone-settings-link\"").count(), 27);
        let groups: Vec<_> = catalog::GROUPS.iter().map(|g| g.title).collect();
        assert_eq!(groups, ["App", "AI", "Tools", "Machine", "Data & updates"]);
        let mut at = 0;
        for title in [
            "General",
            "Appearance",
            "Notifications",
            "Shortcuts",
            "Providers",
            "Models",
            "Model overrides",
            "Model serving",
            "Agents",
            "Bots",
            "Prompts",
            "Memory",
            "Media &#38; voice",
            "Usage",
            "Tools &#38; permissions",
            "Extensions &#38; MCP",
            "Skills",
            "Connectors",
            "Hooks",
            "Editor &#38; terminal",
            "Browser",
            "Machines",
            "Projects",
            "Secrets",
            "Storage",
            "Import &#38; export",
            "About",
        ] {
            let found = html[at..]
                .find(&format!("<span>{title}</span>"))
                .unwrap_or_else(|| panic!("{title}: {html}"));
            at += found;
        }
        for tab in SettingsTab::all() {
            let listed =
                html.contains(&format!("id=\"phone-settings-destination-{}\"", tab.slug()));
            assert_eq!(listed, tab.listed(), "{tab:?}");
        }
        // Icons are line icons; the chevron is an icon, never a typed glyph.
        assert!(!html.contains('›') && html.contains("lucide-icon"));
    }

    #[test]
    fn search_finds_folded_sections_on_the_page_that_shows_them() {
        for (query, tab) in [
            ("quiet HOURS", SettingsTab::Notifications),
            ("skill.md", SettingsTab::Skills),
            ("paired devices", SettingsTab::Machines),
            ("proxy", SettingsTab::Machines),
            ("diagnostics logs", SettingsTab::AboutUpdates),
        ] {
            assert!(
                render(query).contains(&format!("phone-settings-destination-{}", tab.slug())),
                "{query}"
            );
        }
        assert!(!render("timezone").contains("phone-settings-destination-schedules"));
        assert!(render("unmatched-📄").contains("No settings found"));
    }

    #[test]
    fn phone_bars_have_a_back_arrow_and_a_title() {
        fn scene() -> Element {
            rsx! {
                PhoneSettingsIndexBar { on_close: |_| {} }
                PhoneSettingsPageBar { tab: SettingsTab::App, unknown: false, on_back: |_| {} }
            }
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Back to app") && html.contains(">Settings</h1>"));
        assert!(html.contains("Back to settings") && html.contains(">General</h1>"));
        assert!(html.contains("tabindex=\"-1\"") && !html.contains("Search settings"));
    }
}
