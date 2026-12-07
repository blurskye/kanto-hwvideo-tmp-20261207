//! Settings › Models › Model serving: this machine answers OpenAI-style requests
//! with its own accounts and pools, for another app or Kanto on another machine.
//! Each change saves at once; an API key's secret shows only once, right after
//! it is made.
use crate::components::shared::copy_button::CopyButton;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::provider_catalog::state::ProviderAccountStatus;
use crate::features::run_view::{self, Source};
use crate::features::session::Endpoint;
use crate::features::settings::kit::{
    SkAddRow, SkCard, SkField, SkPage, SkRow, SkSection, SkSwitch,
};
use crate::features::settings_controls::SettingsModal;
use crate::models::AppState;
use crate::primitives::controls::{Button, Input};
use dioxus::prelude::*;
use kanto_client::connection::ClientError;
use kanto_client::providers::pools::PoolsConnection;
use kanto_contracts::model_serving::{
    CreateServingKey, ModelServingSettings, ModelServingView, ServedModel, ServingKeyView,
};
use kanto_contracts::providers::pools::{ListPools, ModelSelection, PoolView};

const STYLE: &str = r#"
.sk-copy { display: flex; align-items: center; gap: 8px; min-width: 0; padding: 4px 4px 4px 12px; border: 1px solid var(--line); border-radius: 8px; }
.sk-copy > code { flex: 1; min-width: 0; overflow: hidden; font-family: var(--mono-font); font-size: var(--text-small); text-overflow: ellipsis; white-space: nowrap; }
.srv-secret { display: flex; align-items: center; gap: 12px; margin-bottom: 8px; padding: 8px 8px 8px 12px; border: 1px solid var(--line-strong); border-radius: var(--radius); color: var(--secondary); font-size: var(--text-small); }
.srv-secret > span { flex: none; }
.sk-section-head h2 > .sk-count { margin-left: 6px; color: var(--muted); font-weight: 400; }
.srv-secret > .sk-copy { flex: 1; }
@media (max-width: 768px) { .srv-secret { flex-wrap: wrap; } .srv-secret > .sk-copy { flex-basis: 100%; } }
"#;
const DAY: i64 = 86_400;
const EXPIRY: [(&str, i64); 4] = [
    ("Never", 0),
    ("7 days", 7),
    ("30 days", 30),
    ("90 days", 90),
];

/// A model the machine can serve: a signed-in account's model or a pool's alias.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct ServingSource {
    pub(crate) selection: ModelSelection,
    pub(crate) name: String,
    /// Where it comes from: the provider (and account when there are several), or "Pool".
    pub(crate) from: String,
    /// The readable name a request uses when nothing else has it.
    pub(crate) public: String,
}

/// "GPT-6.1 Sol" becomes gpt-6.1-sol, the name other apps send.
pub(crate) fn public_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() || c == '.' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(96).collect();
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() {
        "model".into()
    } else {
        out
    }
}

