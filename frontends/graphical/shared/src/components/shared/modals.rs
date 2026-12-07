mod search;
use search::SearchModal;

use crate::primitives::controls::Div;
use dioxus::prelude::*;

pub(crate) use crate::features::dialogs::NoSubagentsDialog;
pub(crate) use crate::features::settings::SettingsPage;
use crate::models::{AppState, ModalView};

#[cfg(test)]
use crate::features::exported_tools::group_exported_tools;
#[cfg(test)]
use crate::features::provider_settings::ProviderLogo;
#[cfg(test)]
use crate::features::settings_controls::{
    model_picker_value, parse_model_picker_value, settings_group_matches, settings_match,
    SettingsTab,
};
#[cfg(test)]
use kanto_contracts::providers::tools::ExportedToolBindingView;

pub(crate) fn open_search(mut app: Signal<AppState>) {
    app.with_mut(|state| {
        state.ui.project_selection_view = crate::features::draft::Edit::default();
        state.ui.active_modal = Some(ModalView::Search);
    });
}

#[component]
pub(crate) fn ModalLayer(
    mut app: Signal<AppState>,
    on_close: EventHandler<()>,
    on_load_chat: Callback<usize, Result<(), &'static str>>,
) -> Element {
    let current = app.read().ui.active_modal;
    let mut previous = use_signal(|| current);
    use_effect(use_reactive!(|current| {
        if current.is_some() {
            previous.set(current);
        }
    }));
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion(*a.system.read()));
    use_resource(use_reactive!(|current, reduced| async move {
        if current.is_none() {
            if !reduced {
                futures_timer::Delay::new(std::time::Duration::from_millis(240)).await;
            }
            previous.set(None);
        }
    }));
    let leaving = current.is_none();
    let leaving = use_memo(use_reactive!(|leaving| leaving));
    use_context_provider(|| crate::primitives::motion::Exit(leaving));
    let mobile = crate::routes::use_adaptive_layout()() == crate::routes::AdaptiveLayout::Mobile;
    rsx! {if let Some(modal)=current.or_else(||previous()) {
        Div {class:"native-modal-presentation","data-open":current.is_some().to_string(),"data-mobile":mobile.to_string(),
            inert:if current.is_some(){None}else{Some("")},aria_hidden:current.is_none().to_string(),
            ModalContent {key:"{modal:?}",app,modal,mobile,on_close,on_load_chat}
        }
    }}
}

#[component]
fn ModalContent(
    app: Signal<AppState>,
    modal: ModalView,
    mobile: bool,
    on_close: EventHandler<()>,
    on_load_chat: Callback<usize, Result<(), &'static str>>,
) -> Element {
    let snapshot = app.read();
    // A bot editor opened on the phone stays mounted if the layout widens.
    if modal == ModalView::CreateBot {
        return rsx! {
            crate::components::shared::bots::BotPage { app, on_close }
        };
    }
    // Phones get the platform surfaces, never the desktop dialog shell.
    if mobile {
        match modal {
            ModalView::Settings => {
                return rsx! {
                    crate::components::shared::modals::SettingsPage { app, on_close, mobile_layout: true }
                };
            }
            _ => {}
        }
    }

    rsx! {
        Div {
            class: "kanto-search-overlay fixed inset-0 z-[2000] flex items-center justify-center p-3",
            onclick: move |_| on_close.call(()),
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default();
                event.stop_propagation();
                on_close.call(())
            },
            match modal {
                ModalView::Settings => rsx! {
                    SettingsPage { app, on_close, mobile_layout: mobile }
                },
                ModalView::Search => rsx! {
                    SearchModal {
                        app,
                        projects: crate::features::projects::catalog(&snapshot),
                        on_close,
                        on_load_chat,
                    }
                },
                ModalView::CreateBot => rsx! {},
                ModalView::OpenDirectory => rsx! {
                    crate::features::projects::AddProjectDialog { app, start: crate::features::projects::AddPage::Local, mobile, on_close }
                },
                ModalView::CreateProject => rsx! {
                    crate::features::projects::AddProjectDialog { app, start: crate::features::projects::AddPage::Sources, mobile, on_close }
                },
                ModalView::RecoveredDrafts => rsx! {
                    crate::features::recovered_drafts::RecoveredDraftsDialog { app, on_close }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_picker_values_round_trip_provider_and_model() {
        let encoded = model_picker_value("provider", "model:variant");
        assert_eq!(
            parse_model_picker_value(&encoded),
            Some(("provider".into(), "model:variant".into()))
        );
    }

    #[test]
    fn settings_information_architecture_has_distinct_titles() {
        let tabs = SettingsTab::all().collect::<Vec<_>>();
        assert_eq!(tabs.len(), 31);
        assert_eq!(SettingsTab::Browser.title(), "Browser");
        let titles = tabs.iter().copied().map(SettingsTab::title);
        let unique = titles
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(unique.len(), tabs.len());
    }

    #[test]
    fn settings_search_matches_all_words_and_any_group_item() {
        assert!(settings_match(
            "dark scale",
            "appearance theme dark scale font motion"
        ));
        assert!(!settings_match(
            "dark provider",
            "appearance theme dark scale font motion"
        ));
        assert!(settings_group_matches(
            "oauth",
            &["models providers accounts oauth api keys", "provider tools"]
        ));
    }

    #[test]
    fn provider_logo_keeps_the_adapter_svg_as_an_unescaped_leaf() {
        let mut dom = VirtualDom::new(
            || rsx! {ProviderLogo {logo_svg:r#"<svg viewBox="0 0 24 24"><path id="adapter-mark" d="M1 1h2v2z"/></svg>"#}},
        );
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("<svg viewBox="));
        assert!(html.contains("id=\"adapter-mark\""));
    }

    #[test]
    fn provider_tools_are_grouped_without_reordering_providers() {
        let view = |name: &str, provider: &str| ExportedToolBindingView {
            name: name.into(),
            label: name.into(),
            description: String::new(),
            provider_id: provider.into(),
            provider_label: provider.into(),
            experimental: false,
            enabled: true,
            account_id: None,
            authorization_policy: "account_enabled".into(),
            accounts: Vec::new(),
        };
        let groups = group_exported_tools(vec![
            view("a.one", "A"),
            view("b.one", "B"),
            view("a.two", "A"),
        ]);
        assert_eq!(groups[0].0, "A");
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(groups[1].0, "B");
    }
}
