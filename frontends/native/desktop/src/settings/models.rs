//! AI › Models: rules for every model, one provider's models, or one model, read from the
//! authenticated account catalogs. Each row opens its rule page (model_rule.rs).

use super::catalog::Page;
use super::detail::{Trail, TrailEvent};
use super::layout::{card, compact_section, empty, link_row, row_icon, search_box, section_title};
use super::model_rule::{
    codemode_short, model_line, provider_groups, rule_notes, RuleDetail, RuleKey,
};
use super::pools::PoolsPage;
use super::prompt_stack::OpenPrompt;
use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::session::Session;
use crate::theme::{px, Theme, TEXT_SMALL};
use gpui::{
    div, prelude::*, svg, ClickEvent, Context, Entity, EventEmitter, Render, SharedString,
    Subscription, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::events::{subscribe, tokio_sleeper, Update};
use kanto_client::native::NativeConnection;
use kanto_client::providers::{ProviderAccountsConnection, ProviderCatalogConnection};
use kanto_contracts::configuration::Configuration;
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_contracts::prompts::LibraryPrompt;
use kanto_contracts::providers::catalog::AccountCatalog;
use kanto_contracts::providers::inventory::all_providers;
use kanto_contracts::providers::model_rules::SummaryModel;

use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

#[derive(Default)]
pub(super) struct Catalogs {
    pub(super) accounts: Arc<[AccountCatalog]>,
    labels: HashMap<(String, String), String>,
    unavailable: Vec<String>,
}

impl Catalogs {
    pub(super) fn is_complete(&self) -> bool {
        self.unavailable.is_empty()
    }

    /// A model's name as the catalog of any account with it says, or its id.
    pub(super) fn model_name(&self, provider_id: &str, model_id: &str) -> String {
        self.accounts
            .iter()
            .filter(|catalog| catalog.provider_id == provider_id)
            .flat_map(|catalog| catalog.models.iter())
            .find(|model| model.id == model_id)
            .map_or(model_id, |model| {
                super::model_rule::model_name(&model.label, &model.id)
            })
            .to_owned()
    }

    /// The account's name as its owner labelled it, or its id.
    pub(super) fn account_name<'a>(&'a self, catalog: &'a AccountCatalog) -> &'a str {
        self.labels
            .get(&(catalog.provider_id.clone(), catalog.account_id.clone()))
            .filter(|label| !label.trim().is_empty())
            .map_or(catalog.account_id.as_str(), String::as_str)
    }
}

/// Asks Settings to show the Agents page.
pub(super) struct OpenAgents;

pub struct ModelsPage {
    pub(super) session: Session,
    pub(super) trail: Entity<Trail>,
    pub(super) catalogs: Option<Catalogs>,
    pools: Option<Entity<PoolsPage>>,
    watch: Option<Task<()>>,
    loading: bool,
    catalog_pending: bool,
    search: Entity<TextInput>,
    pub(super) configuration: Option<Configuration>,
    configuration_loading: bool,
    pub(super) configuration_pending: bool,
    configuration_failed: bool,
    pub(super) saving: bool,
    /// A change made while another was saving; it goes once that one is back.
    pub(super) queued: bool,
    pub(super) rule: Option<RuleDetail>,
    pub(super) library: Option<Vec<LibraryPrompt>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenPrompt> for ModelsPage {}
impl EventEmitter<OpenAgents> for ModelsPage {}

impl ModelsPage {
    /// A model's name as the loaded catalogs say, or its id before they load.
    fn model_name(&self, provider_id: &str, model_id: &str) -> String {
        self.catalogs.as_ref().map_or_else(
            || model_id.to_owned(),
            |catalogs| catalogs.model_name(provider_id, model_id),
        )
    }

    pub(super) const TITLE: &'static str = "Models";

    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx, "Search models", false, false).tab_stop());
        let changes = cx.subscribe(&search, |_: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                cx.notify();
            }
        });
        let crumbs = cx.subscribe(&trail, |page: &mut Self, _, event: &TrailEvent, cx| {
            if let TrailEvent::Close {
                page: Page::Models, ..
            } = event
            {
                if page.rule.is_some() {
                    page.flush_rule(cx);
                    page.rule = None;
                    cx.notify();
                }
            }
        });
        Self {
            session,
            trail,
            catalogs: None,
            pools: None,
            watch: None,
            loading: false,
            catalog_pending: false,
            search,
            configuration: None,
            configuration_loading: false,
            configuration_pending: false,
            configuration_failed: false,
            saving: false,
            queued: false,
            rule: None,
            library: None,
            _subscriptions: vec![changes, crumbs],
        }
    }

    pub(super) fn set_pools(&mut self, pools: Entity<PoolsPage>) {
        self.pools = Some(pools);
    }

    pub(super) fn on_open(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            self.watch = Some(watch_changes(&self.session, Self::refresh, cx));
        }
        self.load_configuration(cx);
        self.load_catalogs(cx);
    }

    fn refresh(&mut self, changes: u8, cx: &mut Context<Self>) {
        if changes & CONFIGURATION != 0 {
            self.load_configuration(cx);
        }
        if changes & CATALOGS != 0 {
            self.load_catalogs(cx);
        }
        if let Some(pools) = &self.pools {
            pools.update(cx, |page, cx| {
                if changes & CONFIGURATION != 0 {
                    page.refresh_configuration(cx);
                }
                if changes & POOLS != 0 {
                    page.reload(cx);
                }
            });
        }
    }

    fn load_catalogs(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.catalog_pending = true;
            return;
        }
        self.loading = true;
        let connection = self.session.connection.clone();
        super::layout::run(
            cx,
            async move { read_catalogs(&connection).await.map_err(|_| String::new()) },
            Self::finish_catalogs,
        );
    }

    fn finish_catalogs(&mut self, result: Result<Catalogs, String>, cx: &mut Context<Self>) {
        if let Some(pools) = &self.pools {
            let accounts = result
                .as_ref()
                .ok()
                .filter(|snapshot| snapshot.is_complete())
                .map(|snapshot| {
                    snapshot
                        .accounts
                        .iter()
                        .map(|catalog| {
                            let key = (catalog.provider_id.clone(), catalog.account_id.clone());
                            (
                                catalog.clone(),
                                snapshot.labels.get(&key).cloned().unwrap_or_default(),
                            )
                        })
                        .collect()
                });
            pools.update(cx, |page, cx| page.apply_catalogs(accounts, cx));
        }
        if let Ok(catalogs) = result {
            self.catalogs = Some(catalogs);
        }
        self.loading = false;
        if std::mem::take(&mut self.catalog_pending) {
            self.load_catalogs(cx);
        }
        cx.notify();
    }

    pub(super) fn load_configuration(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.configuration_loading {
            self.configuration_pending = true;
            return;
        }
        self.configuration_loading = true;
        self.configuration_failed = false;
        cx.notify();
        let connection = self.session.connection.clone();
        super::layout::run(
            cx,
            async move {
                retry_read(|| connection.load_configuration())
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                page.configuration_loading = false;
                match result {
                    Ok(configuration)
                        if !page.saving
                            && page
                                .configuration
                                .as_ref()
                                .is_none_or(|saved| configuration.revision >= saved.revision) =>
                    {
                        page.configuration = Some(configuration);
                        page.adopt_rule(cx);
                    }
                    Err(_) => page.configuration_failed = true,
                    _ => {}
                }
                if !page.saving && std::mem::take(&mut page.configuration_pending) {
                    page.load_configuration(cx);
                }
                cx.notify();
            },
        );
    }

    /// Escape closes the rule page's dialog or menu first.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_rule_dialog(cx) {
            return true;
        }
        // A pool's open menu or dialog closes before the pool's page.
        self.pools
            .clone()
            .is_some_and(|pools| pools.update(cx, |page, cx| page.dismiss_dialog(cx)))
    }
}

