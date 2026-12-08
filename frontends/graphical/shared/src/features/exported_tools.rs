//! Provider-published tool bindings. Publisher is immutable, credentials stay in runtime.
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::settings_controls::SettingsSwitch;
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Input, Section};
use dioxus::prelude::*;
use kanto_contracts::providers::tools::{
    ExportedToolBindingView, UpdateExportedToolBindingRequest,
};

/// No numeric fallback/default is invented. One eligible connection needs no
/// chooser; multiple connections require an explicit saved pin in this contract.
fn eligible_binding(tool: &ExportedToolBindingView) -> Option<String> {
    match &tool.account_id {
        Some(id) => tool
            .accounts
            .iter()
            .any(|a| &a.id == id)
            .then(|| id.clone()),
        None => (tool.accounts.len() == 1).then(|| tool.accounts[0].id.clone()),
    }
}
#[component]
pub(crate) fn ProviderToolsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default)] on_connect: Option<EventHandler<String>>,
    #[props(default = true)] compact: bool,
) -> Element {
    let mut tools =
        use_resource(move || crate::features::connections::capture(app).exported_tools());
    let content = rsx! {
        Div { class: "settings-provider-tools-heading flex items-start justify-between gap-4 border-b border-kanto-border pb-3", "data-phone": compact.to_string(),
            if compact { h2 { class: "phone-provider-tools-title", "Provider tools" } }
            else {
                Div { h1 { class: "m-0 text-xl font-semibold max-[760px]:hidden", "Provider tools" }
                    p { class: "text-xs text-kanto-muted", "Provider tools use their own account, separate from the chat model. Permissions still apply." } }
            }
            Button { class: "kanto-button", aria_label: "Refresh provider tools", disabled: !active, onclick: move |_| tools.restart(),
                if compact {
                    svg { view_box: "0 0 24 24", fill: "none", stroke: "currentColor", stroke_width: "1.5", "aria-hidden": "true", path { d: "M3 4v6h6M3 10a9 9 0 1 1 1 8" } }
                } else { "Refresh" }
            }
        }
        match tools() {
            None => rsx! {},
            Some(Err(_)) => rsx! { p { class: "py-6 text-xs text-kanto-danger", role: "alert", "Couldn't load tool connections." } },
            Some(Ok(items)) if items.is_empty() => rsx! { p { class: "py-6 text-xs text-kanto-muted", "No provider tools are available for your account." } },
            Some(Ok(items)) => {
                let groups = visible_groups(items);
                rsx! {
                    if groups.is_empty() {
                        Div { class: "settings-provider-empty", "Connect an account in Providers & accounts to use provider tools." }
                    }
                    for (provider, rows) in groups {
                        Section { key: "{rows[0].provider_id}", class: "settings-provider-tool-group mt-5",
                            h2 { class: "text-sm font-medium", "{provider}" }
                            for tool in rows {
                                ProviderToolRow { key: "{tool.provider_id}/{tool.name}", app, tool, tools, active, on_connect, compact }
                            }
                        }
                    }
                }
            },
        }
    };
    if compact {
        rsx! { Div { class: "settings-provider-tools-phone", {content} } }
    } else {
        rsx! { Div { class: "settings-provider-tools", {content} } }
    }
}
fn visible_groups(
    mut tools: Vec<ExportedToolBindingView>,
) -> Vec<(String, Vec<ExportedToolBindingView>)> {
    tools.retain(|tool| !tool.accounts.is_empty() || tool.enabled);
    group_exported_tools(tools)
}

pub(crate) fn needs_account_chooser(tool: &ExportedToolBindingView) -> bool {
    tool.accounts.len() > 1 || (tool.accounts.len() == 1 && eligible_binding(tool).is_none())
}