/// Serve or stop serving one source. A name another source already uses gets
/// its source after it, so two providers' same-named models both stay reachable.
pub(crate) fn set_served(
    models: &[ServedModel],
    source: &ServingSource,
    on: bool,
) -> Vec<ServedModel> {
    let mut rest: Vec<_> = models
        .iter()
        .filter(|model| !same_source(&model.selection, &source.selection))
        .cloned()
        .collect();
    if on {
        let mut name = source.public.clone();
        if rest.iter().any(|model| model.name == name) {
            name = public_name(&format!("{}-{}", source.public, source.from));
        }
        let base = name.clone();
        let mut n = 2;
        while rest.iter().any(|model| model.name == name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        rest.push(ServedModel {
            name,
            selection: source.selection.clone(),
        });
    }
    rest
}

/// A key a request may still use.
pub(crate) fn usable(key: &ServingKeyView, now: i64) -> bool {
    key.expires_at.is_none_or(|at| at > now)
}

/// A key's expiry for its row: "expires in 18 days", "expires today", "Expired", or nothing for Never.
pub(crate) fn expiry_text(expires_at: Option<i64>, now: i64) -> String {
    let Some(at) = expires_at else {
        return String::new();
    };
    if at <= now {
        return "Expired".into();
    }
    match (at - now) / DAY {
        0 => "expires today".into(),
        1 => "expires in 1 day".into(),
        days => format!("expires in {days} days"),
    }
}

fn key_meta(key: &ServingKeyView, now: i64) -> String {
    let used = key.last_used.map_or_else(
        || "never used".to_owned(),
        |at| {
            format!(
                "used {}",
                crate::features::attention::needs::relative(at, now, 0)
            )
        },
    );
    let models = match key.models.len() {
        0 => "all models".to_owned(),
        1 => "1 model".to_owned(),
        n => format!("{n} models"),
    };
    [
        key.preview.clone(),
        used,
        models,
        expiry_text(key.expires_at, now),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

pub(crate) fn base_url(settings: &ModelServingSettings, machine: &str) -> String {
    let host = if settings.lan {
        format!("{}.local", public_name(machine))
    } else {
        "127.0.0.1".into()
    };
    format!("http://{host}:{}/v1", settings.port)
}

pub(crate) fn example_request(url: &str, model: &str) -> String {
    format!(
        "curl {url}/chat/completions \\\n  -H \"Authorization: Bearer $KANTO_API_KEY\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"model\": \"{model}\", \"messages\": [{{\"role\": \"user\", \"content\": \"Hello\"}}]}}'"
    )
}

/// Signed-in accounts' chat models, then each running pool's aliases.
fn sources(state: &AppState, pools: &[PoolView]) -> Vec<ServingSource> {
    let ready: Vec<_> = state
        .auth
        .accounts
        .iter()
        .filter(|account| account.status == ProviderAccountStatus::Ready)
        .collect();
    let mut list = Vec::new();
    let mut catalogs: Vec<_> = state.account_catalogs.values().collect();
    catalogs.sort_by(|a, b| (&a.provider_id, &a.account_id).cmp(&(&b.provider_id, &b.account_id)));
    for catalog in catalogs {
        let Some(account) = ready.iter().find(|account| {
            account.provider_id == catalog.provider_id && account.id == catalog.account_id
        }) else {
            continue;
        };
        let provider = crate::features::quota_usage::provider_name(&catalog.provider_id);
        let shared = ready
            .iter()
            .filter(|other| other.provider_id == catalog.provider_id)
            .count()
            > 1;
        let from = if shared {
            format!("{provider} · {}", account.label)
        } else {
            provider
        };
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            list.push(ServingSource {
                selection: ModelSelection::Direct {
                    provider_id: catalog.provider_id.clone(),
                    account_id: catalog.account_id.clone(),
                    model_id: model.id.clone(),
                    protocol: model.protocol,
                },
                name: model.label.clone(),
                from: from.clone(),
                public: public_name(&model.label),
            });
        }
    }
    for pool in pools
        .iter()
        .filter(|pool| !pool.retired && !pool.configuration.paused)
    {
        let several = pool.configuration.aliases.len() > 1;
        for alias in &pool.configuration.aliases {
            let Some(alias_id) = alias.id.clone() else {
                continue;
            };
            let name = if several && !alias.label.is_empty() {
                format!("{} · {}", pool.configuration.label, alias.label)
            } else {
                pool.configuration.label.clone()
            };
            list.push(ServingSource {
                selection: ModelSelection::PoolAlias {
                    pool_id: pool.id.clone(),
                    alias_id,
                    revision: pool.revision,
                },
                public: public_name(if alias.slug.is_empty() {
                    &name
                } else {
                    &alias.slug
                }),
                name,
                from: "Pool".into(),
            });
        }
    }
    list
}

/// The served entry for a source. A pool alias matches across pool revisions.
fn served<'a>(models: &'a [ServedModel], source: &ServingSource) -> Option<&'a ServedModel> {
    models
        .iter()
        .find(|model| same_source(&model.selection, &source.selection))
}
fn same_source(a: &ModelSelection, b: &ModelSelection) -> bool {
    match (a, b) {
        (
            ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            },
            ModelSelection::PoolAlias {
                pool_id: p,
                alias_id: q,
                ..
            },
        ) => pool_id == p && alias_id == q,
        _ => a == b,
    }
}