/// A provider section's head: its logo, its name and how many models it has.
fn provider_head(provider_id: &str, label: &str, count: usize, theme: Theme) -> impl IntoElement {
    div()
        .min_h(px(20.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .child(
            svg()
                .path(format!("providers/{provider_id}.svg"))
                .size(px(16.))
                .flex_none()
                .text_color(theme.secondary),
        )
        .child(section_title(label.to_owned(), theme))
        .child(
            div()
                .text_size(px(TEXT_SMALL))
                .text_color(theme.muted)
                .child(count.to_string()),
        )
}

impl Render for ModelsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.rule.is_some() {
            return self.rule_page(theme, window, cx);
        }
        let query = self.search.read(cx).text().trim().to_lowercase();
        let rules = self
            .configuration
            .as_ref()
            .map(|configuration| configuration.preferences.model_rules.clone());
        let defaults_line = match &rules {
            Some(rules) => {
                let mut parts = vec![codemode_short(rules.all.codemode()).to_owned()];
                if let Some(SummaryModel::Model {
                    provider_id,
                    model_id,
                }) = &rules.all.summary_model
                {
                    parts.push(format!(
                        "Summary by {}",
                        self.model_name(provider_id, model_id)
                    ));
                }
                parts.join(" · ")
            }
            None if self.configuration_failed => "Couldn't load model settings".into(),
            None => String::new(),
        };
        let defaults = link_row(
            "all-models",
            row_icon(icons::KIT_LAYERS, theme).into_any_element(),
            "Defaults for every model",
            defaults_line,
            None,
            true,
            theme,
        )
        .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
            page.open_rule(
                RuleKey::All,
                "Defaults for every model".into(),
                "Every model follows these unless it has its own".into(),
                window,
                cx,
            )
        }));
        let defaults = compact_section("Defaults", div(), card(theme).child(defaults), theme);
        // The mock's page: 32 px between the defaults, the search and each provider.
        let mut groups = div().flex().flex_col().gap(px(32.));
        if let Some(catalogs) = &self.catalogs {
            let listed = provider_groups(catalogs, &query);
            for (group_index, provider) in listed.iter().enumerate() {
                let notes = |key: &RuleKey| {
                    rules
                        .as_ref()
                        .map(|rules| {
                            rule_notes(&key.stored(rules), |provider, model| {
                                catalogs.model_name(provider, model)
                            })
                            .join(" · ")
                        })
                        .unwrap_or_default()
                };
                let all_key = RuleKey::Provider(provider.provider_id.clone());
                let all_line = Some(notes(&all_key))
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| "Follows All models".into());
                let all_title = format!("All {} models", provider.label);
                let mut section = card(theme).child(
                    link_row(
                        ("provider-models", group_index),
                        row_icon(icons::KIT_LAYERS, theme).into_any_element(),
                        all_title.clone(),
                        all_line,
                        None,
                        false,
                        theme,
                    )
                    .on_click(cx.listener(
                        move |page, _: &ClickEvent, window, cx| {
                            page.open_rule(
                                all_key.clone(),
                                all_title.clone(),
                                "Every model from this provider".into(),
                                window,
                                cx,
                            )
                        },
                    )),
                );
                for (index, model) in provider.models.iter().enumerate() {
                    let key = RuleKey::Model {
                        id: model.id.clone(),
                        provider: provider.provider_id.clone(),
                    };
                    let line = Some(notes(&key))
                        .filter(|line| !line.is_empty())
                        .unwrap_or_else(|| model_line(model));
                    let logo = super::providers::logo(&provider.provider_id, theme);
                    let (title, subtitle) = (model.label.clone(), provider.label.to_owned());
                    section = section.child(
                        link_row(
                            SharedString::from(format!("model-rule-{group_index}-{}", model.id)),
                            div().flex_none().child(logo).into_any_element(),
                            title.clone(),
                            line,
                            None,
                            index + 1 == provider.models.len(),
                            theme,
                        )
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, window, cx| {
                                page.open_rule(
                                    key.clone(),
                                    title.clone(),
                                    subtitle.clone(),
                                    window,
                                    cx,
                                )
                            },
                        )),
                    );
                }
                groups = groups.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(provider_head(
                            &provider.provider_id,
                            provider.label,
                            provider.models.len(),
                            theme,
                        ))
                        .child(section),
                );
            }
            if !catalogs.unavailable.is_empty() {
                let accounts = catalogs.unavailable.join(", ");
                groups = groups.child(empty(
                    &format!("Couldn't load models for {accounts}"),
                    theme,
                ));
            }
            if listed.is_empty() && catalogs.unavailable.is_empty() {
                groups = groups.child(empty(
                    if query.is_empty() {
                        "No models"
                    } else {
                        "No models match"
                    },
                    theme,
                ));
            }
        } else if self.loading {
            groups = groups.child(crate::motion::loading("Loading models", theme));
        } else {
            groups = groups.child(empty("Couldn't load models", theme));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(defaults)
            .child(search_box(self.search.clone(), theme))
            .child(groups)
            .into_any_element()
    }
}