pub(crate) fn group_exported_tools(
    tools: Vec<ExportedToolBindingView>,
) -> Vec<(String, Vec<ExportedToolBindingView>)> {
    let mut groups: Vec<(String, Vec<ExportedToolBindingView>)> = Vec::new();
    for tool in tools {
        if let Some((_, items)) = groups.iter_mut().find(|(_, rows)| {
            rows.first()
                .is_some_and(|row| row.provider_id == tool.provider_id)
        }) {
            items.push(tool);
        } else {
            groups.push((tool.provider_label.clone(), vec![tool]));
        }
    }
    groups
}
#[component]
pub(crate) fn ProviderToolRow(
    app: Signal<AppState>,
    tool: ExportedToolBindingView,
    mut tools: Resource<
        Result<Vec<ExportedToolBindingView>, kanto_client::connection::ClientError>,
    >,
    #[props(default = true)] active: bool,
    #[props(default)] on_connect: Option<EventHandler<String>>,
    #[props(default = true)] compact: bool,
) -> Element {
    let navigator = use_navigator();
    let mut busy = use_signal(|| false);
    let mut uncertain = use_signal(|| false);
    let mut details_open = use_signal(|| false);
    let account = eligible_binding(&tool);
    let options = tool
        .accounts
        .iter()
        .map(|a| DropdownOption {
            value: a.id.clone(),
            label: a.label.clone(),
        })
        .collect::<Vec<_>>();
    let has_accounts = !options.is_empty();
    let enabled = tool.enabled; // Configured intent is distinct from current eligibility.
    let name = tool.name.clone();
    let toggle_name = name.clone();
    let expected_account_id = tool.account_id.clone();
    let toggle_expected_account_id = expected_account_id.clone();
    let current_account = account
        .clone()
        .or_else(|| enabled.then(|| tool.account_id.clone()).flatten());
    let publisher = tool.provider_id.clone();
    rsx! {
        article { class: "settings-provider-tool-row grid min-h-11 grid-cols-[minmax(0,1fr)_auto] items-center gap-3 border-b border-kanto-border py-3",
            Div { class: "min-w-0",
                Div { class: "flex flex-wrap items-baseline gap-2",
                    Button { class: "settings-provider-tool-title", onclick: move |_| details_open.set(true), "{tool.label}" }
                    if tool.experimental { span { class: "text-xs text-kanto-secondary", "Experimental" } }
                }
                Fragment {
                    small { class: "settings-provider-tool-account", "{tool.provider_label}",
                        if let Some(account) = tool.accounts.iter().find(|a| Some(&a.id) == account.as_ref()) { " · {account.label}" }
                    }
                }
                if active && details_open() {
                    crate::features::dialogs::SettingsDialog { title: tool.label.clone(), on_close: move |_| details_open.set(false),
                        p { "Publisher: {tool.provider_label}. {tool.description}" }
                        p { "Permission: {tool.authorization_policy}" }
                        p { "Choose one account; pools aren't supported." }
                    }
                }
                if needs_account_chooser(&tool) {
                    Div { class: "mt-2 max-w-[320px]",
                        if account.is_none() { p { class: "text-xs text-kanto-secondary", "Choose a compatible connection before enabling." } }
                        Dropdown { value: account.clone().unwrap_or_default(), options, aria_label: format!("Connection for {} ({})", tool.label, tool.provider_label), searchable: true,
                            on_change: move |next: String| {
                                if !active || busy() || uncertain() { return; }
                                let request = crate::features::connections::capture(app).update_exported_tool(UpdateExportedToolBindingRequest { tool_name: name.clone(), expected_account_id: expected_account_id.clone(), expected_enabled: tool.enabled, account_id: next, enabled: tool.enabled });
                                busy.set(true);
                                spawn(async move {
                                    match request.await {
                                        Ok(_) => tools.restart(),
                                        Err(kanto_client::connection::ClientError::StaleContext) => {},
                                        Err(_) => { uncertain.set(true); crate::features::notice::show(app, "Couldn't confirm the save. Refresh before changing it again."); },
                                    }
                                    busy.set(false);
                                });
                            }
                        }
                    }
                }
                if !has_accounts { p { class: "text-xs text-kanto-muted", "No signed-in {tool.provider_label} account." } }
                if tool.account_id.is_some() && account.is_none() { p { class: "text-xs text-kanto-secondary", "The saved account isn't available. Choose another." } }
                if uncertain() {
                    Button { class: "kanto-button", disabled: !active || busy(), onclick: move |_| {
                        let request = crate::features::connections::capture(app).exported_tools();
                        busy.set(true);
                        spawn(async move {
                            match request.await {
                                Ok(_) => { uncertain.set(false); tools.restart(); },
                                Err(kanto_client::connection::ClientError::StaleContext) => {},
                                Err(_) => crate::features::notice::show(app, "Couldn't load accounts. This tool stays off until they load."),
                            }
                            busy.set(false);
                        });
                    }, "Load saved connection" }
                }
            }
            Div { class: "flex items-center gap-2",
                if !has_accounts { Button { class: "kanto-button", disabled: !active, onclick: move |_| { if let Some(connect) = on_connect { connect.call(publisher.clone()); } else { navigator.push(crate::routes::AppRoute::SettingsSection { section: "providers".into() }); } }, "Connect" } }
                label { class: "grid min-h-11 min-w-11 place-items-center", aria_label: format!("Enable {}", tool.label),
                    Input { class: "sr-only", r#type: "checkbox", checked: enabled, disabled: !active || current_account.is_none() || busy() || uncertain(), aria_label: format!("Enable {}", tool.label), onchange: move |_| {
                        let Some(account_id) = current_account.clone() else { return; };
                        if !active || busy() || uncertain() { return; }
                        let request = crate::features::connections::capture(app).update_exported_tool(UpdateExportedToolBindingRequest { tool_name: toggle_name.clone(), expected_account_id: toggle_expected_account_id.clone(), expected_enabled: tool.enabled, account_id, enabled: !tool.enabled });
                        busy.set(true);
                        spawn(async move {
                            match request.await {
                                Ok(_) => tools.restart(),
                                Err(kanto_client::connection::ClientError::StaleContext) => {},
                                Err(_) => { uncertain.set(true); crate::features::notice::show(app, "Couldn't confirm the change. Refresh before changing it again."); },
                            }
                            busy.set(false);
                        });
                    } }
                    SettingsSwitch { enabled }
                }
            }
        }
    }
}
/// The provider tools as the wide Tools page shows them: one search choice on
/// the Web search row, the rest as rows in the same card.
pub(crate) type ExportedTools =
    Resource<Result<Vec<ExportedToolBindingView>, kanto_client::connection::ClientError>>;