async fn endpoint(owner: &Source) -> Result<&Endpoint, ClientError> {
    owner.owner_endpoint()?;
    owner.revalidate_retained().await?;
    owner.owner_endpoint()
}

async fn all_pools(endpoint: &Endpoint) -> Result<Vec<PoolView>, ClientError> {
    let mut request = ListPools {
        after: None,
        limit: 100,
    };
    let mut pools = Vec::new();
    loop {
        let page = endpoint.list_pools(request.clone()).await?;
        pools.extend(page.pools);
        match page.next_after {
            Some(next) if request.after.as_ref() != Some(&next) => request.after = Some(next),
            _ => return Ok(pools),
        }
    }
}

#[derive(Clone, PartialEq)]
struct KeyForm {
    name: String,
    expires: usize,
    model: String,
    /// "Allow other devices" asked for a key first; it turns on once the key is made.
    lan_after: bool,
}
impl KeyForm {
    fn new(lan_after: bool) -> Self {
        Self {
            name: String::new(),
            expires: 0,
            model: String::new(),
            lan_after,
        }
    }
}

#[component]
pub(crate) fn ModelServingPanel(app: Signal<AppState>, active: bool, compact: bool) -> Element {
    let owner = use_hook(move || run_view::capture(app));
    let mut view = use_signal(|| None::<Result<ModelServingView, ()>>);
    let mut pools = use_signal(Vec::<PoolView>::new);
    let mut busy = use_signal(|| false);
    let mut key_form = use_signal(|| None::<KeyForm>);
    let mut secret = use_signal(String::new);
    let mut guide = use_signal(|| false);
    let mut revoking = use_signal(|| None::<ServingKeyView>);
    let mut shown_key = use_signal(|| None::<String>);
    let mut port_epoch = use_signal(|| 0_u32);
    let reader = owner.clone();
    let load = use_callback(move |()| {
        let owner = reader.clone();
        spawn(async move {
            let result = match endpoint(&owner).await {
                Ok(endpoint) => {
                    let pools_read = all_pools(endpoint).await;
                    let read = endpoint.model_serving().await;
                    if let Ok(list) = pools_read {
                        if owner.owner_endpoint().is_ok() {
                            pools.set(list);
                        }
                    }
                    read
                }
                Err(error) => Err(error),
            };
            if owner.owner_endpoint().is_err() {
                return;
            }
            view.set(Some(result.map_err(|_| ())));
        });
    });
    use_effect(use_reactive!(|active| {
        if active && view.peek().is_none() {
            load.call(());
        }
    }));
    let enabled = matches!(&*view.read(), Some(Ok(view)) if view.settings.enabled);
    let catalogs_open = use_memo(use_reactive!(|(active, enabled)| active && enabled));
    crate::features::provider_catalog::use_picker_refresh(catalogs_open, app);

    let saver = owner.clone();
    let save = use_callback(move |next: ModelServingSettings| {
        if *busy.peek() {
            return;
        }
        let owner = saver.clone();
        busy.set(true);
        spawn(async move {
            let result = match endpoint(&owner).await {
                Ok(endpoint) => endpoint.save_model_serving(next).await,
                Err(error) => Err(error),
            };
            if owner.owner_endpoint().is_err() {
                return;
            }
            busy.set(false);
            match result {
                Ok(saved) => view.with_mut(|slot| {
                    if let Some(Ok(view)) = slot {
                        view.settings = saved;
                    }
                }),
                Err(_) => {
                    crate::features::notice::show(app, "Couldn't save model serving.");
                    load.call(());
                }
            }
        });
    });
    let creator = owner.clone();
    let create_key = use_callback(move |form: KeyForm| {
        if *busy.peek() || form.name.trim().is_empty() {
            return;
        }
        let owner = creator.clone();
        let now = crate::platform::clock::now_seconds();
        let days = EXPIRY.get(form.expires).map_or(0, |(_, days)| *days);
        let request = CreateServingKey {
            label: form.name.trim().to_owned(),
            expires_at: (days > 0).then(|| now + days * DAY),
            models: (!form.model.is_empty())
                .then(|| form.model.clone())
                .into_iter()
                .collect(),
        };
        busy.set(true);
        spawn(async move {
            let result = match endpoint(&owner).await {
                Ok(endpoint) => endpoint.create_serving_key(request).await,
                Err(error) => Err(error),
            };
            if owner.owner_endpoint().is_err() {
                return;
            }
            busy.set(false);
            match result {
                Ok(created) => {
                    let mut lan = None;
                    view.with_mut(|slot| {
                        if let Some(Ok(view)) = slot {
                            view.keys.push(created.key);
                            if form.lan_after && !view.settings.lan {
                                let mut next = view.settings.clone();
                                next.lan = true;
                                lan = Some(next);
                            }
                        }
                    });
                    key_form.set(None);
                    secret.set(created.bearer);
                    if let Some(next) = lan {
                        save.call(next);
                    }
                }
                Err(_) => crate::features::notice::show(app, "Couldn't add the key."),
            }
        });
    });
    let revoker = owner.clone();
    let revoke = use_callback(move |id: String| {
        if *busy.peek() {
            return;
        }
        let owner = revoker.clone();
        busy.set(true);
        spawn(async move {
            let result = match endpoint(&owner).await {
                Ok(endpoint) => endpoint.revoke_serving_key(id.clone()).await,
                Err(error) => Err(error),
            };
            if owner.owner_endpoint().is_err() {
                return;
            }
            busy.set(false);
            match result {
                Ok(()) => view.with_mut(|slot| {
                    if let Some(Ok(view)) = slot {
                        view.keys.retain(|key| key.id != id);
                    }
                }),
                Err(_) => {
                    crate::features::notice::show(app, "Couldn't revoke the key.");
                    load.call(());
                }
            }
        });
    });

    let current = view.read().clone();
    let Some(current) = current else {
        return rsx! { crate::features::settings::kit::SettingsSkeleton {} };
    };
    let Ok(current) = current else {
        return rsx! {
            SkPage { label: "Model serving",
                p { class: "sk-alert", role: "alert", "Couldn't load model serving." }
                Button { r#type: "button", class: "sk-btn", onclick: move |_| { view.set(None); load.call(()); }, "Retry" }
            }
        };
    };
    let now = crate::platform::clock::now_seconds();
    let settings = current.settings.clone();
    let machine = app
        .read()
        .configuration
        .as_ref()
        .and_then(|c| c.machine_name.clone())
        .unwrap_or_else(|| "kanto".into());
    let url = base_url(&settings, &machine);
    let list = sources(&app.read(), &pools.read());
    let served_count = list
        .iter()
        .filter(|source| served(&settings.models, source).is_some())
        .count();
    let has_usable = current.keys.iter().any(|key| usable(key, now));
    let first_model = settings
        .models
        .first()
        .map_or_else(|| "model-name".to_owned(), |model| model.name.clone());
    let disabled = busy() || !active;
    let set_enabled = {
        let settings = settings.clone();
        move |on: bool| {
            let mut next = settings.clone();
            next.enabled = on;
            save.call(next);
        }
    };
    let set_lan = {
        let settings = settings.clone();
        move |on: bool| {
            if on && !has_usable {
                key_form.set(Some(KeyForm::new(true)));
                return;
            }
            let mut next = settings.clone();
            next.lan = on;
            save.call(next);
        }
    };
    let port_settings = settings.clone();
    let epoch = port_epoch();
    let shown = shown_key().and_then(|id| current.keys.iter().find(|key| key.id == id).cloned());
    let key_models: Vec<DropdownOption> = std::iter::once(DropdownOption {
        value: String::new(),
        label: "All served models".into(),
    })
    .chain(settings.models.iter().map(|model| DropdownOption {
        value: model.name.clone(),
        label: model.name.clone(),
    }))
    .collect();
    rsx! {
        style { dangerous_inner_html: STYLE }
        SkPage { label: "Model serving",
            section { aria_label: "Serve to other apps",
                if !compact { div { class: "sk-section-head", h2 { "Serve to other apps" } } }
                SkCard {
                    SkRow { title: "Serve models from the machine", icon: "send", meta: if settings.enabled { url.clone() } else { String::new() },
                        end: rsx! { SkSwitch { label: "Serve models from the machine", value: settings.enabled, disabled, on_change: set_enabled } } }
                    if settings.enabled {
                        SkRow { title: if compact { "Allow other devices on the network" } else { "Allow other devices" },
                            meta: if compact { if settings.lan { "Requests need an API key".to_owned() } else { format!("Only {machine}") } } else { String::new() },
                            end: rsx! { SkSwitch { label: "Allow other devices on the network", value: settings.lan, disabled, on_change: set_lan } } }
                        if settings.lan && !has_usable {
                            SkRow { title: "Other devices need an API key", icon: "key",
                                end: rsx! { Button { r#type: "button", class: "sk-btn", disabled, onclick: move |_| key_form.set(Some(KeyForm::new(false))), "Add key" } } }
                        }
                        SkRow { title: "Port",
                            end: rsx! { Input { key: "{epoch}", class: "sk-input sk-control-narrow", r#type: "number", min: "1024", max: "65535", aria_label: "Port",
                                value: "{settings.port}", disabled,
                                onchange: move |event: FormEvent| {
                                    match event.value().trim().parse::<u16>() {
                                        Ok(port) if port >= 1024 && port != port_settings.port => {
                                            let mut next = port_settings.clone();
                                            next.port = port;
                                            save.call(next);
                                        }
                                        // An invalid port puts the saved one back.
                                        _ => port_epoch += 1,
                                    }
                                } } } }
                        SkRow { title: "How to connect", meta: if compact { "OpenAI compatible, for any app or another Kanto" } else { "OpenAI-compatible endpoint" },
                            onclick: move |_| guide.set(true) }
                    }
                }
            }
            if settings.enabled {
                section { aria_label: "Served models",
                    div { class: "sk-section-head", h2 { "Served models" span { class: "sk-count", "{served_count} of {list.len()}" } } }
                    div { class: "sk-card",
                        for source in list.iter().cloned() {
                            {
                                let on = served(&settings.models, &source).is_some();
                                let models = settings.models.clone();
                                let base = settings.clone();
                                let label = format!("Serve {}", source.name);
                                let meta = source.from.clone();
                                let key = format!("{:?}", source.selection);
                                rsx! {
                                    SkRow { key: "{key}", title: source.name.clone(), meta,
                                        end: rsx! { SkSwitch { label, value: on, disabled,
                                            on_change: move |value: bool| {
                                                let mut next = base.clone();
                                                next.models = set_served(&models, &source, value);
                                                save.call(next);
                                            } } } }
                                }
                            }
                        }
                        if list.is_empty() { p { class: "sk-empty-line", "No models to serve yet" } }
                    }
                }
            }
            SkSection { title: "API keys",
                if !secret().is_empty() && !compact {
                    div { class: "srv-secret", role: "status",
                        span { "Copy this key now. It won't be shown again." }
                        Copyable { text: secret(), label: "Copy API key" }
                        Button { r#type: "button", class: "sk-btn ghost", aria_label: "Dismiss", onclick: move |_| secret.set(String::new()),
                            crate::features::settings::kit::SkIcon { name: "x", size: 14 } }
                    }
                }
                div { class: "sk-card",
                    for key in current.keys.iter().cloned() {
                        if compact {
                            SkRow { key: "{key.id}", title: key.label.clone(), icon: "key", meta: key_meta(&key, now),
                                onclick: { let id = key.id.clone(); move |_| shown_key.set(Some(id.clone())) } }
                        } else {
                            SkRow { key: "{key.id}", title: key.label.clone(), icon: "key", meta: key_meta(&key, now),
                                end: rsx! { Button { r#type: "button", class: "sk-btn danger", disabled,
                                    onclick: { let key = key.clone(); move |_| revoking.set(Some(key.clone())) }, "Revoke" } } }
                        }
                    }
                    if current.keys.is_empty() { p { class: "sk-empty-line", "No keys yet" } }
                    SkAddRow { label: "Add key", disabled, on_click: move |_| key_form.set(Some(KeyForm::new(false))) }
                }
            }
        }
        if let Some(form) = key_form() {
            SettingsModal { title: if compact { "New API key" } else { "Add key" }, open: active, compact,
                on_close: move |_| key_form.set(None),
                footer: rsx! {
                    Button { r#type: "button", class: "sk-btn", onclick: move |_| key_form.set(None), "Cancel" }
                    Button { r#type: "button", class: "sk-btn primary", disabled: busy() || form.name.trim().is_empty(),
                        onclick: { let form = form.clone(); move |_| create_key.call(form.clone()) },
                        if compact { "Create key" } else { "Add" } }
                },
                div { class: "sk-form",
                    if form.lan_after { p { class: "sk-note", "Other devices need an API key. Make one to allow them." } }
                    SkField { label: "Name",
                        Input { class: "sk-input", placeholder: "Laptop, CI, my app", value: form.name.clone(), maxlength: "128",
                            oninput: move |event: FormEvent| key_form.with_mut(|slot| if let Some(form) = slot { form.name = event.value() }) }
                    }
                    SkField { label: "Models", group: true,
                        Dropdown { value: form.model.clone(), options: key_models.clone(), aria_label: "Key models".to_owned(),
                            on_change: move |value: String| key_form.with_mut(|slot| if let Some(form) = slot { form.model = value }) }
                    }
                    SkField { label: "Expires", group: true,
                        Dropdown { value: EXPIRY[form.expires].0.to_owned(), aria_label: "Key expiry".to_owned(),
                            options: EXPIRY.iter().map(|(label, _)| DropdownOption { value: (*label).into(), label: (*label).into() }).collect(),
                            on_change: move |value: String| key_form.with_mut(|slot| if let Some(form) = slot {
                                form.expires = EXPIRY.iter().position(|(label, _)| *label == value).unwrap_or(0);
                            }) }
                    }
                }
            }
        }
        if compact && !secret().is_empty() {
            SettingsModal { title: "Copy your key", subtitle: "You won't see it again", open: active, compact: true,
                on_close: move |_| secret.set(String::new()),
                footer: rsx! { Button { r#type: "button", class: "sk-btn primary", onclick: move |_| secret.set(String::new()), "Done" } },
                Copyable { text: secret(), label: "Copy API key" }
            }
        }
        if guide() {
            SettingsModal { title: "How to connect", open: active, compact, large: true, on_close: move |_| guide.set(false),
                div { class: "sk-form",
                    SkField { label: "Base URL", group: true, Copyable { text: url.clone(), label: "Copy base URL" } }
                    SkField { label: "Example", group: true, pre { class: "sk-code", "{example_request(&url, &first_model)}" } }
                    if compact { p { class: "sk-note", "From another Kanto: Providers › Add connection › Custom Provider, with this URL and an API key." } }
                }
            }
        }
        if let Some(key) = shown.filter(|_| compact) {
            SettingsModal { title: key.label.clone(), open: active, compact: true, on_close: move |_| shown_key.set(None),
                footer: rsx! { Button { r#type: "button", class: "sk-btn danger", disabled: busy(),
                    onclick: { let id = key.id.clone(); move |_| { shown_key.set(None); revoke.call(id.clone()); } }, "Revoke key" } },
                SkCard {
                    SkRow { title: "Key", icon: "key", value: key.preview.clone() }
                    SkRow { title: "Last used", icon: "clock",
                        value: key.last_used.map_or_else(|| "Never".to_owned(), |at| crate::features::attention::needs::relative(at, now, 0)) }
                    SkRow { title: "Models", icon: "layers",
                        value: if key.models.is_empty() { "All served models".to_owned() } else { key.models.join(", ") } }
                    SkRow { title: "Expires", icon: "calendar", value: match key.expires_at {
                        None => "Never".to_owned(),
                        Some(at) if at <= now => "Expired".to_owned(),
                        Some(at) if (at - now) / DAY == 0 => "Today".to_owned(),
                        Some(at) => expiry_text(Some(at), now).replace("expires in", "In"),
                    } }
                }
                p { class: "sk-note", "Anything using this key loses access right away." }
            }
        }
        if let Some(key) = revoking() {
            crate::primitives::motion::Presented { open: true,
                crate::features::dialogs::ConfirmSettingsActionDialog { title: "Revoke this key?",
                    description: String::new(), action: "Revoke",
                    on_cancel: move |_| revoking.set(None),
                    on_confirm: move |_| { revoking.set(None); revoke.call(key.id.clone()); } }
            }
        }
    }
}

/// A value with its copy button.
#[component]
fn Copyable(text: String, label: &'static str) -> Element {
    rsx! {
        div { class: "sk-copy",
            code { "{text}" }
            CopyButton { content: text.clone(), label, copied_label: "Copied", show_label: true, class: "sk-btn ghost" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::catalog::ModelProtocol;

    fn direct(model: &str, provider: &str) -> ServingSource {
        ServingSource {
            selection: ModelSelection::Direct {
                provider_id: provider.into(),
                account_id: "a".into(),
                model_id: model.into(),
                protocol: ModelProtocol::OpenAiCompatible,
            },
            name: model.into(),
            from: provider.into(),
            public: public_name(model),
        }
    }

    #[test]
    fn public_names_are_lowercase_identifiers_the_backend_accepts() {
        assert_eq!(public_name("GPT-6.1 Sol"), "gpt-6.1-sol");
        assert_eq!(public_name("  Claude (Opus) 5.5 "), "claude-opus-5.5");
        assert_eq!(public_name("雪"), "model");
        assert!(public_name(&"a ".repeat(200)).len() <= 96);
    }

    #[test]
    fn two_sources_with_one_name_both_stay_served_and_stop_independently() {
        let a = direct("Sol", "openai");
        let b = direct("Sol", "openrouter");
        let models = set_served(&[], &a, true);
        let models = set_served(&models, &b, true);
        let names: Vec<_> = models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["sol", "sol-openrouter"]);
        let models = set_served(&models, &a, false);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].selection, b.selection);
    }

    #[test]
    fn expiry_reads_like_the_mock() {
        let now = 1_000_000;
        assert_eq!(expiry_text(None, now), "");
        assert_eq!(expiry_text(Some(now - 1), now), "Expired");
        assert_eq!(expiry_text(Some(now + 3_600), now), "expires today");
        assert_eq!(expiry_text(Some(now + DAY + 5), now), "expires in 1 day");
        assert_eq!(
            expiry_text(Some(now + 18 * DAY + 5), now),
            "expires in 18 days"
        );
    }

    #[test]
    fn the_base_url_is_local_until_other_devices_are_allowed() {
        let mut settings = ModelServingSettings::default();
        assert_eq!(base_url(&settings, "Desk Box"), "http://127.0.0.1:8721/v1");
        settings.lan = true;
        assert_eq!(
            base_url(&settings, "Desk Box"),
            "http://desk-box.local:8721/v1"
        );
    }
}