pub(super) struct LabeledCatalog {
    pub(super) catalog: AccountCatalog,
    pub(super) account_label: String,
}

impl LabeledCatalog {
    pub(super) fn account_name(&self) -> &str {
        if self.account_label.trim().is_empty() {
            &self.catalog.account_id
        } else {
            &self.account_label
        }
    }
}

pub(super) async fn read_labeled_catalogs(
    connection: &NativeConnection,
) -> Result<Vec<LabeledCatalog>, ClientError> {
    let snapshot = read_catalogs(connection).await?;
    if !snapshot.is_complete() {
        return Err(ClientError::Offline);
    }
    Ok(snapshot
        .accounts
        .iter()
        .map(|catalog| {
            let key = (catalog.provider_id.clone(), catalog.account_id.clone());
            LabeledCatalog {
                catalog: catalog.clone(),
                account_label: snapshot.labels.get(&key).cloned().unwrap_or_default(),
            }
        })
        .collect())
}

/// Read each enabled account independently; an unavailable account doesn't hide the others.
pub(super) async fn read_catalogs(connection: &NativeConnection) -> Result<Catalogs, ClientError> {
    let mut snapshot = Catalogs::default();
    let mut catalogs = Vec::new();
    let mut any_provider_read = false;
    let mut list_error = ClientError::Offline;
    for provider in all_providers() {
        let accounts =
            match retry_read(|| connection.list_provider_accounts(provider.id.to_owned())).await {
                Ok(accounts) => accounts,
                Err(error) => {
                    snapshot.unavailable.push(provider.label.to_owned());
                    list_error = error;
                    continue;
                }
            };
        any_provider_read = true;
        for account in accounts.into_iter().filter(|account| account.enabled) {
            match retry_read(|| {
                connection.list_provider_models(provider.id.to_owned(), account.id.clone())
            })
            .await
            {
                Ok(catalog) => {
                    snapshot.labels.insert(
                        (catalog.provider_id.clone(), catalog.account_id.clone()),
                        account.label,
                    );
                    catalogs.push(catalog);
                }
                Err(_) => snapshot.unavailable.push(account.label),
            }
        }
    }
    if !any_provider_read {
        return Err(list_error);
    }
    snapshot.accounts = catalogs.into();
    Ok(snapshot)
}