pub(crate) fn is_search_tool(tool: &ExportedToolBindingView) -> bool {
    format!("{} {}", tool.name, tool.label)
        .to_lowercase()
        .contains("search")
}
/// Picking a search provider turns its search tool on and the other search tools off.
pub(crate) fn search_choice_requests(
    tools: &[ExportedToolBindingView],
    chosen: &str,
) -> Vec<UpdateExportedToolBindingRequest> {
    tools
        .iter()
        .filter(|tool| is_search_tool(tool))
        .filter_map(|tool| {
            let account = eligible_binding(tool);
            let on = tool.name == chosen;
            if on == tool.enabled && (!on || tool.account_id == account) {
                return None;
            }
            let account_id = account.clone().or_else(|| tool.account_id.clone())?;
            (!on || account.is_some()).then(|| UpdateExportedToolBindingRequest {
                tool_name: tool.name.clone(),
                expected_account_id: tool.account_id.clone(),
                expected_enabled: tool.enabled,
                account_id,
                enabled: on,
            })
        })
        .collect()
}
fn inventory_ready(tools: ExportedTools) -> bool {
    tools.state().cloned() == UseResourceState::Ready
        && tools.with(|result| matches!(result, Some(Ok(_))))
}

/// Sends the changes in order, then reloads what was saved.
fn send_updates(
    app: Signal<AppState>,
    mut tools: ExportedTools,
    mut busy: Signal<bool>,
    requests: Vec<UpdateExportedToolBindingRequest>,
) {
    if requests.is_empty() || busy() || !inventory_ready(tools) {
        return;
    }
    let connection = crate::features::connections::capture(app);
    let pending = requests
        .into_iter()
        .map(|request| connection.update_exported_tool(request))
        .collect::<Vec<_>>();
    busy.set(true);
    spawn(async move {
        for request in pending {
            match request.await {
                Ok(_) => {}
                Err(kanto_client::connection::ClientError::StaleContext) => break,
                Err(_) => {
                    crate::features::notice::show(
                        app,
                        "Couldn't confirm the change. Refresh before changing it again.",
                    );
                    break;
                }
            }
        }
        tools.restart();
        busy.set(false);
    });
}
fn connect(
    on_connect: Option<EventHandler<String>>,
    navigator: dioxus::router::Navigator,
    provider: String,
) {
    match on_connect {
        Some(connect) => connect.call(provider),
        None => {
            navigator.push(crate::routes::AppRoute::SettingsSection {
                section: "providers".into(),
            });
        }
    }
}
/// The Web search row's provider choice. Only providers with a signed-in account are offered.
#[component]
pub(crate) fn DesktopSearchChoice(
    app: Signal<AppState>,
    tools: ExportedTools,
    busy: Signal<bool>,
    #[props(default)] disabled: bool,
    #[props(default)] on_connect: Option<EventHandler<String>>,
) -> Element {
    let navigator = use_navigator();
    let items = tools().and_then(Result::ok).unwrap_or_default();
    let search = items
        .iter()
        .filter(|tool| is_search_tool(tool))
        .cloned()
        .collect::<Vec<_>>();
    if search.is_empty() {
        return rsx! {};
    }
    let options = search
        .iter()
        .filter(|tool| eligible_binding(tool).is_some())
        .map(|tool| DropdownOption {
            value: tool.name.clone(),
            label: tool.provider_label.clone(),
        })
        .collect::<Vec<_>>();
    let locked = disabled || busy() || !inventory_ready(tools);
    if options.is_empty() {
        let Some(tool) = search.iter().find(|tool| tool.accounts.is_empty()) else {
            return rsx! {};
        };
        let provider = tool.provider_id.clone();
        return rsx! {
            Button { r#type: "button", class: "sk-btn", disabled: locked, onclick: move |_| connect(on_connect, navigator, provider.clone()), "Connect" }
        };
    }
    let value = search
        .iter()
        .find(|tool| tool.enabled && eligible_binding(tool).is_some())
        .map(|tool| tool.name.clone())
        .unwrap_or_default();
    rsx! {
            div { class: "sk-control-narrow tl-search", inert: locked.then_some(""),
                Dropdown { value, options, aria_label: "Search provider", placeholder: "Choose",
                    on_change: move |chosen: String| {
                        if !disabled {
                            send_updates(app, tools, busy,
    search_choice_requests(&search, &chosen));
                        }
                    } }
            }
        }
}
/// A provider tool or the account chooser for a search provider.
#[component]
pub(crate) fn DesktopProviderRow(
    app: Signal<AppState>,
    tool: ExportedToolBindingView,
    tools: ExportedTools,
    busy: Signal<bool>,
    #[props(default)] disabled: bool,
    #[props(default)] on_connect: Option<EventHandler<String>>,
) -> Element {
    let navigator = use_navigator();
    let account = eligible_binding(&tool);
    let search = is_search_tool(&tool);
    let locked = disabled || busy() || !inventory_ready(tools);
    let options = tool
        .accounts
        .iter()
        .map(|a| DropdownOption {
            value: a.id.clone(),
            label: a.label.clone(),
        })
        .collect::<Vec<_>>();
    let pick = tool.clone();
    let flip = tool.clone();
    let switch_account = account.clone();
    let provider = tool.provider_id.clone();
    rsx! {
            crate::features::settings::kit::SkRow { title: tool.label.clone(), meta: tool.provider_label.clone(),
                end: rsx! {
                    if tool.experimental { span { class: "sk-chip", "Beta" } }
                    if options.is_empty() {
                        Button { r#type: "button", class: "sk-btn", disabled: locked, onclick: move |_| connect(on_connect, navigator, provider.clone()), "Connect" }
                    } else {
                        if needs_account_chooser(&tool) {
                            div { class: "sk-control-narrow", inert: locked.then_some(""),
                                Dropdown { value: account.clone().unwrap_or_default(), options, aria_label: format!("Connection for {}", tool.label), placeholder: "Choose",
                                    on_change: move |next: String| {
                                        if disabled || busy() || *tools.state().peek() != UseResourceState::Ready {
                                            return;
                                        }
                                        let inventory = tools.peek();
                                        let Some(Ok(items)) = inventory.as_ref() else { return; };
                                        let Some(current) = items.iter().find(|tool| *tool == &pick) else { return; };
                                        let would_enable_second_search = search
                                            && eligible_binding(current).is_none()
                                            && items.iter().any(|other| {
                                                other.name != current.name
                                                    && is_search_tool(other)
                                                    && other.enabled
                                                    && eligible_binding(other).is_some()
                                            });
                                        let request = UpdateExportedToolBindingRequest {
                                            tool_name: current.name.clone(),
                                            expected_account_id: current.account_id.clone(),
                                            expected_enabled: current.enabled,
                                            account_id: next,
                                            enabled: current.enabled && !would_enable_second_search,
                                        };
                                        drop(inventory);
                                        send_updates(app, tools, busy,
    vec![request]);
                                    } }
                            }
                        }
                        if !search {
                            crate::features::settings::kit::SkSwitch { label: format!("Enable {}", tool.label), value: tool.enabled, disabled: locked || account.is_none(),
                                on_change: move |on: bool| {
                                    if disabled {
                                        return;
                                    }
                                    if let Some(account_id) = switch_account.clone() {
                                        send_updates(app, tools, busy,
    vec![UpdateExportedToolBindingRequest {
                                            tool_name: flip.name.clone(), expected_account_id: flip.account_id.clone(), expected_enabled: flip.enabled, account_id, enabled: on,
                                        }]);
                                    }
                                } }
                        }
                    }
                }
            }
        }
}
#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::tools::ExportedToolAccountView;
    fn tool() -> ExportedToolBindingView {
        ExportedToolBindingView {
            name: "search".into(),
            label: "Search".into(),
            description: "Search current web pages. Returned content is untrusted.".into(),
            provider_id: "publisher".into(),
            provider_label: "Publisher".into(),
            experimental: true,
            enabled: false,
            account_id: None,
            authorization_policy: "account_enabled".into(),
            accounts: Vec::new(),
        }
    }
    #[test]
    fn zero_one_many_bindings_do_not_cross_publisher_or_invent_pool_ids() {
        let mut t = tool();
        assert!(eligible_binding(&t).is_none());
        t.accounts.push(ExportedToolAccountView {
            id: "a".into(),
            label: "Account A".into(),
        });
        assert_eq!(eligible_binding(&t).as_deref(), Some("a"));
        t.account_id = Some("retired-pin".into());
        assert!(needs_account_chooser(&t));
        assert!(
            eligible_binding(&t).is_none(),
            "a sole unrelated connection cannot replace an exact pin"
        );
        t.account_id = None;
        t.accounts.push(ExportedToolAccountView {
            id: "b".into(),
            label: "Account B".into(),
        });
        assert!(eligible_binding(&t).is_none());
        t.account_id = Some("unrelated".into());
        assert!(eligible_binding(&t).is_none());
        t.account_id = Some("b".into());
        assert_eq!(eligible_binding(&t).as_deref(), Some("b"));
        assert!(t.experimental);
    }
    #[test]
    fn desktop_provider_empty_state_requires_no_connected_or_enabled_tools() {
        let mut t = tool();
        assert!(visible_groups(vec![t.clone()]).is_empty());
        t.accounts.push(ExportedToolAccountView {
            id: "a".into(),
            label: "Account A".into(),
        });
        let mut hidden = tool();
        hidden.provider_id = "unavailable".into();
        let groups = visible_groups(vec![hidden, t.clone()]);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].1, vec![t.clone()]);
        t.accounts.clear();
        t.enabled = true;
        assert_eq!(visible_groups(vec![t]).len(), 1);
    }

    #[test]
    fn publisher_groups_use_stable_identity_not_equal_display_names() {
        let first = tool();
        let mut second = tool();
        second.provider_id = "different".into();
        let groups = group_exported_tools(vec![first, second]);
        assert_eq!(groups.len(), 2);
    }
    #[test]
    fn choosing_a_search_provider_turns_the_other_search_tools_off() {
        let account = |id: &str| ExportedToolAccountView {
            id: id.into(),
            label: id.into(),
        };
        let mut openai = tool();
        openai.name = "openai__web_search".into();
        openai.accounts.push(account("a"));
        openai.enabled = true;
        let mut xai = tool();
        xai.name = "xai__web_search".into();
        xai.accounts.push(account("b"));
        let mut other = tool();
        other.name = "image".into();
        other.label = "Images".into();
        other.accounts.push(account("c"));
        let requests = search_choice_requests(&[openai, xai, other], "xai__web_search");
        assert_eq!(requests.len(), 2);
        assert!(requests
            .iter()
            .any(|r| r.tool_name == "openai__web_search" && !r.enabled));
        assert!(requests
            .iter()
            .any(|r| r.tool_name == "xai__web_search" && r.enabled && r.account_id == "b"));
    }
}