/// Retry transient reads once. Later changes and reconnects arrive on the push stream.
pub(super) async fn retry_read<T, F>(mut read: impl FnMut() -> F) -> Result<T, ClientError>
where
    F: std::future::Future<Output = Result<T, ClientError>>,
{
    match read().await {
        Err(error) if !error.definitely_rejected() => read().await,
        result => result,
    }
}

const CATALOGS: u8 = 1;
const POOLS: u8 = 2;
const CONFIGURATION: u8 = 4;

pub(super) fn watch_model_changes<V: 'static>(
    session: &Session,
    refresh: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) -> Task<()> {
    watch_changes(
        session,
        move |page, changes, cx| {
            if changes & (CATALOGS | POOLS) != 0 {
                refresh(page, cx);
            }
        },
        cx,
    )
}

fn watch_changes<V: 'static>(
    session: &Session,
    refresh: impl Fn(&mut V, u8, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Task<()> {
    let connection = session.connection.clone();
    let pending = Arc::new(AtomicU8::new(0));
    let queued = pending.clone();
    let (send, mut changes) = tokio::sync::watch::channel(());
    let stream = crate::net::spawn(cx, async move {
        let mut events = subscribe(move || Ok(connection.clone()), tokio_sleeper());
        while let Some(update) = events.next().await {
            let Update::Event(AppEvent::DataChanged { domain, .. }) = update else {
                continue;
            };
            let domains = match domain {
                ChangeDomain::All => CATALOGS | POOLS | CONFIGURATION,
                ChangeDomain::Accounts | ChangeDomain::Catalog => CATALOGS,
                ChangeDomain::Pools => POOLS,
                ChangeDomain::Configuration => CONFIGURATION,
                _ => continue,
            };
            queued.fetch_or(domains, Ordering::Relaxed);
            if send.send(()).is_err() {
                break;
            }
        }
    });
    cx.spawn(async move |this, cx| {
        let _stream = stream;
        while changes.changed().await.is_ok() {
            let domains = pending.swap(0, Ordering::Relaxed);
            if domains != 0
                && this
                    .update(cx, |page, cx| refresh(page, domains, cx))
                    .is_err()
            {
                break;
            }
        }
    })
}

pub(super) fn matches_query(query: &str, label: &str, id: &str, provider: &str) -> bool {
    [label, id, provider]
        .iter()
        .any(|value| value.to_lowercase().contains(query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::configuration::Codemode;

    /// Opening a rule page reads the prompt library, so the window tests need the runtime.
    fn runtime(cx: &mut gpui::TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| {
            cx.set_global(crate::net::Runtime(RUNTIME.handle().clone()));
            crate::toast::install(cx);
        });
    }

    fn page(cx: &mut Context<ModelsPage>) -> ModelsPage {
        let trail = cx.new(|_| Trail::default());
        ModelsPage::new(crate::settings::tests::session(), trail, cx)
    }

    #[gpui::test]
    fn the_list_and_a_rule_page_render_without_catalogs(cx: &mut gpui::TestAppContext) {
        runtime(cx);
        let page = cx.add_window(|_, cx| {
            let mut page = page(cx);
            page.catalogs = Some(Catalogs::default());
            page.configuration = Some(Configuration::default());
            page
        });
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
            page.open_rule(
                RuleKey::All,
                "Defaults for every model".into(),
                String::new(),
                window,
                cx,
            );
            assert!(page.trail.read(cx).on(Page::Models).next().is_some());
            let _ = page.render(window, cx);
            assert!(!page.dismiss_dialog(cx));
            page.close_rule(cx);
            assert!(page.rule.is_none());
            assert!(page.trail.read(cx).on(Page::Models).next().is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn failed_catalog_read_keeps_previous_catalogs(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let page = cx.new(page);
        page.update(cx, |page, cx| {
            let saved = vec![AccountCatalog {
                provider_id: "custom".into(),
                account_id: "saved".into(),
                revision: 2,
                models: Vec::new(),
                usage: None,
            }];
            page.finish_catalogs(
                Ok(Catalogs {
                    accounts: saved.clone().into(),
                    ..Catalogs::default()
                }),
                cx,
            );
            page.finish_catalogs(Err("private details".into()), cx);
            assert_eq!(&*page.catalogs.as_ref().unwrap().accounts, saved.as_slice());
        });
    }

    #[gpui::test]
    fn a_rejected_save_keeps_the_change_on_the_page_and_says_so(cx: &mut gpui::TestAppContext) {
        runtime(cx);
        let page = cx.add_window(|_, cx| {
            let mut page = page(cx);
            page.configuration = Some(Configuration::default());
            page
        });
        page.update(cx, |page, window, cx| {
            let key = RuleKey::Provider("openai".into());
            page.open_rule(key, "All OpenAI models".into(), String::new(), window, cx);
            let rule = page.rule.as_mut().unwrap();
            rule.draft.codemode = Some(Codemode::Off);
            page.saving = true;
            page.finish_save(Err("private details".into()), cx);
            let rule = page.rule.as_ref().unwrap();
            assert!(rule.failed);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't save these settings")
            );
            assert_eq!(rule.draft.codemode, Some(Codemode::Off));
            let rules = &page.configuration.as_ref().unwrap().preferences.model_rules;
            assert!(rules.providers.is_empty());
            let _ = page.render(window, cx);
        })
        .unwrap();
    }

    #[test]
    fn model_search_includes_label_identity_and_provider() {
        assert!(matches_query("", "Sonnet", "claude-sonnet", "Anthropic"));
        assert!(matches_query(
            "sonnet",
            "Sonnet",
            "claude-sonnet",
            "Anthropic"
        ));
        assert!(matches_query(
            "claude-",
            "Sonnet",
            "claude-sonnet",
            "Anthropic"
        ));
        assert!(matches_query(
            "anthropic",
            "Sonnet",
            "claude-sonnet",
            "Anthropic"
        ));
        assert!(!matches_query(
            "openai",
            "Sonnet",
            "claude-sonnet",
            "Anthropic"
        ));
    }
}
