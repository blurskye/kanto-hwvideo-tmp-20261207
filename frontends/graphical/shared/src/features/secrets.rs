//! Feature-owned metadata/edit lifecycle; no provider credential read-back.
use crate::{
    features::{dialogs::ConfirmSettingsActionDialog, draft::Activity, run_view, session},
    models::AppState,
    primitives::controls::{Button, Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_client::{
    connection::ClientError,
    secrets::{SecretSpacesConnection, SecretsConnection},
};
use kanto_contracts::secrets::*;
use kanto_frontend_shared::presentation::secrets::{state_label, ConfiguredUse};

/// Parent composes this from verified, currently configured consumer owners.
/// An arbitrary name is NOT an installed executable/connector capability.
#[derive(Clone, PartialEq)]
pub(crate) struct SecretConsumerOption {
    pub choice: ConfiguredUse,
    pub unavailable_reason: Option<String>,
}
#[derive(Clone)]
pub(crate) struct SecretConsumerInventory {
    pub source: run_view::Source,
    pub options: Vec<SecretConsumerOption>,
}
#[derive(Clone, Copy)]
pub(crate) struct SecretConsumerCatalog(pub Signal<Option<SecretConsumerInventory>>);
#[derive(Clone)]
struct LoadedPage {
    owner: super::settings_services::RequestOwner,
    place: Place,
    value: SecretList,
}

impl LoadedPage {
    fn current(&self, place: &Place) -> bool {
        self.owner.current() && self.place == *place
    }
}

async fn read_page(
    owner: &super::settings_services::RequestOwner,
    place: Place,
    after: Option<String>,
    current: impl Fn() -> bool,
) -> Result<SecretList, ClientError> {
    owner.revalidate().await?;
    if !current() {
        return Err(ClientError::StaleContext);
    }
    let endpoint = owner.endpoint()?;
    let page = match place {
        Place::You => endpoint.list_secrets(None, after).await?,
        Place::Space(id) => endpoint.list_space_secrets(id, after).await?,
        Place::Project(id) => endpoint.list_secrets(Some(id), after).await?,
        Place::Bot(id) => endpoint.list_bot_secrets(id, after).await?,
    };
    owner.revalidate().await?;
    Ok(page)
}

#[derive(Clone)]
struct Editor {
    id: String,
    expected: Option<i64>,
    definition: SecretDefinition,
    expiry: Expiry,
    baseline: Option<SecretDefinition>,
    conflict: bool,
    saved_conflict: Option<SecretView>,
    replacement: ProtectedValue,
    activity: Activity,
    source: super::settings_services::RequestOwner,
}
#[derive(Clone, Default)]
struct ProtectedValue(String);
impl std::fmt::Debug for ProtectedValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}
/// The Expires choice. A chosen span counts from the moment the secret is saved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expiry {
    Never,
    /// Keep the expiry the secret already has.
    Kept,
    InDays(i64),
}
impl Expiry {
    fn for_saved(saved: Option<i64>) -> Self {
        if saved.is_some() {
            Self::Kept
        } else {
            Self::Never
        }
    }
    fn choice(self) -> String {
        match self {
            Self::Never => "never".into(),
            Self::Kept => "kept".into(),
            Self::InDays(days) => days.to_string(),
        }
    }
    fn from_choice(choice: &str) -> Self {
        match choice {
            "kept" => Self::Kept,
            other => other.parse().map_or(Self::Never, Self::InDays),
        }
    }
}
impl Editor {
    fn saved_expiry(&self) -> Option<i64> {
        self.baseline.as_ref().and_then(|saved| saved.expires_at)
    }
    fn dirty(&self) -> bool {
        self.baseline.as_ref() != Some(&self.definition)
            || !self.replacement.0.is_empty()
            || self.expiry != Expiry::for_saved(self.saved_expiry())
    }
    fn request(&self) -> SaveSecretRequest {
        let expires_at = match self.expiry {
            Expiry::Never => None,
            Expiry::Kept => self.saved_expiry(),
            Expiry::InDays(days) => Some(crate::platform::clock::now_seconds() + days * 86_400),
        };
        SaveSecretRequest {
            id: self.id.clone(),
            expected_revision: self.expected,
            definition: SecretDefinition {
                expires_at,
                ..self.definition.clone()
            },
            replacement: (!self.replacement.0.is_empty())
                .then(|| SecretInput::new(self.replacement.0.clone())),
        }
    }
}

/// Where a secret belongs: yours (any chat or bot it is given to), one
/// project's, or one bot's own. A bot's own secret stays with that bot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Place {
    #[default]
    You,
    Space(String),
    Project(String),
    Bot(String),
}
impl Place {
    fn of(definition: &SecretDefinition) -> Self {
        match &definition.owner {
            SecretOwner::You => Self::You,
            SecretOwner::Space { id } => Self::Space(id.clone()),
            SecretOwner::Project { id } => Self::Project(id.clone()),
            SecretOwner::Bot { id } => Self::Bot(id.clone()),
        }
    }
    fn key(&self) -> String {
        match self {
            Self::You => "you".into(),
            Self::Space(id) => format!("space:{id}"),
            Self::Project(id) => format!("project:{id}"),
            Self::Bot(id) => format!("bot:{id}"),
        }
    }
    fn parse(key: &str) -> Self {
        if let Some(id) = key.strip_prefix("space:") {
            Self::Space(id.to_owned())
        } else if let Some(id) = key.strip_prefix("project:") {
            Self::Project(id.to_owned())
        } else if let Some(id) = key.strip_prefix("bot:") {
            Self::Bot(id.to_owned())
        } else {
            Self::You
        }
    }
    fn owner(&self) -> SecretOwner {
        match self {
            Self::You => SecretOwner::You,
            Self::Space(id) => SecretOwner::Space { id: id.clone() },
            Self::Project(id) => SecretOwner::Project { id: id.clone() },
            Self::Bot(id) => SecretOwner::Bot { id: id.clone() },
        }
    }
    /// What it may be given to: a bot's own secret only to shell commands
    /// and MCP server settings, a project's only to that project's uses.
    fn permits(&self, choice: &ConfiguredUse) -> bool {
        match self {
            Self::You => choice.permits(None),
            Self::Space(_) => choice.consumer == SecretConsumer::shell(),
            Self::Project(id) => choice.permits(Some(id.as_str())),
            Self::Bot(_) => {
                choice.consumer == SecretConsumer::shell()
                    || choice.consumer.kind == SecretConsumerKind::McpEnvironment
            }
        }
    }
}

/// What a secret holds. Its value stays write-only; a login and note are
/// display details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Token,
    Account,
    Ssh,
}
const KINDS: [(Kind, &str); 3] = [
    (Kind::Token, "Token"),
    (Kind::Account, "Account login"),
    (Kind::Ssh, "SSH key"),
];
impl Kind {
    fn of(definition: &SecretDefinition) -> Self {
        match &definition.metadata {
            Some(SecretMetadata::Account { .. }) => Self::Account,
            Some(SecretMetadata::Ssh) => Self::Ssh,
            Some(SecretMetadata::Token) | None => Self::Token,
        }
    }
    fn metadata(self) -> SecretMetadata {
        match self {
            Self::Token => SecretMetadata::Token,
            Self::Account => SecretMetadata::Account {
                username: String::new(),
                note: String::new(),
            },
            Self::Ssh => SecretMetadata::Ssh,
        }
    }
    fn value_label(self) -> &'static str {
        match self {
            Self::Token => "Token",
            Self::Account => "Password",
            Self::Ssh => "Key",
        }
    }
    fn name_placeholder(self) -> &'static str {
        match self {
            Self::Token => "e.g. GITHUB_TOKEN",
            Self::Account => "e.g. Shop login",
            Self::Ssh => "e.g. BUILD_BOX_SSH_KEY",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Account => "users",
            Self::Token | Self::Ssh => "key",
        }
    }
}

/// A row's kind line: what it is, and an account's login.
pub(crate) fn secret_line(definition: &SecretDefinition) -> String {
    match &definition.metadata {
        Some(SecretMetadata::Account { username, .. }) if !username.is_empty() => {
            format!("Account · {username}")
        }
        Some(SecretMetadata::Account { .. }) => "Account".into(),
        Some(SecretMetadata::Ssh) => "SSH key".into(),
        Some(SecretMetadata::Token) | None => "Token".into(),
    }
}

/// A row's icon: a login's people, a token's or key's key.
pub(crate) fn secret_icon(definition: &SecretDefinition) -> &'static str {
    Kind::of(definition).icon()
}

/// An account login's username and note, edited in place.
fn account_mut(definition: &mut SecretDefinition) -> Option<(&mut String, &mut String)> {
    match definition.metadata.as_mut()? {
        SecretMetadata::Account { username, note } => Some((username, note)),
        _ => None,
    }
}

fn new_editor(place: &Place, source: super::settings_services::RequestOwner) -> Editor {
    let definition = SecretDefinition {
        name: String::new(),
        metadata: Some(SecretMetadata::Token),
        owner: place.owner(),
        consumers: vec![],
        expires_at: None,
    };
    Editor {
        id: format!("secret-{}", new_id()),
        expected: None,
        definition,
        expiry: Expiry::Never,
        baseline: None,
        conflict: false,
        saved_conflict: None,
        replacement: ProtectedValue::default(),
        activity: Activity::default(),
        source,
    }
}

fn saved_editor(row: SecretView, source: super::settings_services::RequestOwner) -> Editor {
    Editor {
        id: row.reference.id.clone(),
        expected: Some(row.reference.revision),
        expiry: Expiry::for_saved(row.definition.expires_at),
        baseline: Some(row.definition.clone()),
        conflict: false,
        saved_conflict: None,
        definition: row.definition,
        replacement: ProtectedValue::default(),
        activity: Activity::default(),
        source,
    }
}

#[component]
pub(crate) fn SecretsSettingsPanel(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
    #[props(default = true)] compact: bool,
    /// A bot's page: only that bot's own secrets, as rows of its Secrets
    /// card. A new one always belongs to the bot.
    #[props(default)]
    bot: Option<String>,
    /// A project's page: only that project's own secrets, the same way. A
    /// new one always belongs to the project.
    #[props(default)]
    project: Option<String>,
    /// Bumped by the bot or project page's "New secret…" to open a new one.
    #[props(default)]
    create: Option<Signal<u32>>,
    /// The page has no other secret rows: say so when it has none of its own.
    #[props(default)]
    show_empty: bool,
) -> Element {
    use crate::components::shared::dropdown::{Dropdown, DropdownOption};
    use crate::features::settings::kit::{SkIcon, SkPage, SkRow, SkSeg, SkSwitch};
    session::provide();
    let mut page = use_signal(|| None::<LoadedPage>);
    let mut list_error = use_signal(|| None::<String>);
    let mut editor = use_signal(|| None::<Editor>);
    let mut editor_open = use_signal(|| false);
    let mut tab = use_signal(|| "Details".to_owned());
    let mut revealed = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut audit_failed = use_signal(|| false);
    let mut refresh = use_signal(|| 0u64);
    let mut load_generation = use_signal(crate::features::draft::Edit::default);
    let mut flight = use_signal(crate::features::draft::Edit::default);
    let mut audit_generation = use_signal(crate::features::draft::Edit::default);
    // Whose secrets the list shows.
    let embedded = bot.is_some() || project.is_some();
    let mut filter = use_signal(|| {
        bot.clone()
            .map(Place::Bot)
            .or_else(|| project.clone().map(Place::Project))
            .unwrap_or_default()
    });
    let mut audit = use_signal(|| None::<SecretAuditPage>);
    let mut audit_id = use_signal(|| None::<String>);
    let mut audit_source = use_signal(|| None::<super::settings_services::RequestOwner>);
    let mut confirm =
        use_signal(|| None::<(SecretRef, bool, super::settings_services::RequestOwner)>);
    let catalog = try_consume_context::<SecretConsumerCatalog>();
    let identity = use_memo(move || {
        let state = app.read();
        (
            state.auth.selection_epoch.clone(),
            state.runtime.selection_epoch.clone(),
            state.auth.owner_identity(),
            state.projects.selected_id.clone(),
            state.chat.selected_chat,
            state.chat.attachment_epoch,
            state.ui.project_selection_view.clone(),
            state.chat_sessions.authority.clone(),
        )
    });
    let selected_place = move || filter.peek().clone();
    let list_place = filter();
    use_effect(use_reactive!(|active| {
        let _ = refresh();
        let _ = identity.read();
        let place = filter();
        if !active {
            return;
        }
        list_error.set(None);
        let generation = crate::features::draft::Edit::default();
        load_generation.set(generation.clone());
        let owner = super::settings_services::RequestOwner::view(run_view::capture(app));
        spawn(async move {
            let current = || {
                owner.current()
                    && *load_generation.peek() == generation
                    && selected_place() == place
            };
            let result = read_page(&owner, place.clone(), None, current).await;
            if !current() {
                return;
            }
            match result {
                Ok(value) => page.set(Some(LoadedPage {
                    owner,
                    place,
                    value,
                })),
                Err(error) => list_error.set(Some(error.to_string())),
            }
        });
    }));
    let pending = busy();
    let current_page = page
        .read()
        .as_ref()
        .filter(|p| p.current(&list_place))
        .map(|p| p.value.clone());
    let form = editor.read().clone();
    let form_place = form
        .as_ref()
        .map(|draft| Place::of(&draft.definition))
        .unwrap_or_default();
    let mut options = catalog
        .and_then(|c| {
            c.0.read()
                .as_ref()
                .filter(|v| v.source.current())
                .map(|v| v.options.clone())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|option| form_place.permits(&option.choice))
        .collect::<Vec<_>>();
    let mut labels = std::collections::BTreeMap::new();
    for option in &options {
        *labels.entry(option.choice.label.clone()).or_insert(0) += 1;
    }
    for option in &mut options {
        if labels[&option.choice.label] > 1 {
            option.choice.label =
                format!("{} ({})", option.choice.label, option.choice.consumer.id);
        }
    }
    let unavailable_bindings = form
        .as_ref()
        .map(|e| {
            e.definition
                .consumers
                .iter()
                .filter(|c| !options.iter().any(|o| &o.choice.consumer == *c))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let stale = form.as_ref().is_some_and(|e| !e.source.current());
    let review = use_callback(move |()| review_saved_secret(editor, busy, app, flight));
    let submit = move |_| {
        submit_secret(editor, busy, app, flight, refresh, move || {
            tab.set("Details".into());
            review.call(());
        });
    };
    let load_audit = use_callback(move |()| {
        let Some(draft) = editor.peek().clone().filter(|e| e.expected.is_some()) else {
            return;
        };
        let owner = draft.source;
        if !owner.current() {
            return;
        }
        audit.set(None);
        audit_failed.set(false);
        let generation = crate::features::draft::Edit::default();
        audit_generation.set(generation.clone());
        spawn(async move {
            let result = async {
                owner.revalidate().await?;
                if *audit_generation.peek() != generation {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                owner.endpoint()?.secret_audit(draft.id.clone(), None).await
            }
            .await;
            if owner.revalidate().await.is_err()
                || !owner.current()
                || *audit_generation.peek() != generation
            {
                return;
            }
            match result {
                Ok(value) => {
                    audit_id.set(Some(draft.id));
                    audit_source.set(Some(owner));
                    audit.set(Some(value));
                }
                Err(_) => audit_failed.set(true),
            }
        });
    });
    // Revokes or deletes the secret once its confirmation is accepted.
    let mut change = move |reference: SecretRef,
                           delete: bool,
                           source: super::settings_services::RequestOwner| {
        confirm.set(None);
        if !source.current() {
            crate::features::notice::show(
                app,
                "The machine or session changed, so the confirmation was not sent.",
            );
            return;
        }
        busy.set(true);
        let operation = crate::features::draft::Edit::default();
        flight.set(operation.clone());
        let request = ChangeSecretRequest { reference };
        let owner = source;
        spawn(async move {
            if owner.revalidate().await.is_err() || !owner.current() || *flight.peek() != operation
            {
                // Nothing was sent: release the busy flag for this operation only.
                if *flight.peek() == operation {
                    busy.set(false);
                    crate::features::notice::show(app, "Nothing was changed.");
                }
                return;
            }
            let result = match owner.endpoint() {
                Ok(endpoint) => {
                    if delete {
                        endpoint.delete_secret(request).await
                    } else {
                        endpoint.revoke_secret(request).await
                    }
                }
                Err(e) => Err(e),
            };
            if owner.revalidate().await.is_err() || !owner.current() || *flight.peek() != operation
            {
                return;
            }
            if super::settings_services::write_settled(&result) {
                busy.set(false);
            }
            match result {
                Ok(_) => {
                    editor.set(None);
                    editor_open.set(false);
                    refresh += 1;
                }
                Err(e) => crate::features::notice::show(app, e.to_string()),
            }
        });
    };
    // The next page of the list shown, for the same machine and place.
    let mut more = move |after: String| {
        let Some(loaded) = page.peek().clone().filter(|p| {
            p.current(&selected_place()) && p.value.next_after.as_ref() == Some(&after)
        }) else {
            return;
        };
        list_error.set(None);
        let generation = crate::features::draft::Edit::default();
        load_generation.set(generation.clone());
        spawn(async move {
            let current =
                || *load_generation.peek() == generation && loaded.current(&selected_place());
            let result = read_page(&loaded.owner, loaded.place.clone(), Some(after), current).await;
            if !current() {
                return;
            }
            match result {
                Ok(next) => page.with_mut(|page| {
                    if let Some(page) = page {
                        page.value.items.extend(next.items);
                        page.value.next_after = next.next_after;
                    }
                }),
                Err(error) => list_error.set(Some(error.to_string())),
            }
        });
    };
    let (projects, bots) = {
        let state = app.read();
        (state.projects.registered.clone(), state.bots.items.clone())
    };
    // Yours, then each project, then each bot.
    let places = std::iter::once(DropdownOption {
        value: Place::You.key(),
        label: "Yours".into(),
    })
    .chain(projects.iter().map(|p| DropdownOption {
        value: Place::Project(p.id.clone()).key(),
        label: p.label.clone(),
    }))
    .chain(bots.iter().map(|bot| DropdownOption {
        value: Place::Bot(bot.id.clone()).key(),
        label: bot.name.clone(),
    }))
    .collect::<Vec<_>>();
    let place_name = {
        let (projects, bots) = (projects.clone(), bots.clone());
        move |place: &Place| match place {
            Place::You => "Yours".to_owned(),
            Place::Space(id) => id.clone(),
            Place::Project(id) => projects
                .iter()
                .find(|p| p.id == *id)
                .map_or_else(|| "A removed project".to_owned(), |p| p.label.clone()),
            Place::Bot(id) => bots
                .iter()
                .find(|bot| bot.id == *id)
                .map_or_else(|| "A removed bot".to_owned(), |bot| bot.name.clone()),
        }
    };
    let now = crate::platform::clock::now_seconds();
    let when = |at: i64| {
        crate::features::formatting::local_datetime(
            at,
            crate::platform::clock::utc_offset_minutes(at),
        )
    };
    let rows = current_page.clone().map(|p| p.items).unwrap_or_default();
    let open_state = form
        .as_ref()
        .and_then(|draft| rows.iter().find(|row| row.reference.id == draft.id))
        .map(|row| row.state);
    let mut open = move |row: Option<SecretView>| {
        let source = match &row {
            Some(_) => match page
                .peek()
                .as_ref()
                .filter(|p| p.current(&selected_place()))
                .map(|p| p.owner.clone())
            {
                Some(source) => source,
                None => return,
            },
            None => super::settings_services::RequestOwner::view(run_view::capture(app)),
        };
        tab.set("Details".into());
        revealed.set(false);
        audit.set(None);
        audit_failed.set(false);
        audit_generation.set(Default::default());
        editor_open.set(true);
        editor.set(Some(match row {
            Some(row) => saved_editor(row, source),
            None => new_editor(&selected_place(), source),
        }));
    };
    let mut open_new = open;
    let close = move || {
        if busy() {
            return;
        }
        editor.set(None);
        editor_open.set(false);
        flight.set(Default::default());
    };
    // The bot or project page's "New secret…".
    let mut seen_create = use_signal(|| create.map(|count| *count.peek()).unwrap_or_default());
    use_effect(move || {
        let Some(count) = create.map(|count| count()) else {
            return;
        };
        if count != *seen_create.peek() {
            seen_create.set(count);
            if !*busy.peek() && editor.peek().is_none() {
                open_new(None);
            }
        }
    });
    let mut close_footer = close;
    let mut close_dialog = close;
    let shown_error = list_error();
    let list_title = place_name(&list_place);
    let overlays = rsx! {
        if editor_open() {
            if let Some(draft) = form.clone() {
                {
                    let kind = Kind::of(&draft.definition);
                    let account = match &draft.definition.metadata {
                        Some(SecretMetadata::Account { username, note }) => Some((username.clone(), note.clone())),
                        _ => None,
                    };
                    // A bot's own secret stays with that bot; one made on a project's page with the project.
                    let owner_fixed = embedded || draft.baseline.as_ref().is_some_and(|saved| matches!(saved.owner, SecretOwner::Bot { .. } | SecretOwner::Space { .. }));
                    rsx! {
                        crate::features::dialogs::SettingsDialog {
                            title: if draft.definition.name.is_empty() { if draft.expected.is_some() { "Secret".to_owned() } else { "New secret".to_owned() } } else { draft.definition.name.clone() },
                            desktop: !compact, sheet: compact, blocked: pending || draft.activity.composing, on_close: move |_| close_dialog(),
                            tabs: draft.expected.is_some().then(|| rsx! {
                                crate::features::settings_controls::SettingsEditorTabs {
                                    labels: vec!["Details".into(), "Activity".into()], selected: tab(),
                                    onchange: move |next: String| { if next == "Activity" { load_audit.call(()); } tab.set(next); }
                                }
                            }),
                            footer: rsx! {
                                if let Some(revision) = draft.expected {
                                    for (delete, label) in [(true, "Delete"), (false, "Revoke")] {
                                        Button { r#type: "button", class: if delete { "sk-btn danger" } else { "sk-btn" },
                                            disabled: pending || stale || draft.conflict || (!delete && open_state == Some(SecretState::Revoked)),
                                            onclick: {
                                                let source = draft.source.clone();
                                                let reference = SecretRef { id: draft.id.clone(), revision };
                                                move |_| if source.current() { confirm.set(Some((reference.clone(), delete, source.clone()))); }
                                            },
                                            "{label}" }
                                    }
                                }
                                span { class: "grow" }
                                Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| close_footer(), "Cancel" }
                                Button { r#type: "button", class: "sk-btn primary",
                                    disabled: pending || stale || draft.conflict || draft.activity.composing || !draft.dirty(),
                                    onclick: submit, if draft.expected.is_some() { "Save" } else { "Add secret" } }
                            },
                            if tab() == "Activity" && draft.expected.is_some() {
                                if let Some(history) = audit() {
                                    if history.entries.is_empty() { div { class: "sk-empty", "No activity yet" } }
                                    else {
                                        div { class: "sk-card",
                                            for row in history.entries {
                                                SkRow { title: format!("{:?}", row.action), meta: format!("{} · version {}", when(row.at), row.reference.revision) }
                                            }
                                        }
                                    }
                                    if let Some(before) = history.next_before {
                                        Button { r#type: "button", class: "sk-btn ghost", style: "margin-top:8px", disabled: pending, onclick: move |_| {
                                            let Some(id) = audit_id.peek().clone() else { return; };
                                            let Some(owner) = audit_source.peek().clone().filter(|s| s.current()) else { return; };
                                            let generation = crate::features::draft::Edit::default();
                                            audit_generation.set(generation.clone());
                                            spawn(async move {
                                                let result = async {
                                                    owner.revalidate().await?;
                                                    if *audit_generation.peek() != generation { return Err(kanto_client::connection::ClientError::StaleContext); }
                                                    owner.endpoint()?.secret_audit(id, Some(before)).await
                                                }.await;
                                                if owner.revalidate().await.is_err() || !owner.current() || *audit_generation.peek() != generation { return; }
                                                match result { Ok(value) => audit.set(Some(value)), Err(e) => crate::features::notice::show(app, e.to_string()) }
                                            });
                                        }, "Show older" }
                                    }
                                } else if audit_failed() {
                                    p { role: "status", class: "sk-note", "Couldn't load activity." }
                                } else {
                                    crate::features::settings::kit::SettingsSkeleton {}
                                }
                            } else {
                                div { class: "sk-form",
                                    if stale { p { role: "alert", class: "sk-alert", "The machine or project changed. These edits belong to the previous one; discard them to edit here." } }
                                    // Kind first: it decides which fields follow.
                                    if draft.expected.is_none() {
                                        SkSeg { label: "Kind", labels: KINDS.iter().map(|(_, label)| *label).collect::<Vec<_>>(),
                                            selected: KINDS.iter().position(|(value, _)| *value == kind), disabled: pending || stale,
                                            on_change: move |index: usize| edit(editor, |e| e.definition.metadata = Some(KINDS[index].0.metadata())) }
                                    }
                                    label { class: "sk-field", span { "Name" }
                                        Input { class: "sk-input", aria_label: "Name", value: draft.definition.name.clone(), placeholder: kind.name_placeholder(),
                                            disabled: pending || stale, autocomplete: "off", spellcheck: "false",
                                            oninput: move |event: FormEvent| edit(editor, |e| e.definition.name = event.value()) }
                                    }
                                    if let Some((username, _)) = account.clone() {
                                        label { class: "sk-field", span { "Login" }
                                            Input { class: "sk-input", aria_label: "Login", value: username, placeholder: "name@example.com",
                                                disabled: pending || stale, autocomplete: "off", spellcheck: "false",
                                                oninput: move |event: FormEvent| edit(editor, |e| if let Some((username, _)) = account_mut(&mut e.definition) { *username = event.value() }) }
                                        }
                                    }
                                    div { class: "sk-field",
                                        label { r#for: "secret-value", "{kind.value_label()}" }
                                        if draft.expected.is_some() { span { class: "sk-field-hint", "Hidden. Type a new one to replace it." } }
                                        span { class: "sk-secret",
                                            // A textarea preserves multiline pastes (an SSH key) before and after Show.
                                            Textarea { id: "secret-value", class: "sk-input mono secret-line",
                                                "data-masked": (!revealed()).to_string(),
                                                rows: if kind == Kind::Ssh { "4" } else { "1" }, autocomplete: "off", autocapitalize: "off", spellcheck: "false",
                                                placeholder: match (draft.expected.is_some(), kind) { (true, _) => "Replace…", (false, Kind::Ssh) => "Paste the private key", (false, Kind::Account) => "", (false, Kind::Token) => "Paste the token" },
                                                value: draft.replacement.0.clone(), disabled: pending || stale,
                                                oncompositionstart: move |_| composition(editor, true), oncompositionend: move |_| composition(editor, false),
                                                oninput: move |event: FormEvent| edit(editor, |e| e.replacement = ProtectedValue(event.value())) }
                                            Button { r#type: "button", class: "sk-secret-eye", aria_label: if revealed() { "Hide" } else { "Show" },
                                                aria_pressed: revealed().to_string(), aria_controls: "secret-value", onclick: move |_| revealed.toggle(),
                                                SkIcon { name: if revealed() { "eye-off" } else { "eye" } } }
                                        }
                                    }
                                    if let Some((_, note)) = account {
                                        label { class: "sk-field", span { "Note" }
                                            span { class: "sk-field-hint", "Where it signs in, how to get past a second step" }
                                            Textarea { class: "sk-input", aria_label: "Note", rows: "3", value: note, disabled: pending || stale,
                                                oninput: move |event: FormEvent| edit(editor, |e| if let Some((_, note)) = account_mut(&mut e.definition) { *note = event.value() }) }
                                        }
                                    }
                                    div { class: "sk-grid",
                                        div { class: "sk-field", span { "Belongs to" }
                                            Dropdown { value: form_place.key(), options: places.clone(), aria_label: "Belongs to", searchable: places.len() > 8,
                                                disabled: pending || stale || owner_fixed,
                                                on_change: move |value: String| edit(editor, |e| {
                                                    let place = Place::parse(&value);
                                                    e.definition.owner = place.owner();
                                                    match place {
                                                        Place::Bot(_) => e.definition.consumers.retain(|c| *c == SecretConsumer::shell() || c.kind == SecretConsumerKind::McpEnvironment),
                                                        Place::Space(_) => e.definition.consumers.retain(|c| *c == SecretConsumer::shell()),
                                                        _ => {}
                                                    }
                                                }) }
                                        }
                                        div { class: "sk-field", span { "Expires" }
                                            Dropdown { value: draft.expiry.choice(), aria_label: "Expires",
                                                options: [("never".to_owned(), "Never".to_owned())].into_iter()
                                                    .chain(draft.saved_expiry().map(|at| ("kept".to_owned(), when(at))))
                                                    .chain([("30", "In 30 days"), ("90", "In 90 days"), ("365", "In a year")].map(|(v, l)| (v.to_owned(), l.to_owned())))
                                                    .map(|(value, label)| DropdownOption { value, label }).collect::<Vec<_>>(),
                                                on_change: move |value: String| edit(editor, |e| e.expiry = Expiry::from_choice(&value)) }
                                        }
                                    }
                                    if !options.is_empty() || !draft.definition.consumers.is_empty() {
                                        div {
                                            div { class: "sk-section-head", h2 { "Give to" } }
                                            div { class: "sk-card",
                                                for option in options.iter().cloned() {
                                                    SkRow { key: "{option.choice.consumer:?}", title: option.choice.label.replace(" (machine scope)", ""), meta: option.unavailable_reason.clone().unwrap_or_default(), icon: "plug",
                                                        end: rsx! { SkSwitch { label: option.choice.label.clone(), disabled: pending || stale || option.unavailable_reason.is_some(),
                                                            value: draft.definition.consumers.contains(&option.choice.consumer),
                                                            on_change: { let consumer = option.choice.consumer.clone(); move |on: bool| edit(editor, |e| { e.definition.consumers.retain(|c| c != &consumer); if on { e.definition.consumers.push(consumer.clone()); } }) } } } }
                                                }
                                                for consumer in unavailable_bindings.iter().cloned() {
                                                    SkRow { title: format!("{:?} · {}", consumer.kind, consumer.slot), meta: "Not available", icon: "plug",
                                                        end: rsx! {
                                                            Button { r#type: "button", class: "sk-btn ghost", disabled: pending || stale,
                                                                onclick: move |_| edit(editor, |e| e.definition.consumers.retain(|c| c != &consumer)), "Remove" }
                                                        } }
                                                }
                                            }
                                        }
                                    }
                                    if draft.conflict { SecretConflict { editor, pending, stale, review } }
                                }
                            }
                        }
                    }
                }
            }
        }
        if active {
            crate::primitives::motion::Presented { open: confirm().is_some(),
                if let Some((reference, delete, confirmed_source)) = confirm() {
                    ConfirmSettingsActionDialog { title: if delete { "Delete secret?" } else { "Revoke secret?" },
                        description: format!("{} stops being used right away.", form.as_ref().map_or("The secret", |d| d.definition.name.as_str())),
                        action: if delete { "Delete" } else { "Revoke" }, on_cancel: move |_| confirm.set(None),
                        on_confirm: move |_| change(reference.clone(), delete, confirmed_source.clone()) }
                }
            }
        }
    };
    if embedded {
        let loaded = current_page.is_some();
        // A project's list also holds the secrets of yours given to it; its page draws those.
        let own = rows
            .iter()
            .filter(|row| Place::of(&row.definition) == list_place)
            .cloned()
            .collect::<Vec<_>>();
        let tag = if bot.is_some() {
            "Its own"
        } else {
            "Only this project"
        };
        return rsx! {
            for row in own.iter().cloned() {
                SkRow { key: "{row.reference.id}", title: row.definition.name.clone(), icon: Kind::of(&row.definition).icon().to_owned(),
                    meta: [secret_line(&row.definition), tag.to_owned()].join(" · "),
                    onclick: { let row = row.clone(); move |_| if !busy() && editor.peek().is_none() { open(Some(row.clone())) } },
                    end: state_chip(row.state) }
            }
            if loaded && own.is_empty() && show_empty { p { class: "sk-empty-line", "No secrets yet" } }
            if shown_error.is_some() {
                p { role: "alert", class: "sk-alert", "Couldn't load its own secrets." }
            }
            {overlays}
        };
    }
    rsx! {
        style { dangerous_inner_html: crate::features::settings::MACHINE_DATA_STYLE }
        SkPage { label: "Secrets",
            section { aria_label: "Secrets",
                div { class: "sk-section-head",
                    h2 { class: "sk-title-repeat", "Secrets" }
                    div { class: "sk-toolbar",
                        if places.len() > 1 {
                            div { class: "sk-control",
                                Dropdown { value: list_place.key(), options: places.clone(), aria_label: "Show secrets for", searchable: places.len() > 8,
                                    on_change: move |value: String| {
                                        let next = Place::parse(&value);
                                        if *filter.peek() != next {
                                            load_generation.set(Default::default());
                                            page.set(None);
                                            filter.set(next);
                                        }
                                    } }
                            }
                        }
                        Button { r#type: "button", class: "sk-btn primary", disabled: pending || editor().is_some(),
                            onclick: move |_| open_new(None), SkIcon { name: "plus" } "Add secret" }
                    }
                }
                div { class: "sk-card", aria_label: list_title,
                    for row in rows.iter().cloned() {
                        SkRow { key: "{row.reference.id}", title: row.definition.name.clone(), icon: Kind::of(&row.definition).icon().to_owned(),
                            meta: [
                                secret_line(&row.definition),
                                match row.definition.consumers.len() { 0 => String::new(), 1 => "1 use".to_owned(), n => format!("{n} uses") },
                                row.definition.expires_at.filter(|at| *at > now && row.state == SecretState::Configured).map(|at| format!("Expires {}", when(at))).unwrap_or_default(),
                            ].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · "),
                            onclick: { let row = row.clone(); move |_| if !busy() && editor.peek().is_none() { open(Some(row.clone())) } },
                            end: state_chip(row.state) }
                    }
                    if current_page.is_some() && rows.is_empty() { div { class: "sk-empty", "No secrets yet" } }
                    if current_page.is_none() && shown_error.is_none() { crate::features::settings::kit::SettingsSkeleton {} }
                }
                if let Some(after) = current_page.as_ref().and_then(|p| p.next_after.clone()) {
                    Button { r#type: "button", class: "sk-btn ghost", style: "margin-top:8px", disabled: pending, onclick: move |_| more(after.clone()), "Show more" }
                }
                if !editor_open() && editor().is_some() {
                    Button { r#type: "button", class: "sk-btn", style: "margin-top:8px", onclick: move |_| editor_open.set(true), "Continue editing" }
                }
                if let Some(message) = shown_error {
                    p { role: "alert", class: "sk-alert", "{message}" }
                    Button { class: "sk-btn", onclick: move |_| refresh += 1, "Retry" }
                }
            }
        }
        {overlays}
    }
}
fn submit_secret(
    mut editor: Signal<Option<Editor>>,
    mut busy: Signal<bool>,
    app: Signal<AppState>,
    mut flight: Signal<crate::features::draft::Edit>,
    mut refresh: Signal<u64>,
    on_conflict: impl FnOnce() + 'static,
) {
    let Some(draft) = editor.peek().clone() else {
        return;
    };
    if *busy.peek()
        || draft.conflict
        || draft.activity.composing
        || !draft.dirty()
        || !draft.source.current()
    {
        return;
    }
    if !draft.definition.has_valid_shell_name() {
        crate::features::notice::show(
            app,
            "Use a valid environment variable name for shell commands.",
        );
        return;
    }
    let owner = draft.source.clone();
    let submitted = draft.activity.edit.clone();
    let request = draft.request();
    busy.set(true);
    let operation = crate::features::draft::Edit::default();
    flight.set(operation.clone());
    spawn(async move {
        let unchanged = || {
            *flight.peek() == operation
                && editor.peek().as_ref().is_some_and(|e| {
                    e.id == draft.id
                        && e.expected == draft.expected
                        && e.activity.accepts(&submitted)
                })
        };
        if owner.revalidate().await.is_err() || !owner.current() || !unchanged() {
            // Nothing was sent: release the busy flag for this operation only.
            if *flight.peek() == operation {
                busy.set(false);
            }
            return;
        }
        let result = match owner.endpoint() {
            Ok(endpoint) => endpoint.save_secret(request).await,
            Err(e) => Err(e),
        };
        if owner.revalidate().await.is_err() || !owner.current() || !unchanged() {
            return;
        }
        if super::settings_services::write_settled(&result) {
            busy.set(false);
        }
        match result {
            Ok(_) => {
                editor.set(None);
                refresh += 1;
            }
            Err(ClientError::Conflict) => {
                if let Some(draft) = editor.write().as_mut() {
                    draft.conflict = true;
                }
                on_conflict();
            }
            Err(failure) => crate::features::notice::show(
                app,
                format!("{failure} Your input was kept and not sent again."),
            ),
        }
    });
}

fn review_saved_secret(
    mut editor: Signal<Option<Editor>>,
    mut busy: Signal<bool>,
    app: Signal<AppState>,
    mut flight: Signal<crate::features::draft::Edit>,
) {
    let Some(draft) = editor.peek().clone().filter(|draft| draft.conflict) else {
        return;
    };
    let owner = draft.source;
    if *busy.peek() || !owner.current() {
        return;
    }
    let id = draft.id;
    busy.set(true);
    let operation = crate::features::draft::Edit::default();
    flight.set(operation.clone());
    spawn(async move {
        let same_operation = || *flight.peek() == operation;
        let current = || owner.current() && same_operation();
        let result = async {
            owner.revalidate().await?;
            if !current() {
                return Err(ClientError::StaleContext);
            }
            let result = owner.endpoint()?.load_secret(id).await?;
            owner.revalidate().await?;
            Ok(result)
        }
        .await;
        if !same_operation() {
            return;
        }
        busy.set(false);
        if !current() {
            return;
        }
        match result {
            Ok(Some(latest)) => {
                if let Some(draft) = editor.write().as_mut() {
                    draft.saved_conflict = Some(latest);
                }
            }
            Ok(None) => {
                crate::features::notice::show(app, "The saved secret is no longer available.")
            }
            Err(failure) => crate::features::notice::show(
                app,
                format!("Couldn't load the saved secret: {failure}"),
            ),
        }
    });
}

#[component]
fn SecretConflict(
    editor: Signal<Option<Editor>>,
    pending: bool,
    stale: bool,
    review: EventHandler<()>,
) -> Element {
    let saved = editor
        .read()
        .as_ref()
        .and_then(|draft| draft.saved_conflict.clone());
    rsx! {
        Div { class: "grid gap-2",
            if let Some(saved) = saved {
                p { "This secret changed. Review the saved details before saving again." }
                p { "{saved.definition.name} · {state_label(saved.state)} · version {saved.reference.revision}" }
                p { "Belongs to: " {match &saved.definition.owner {
                    SecretOwner::You => "Yours",
                    SecretOwner::Space { id } | SecretOwner::Project { id } | SecretOwner::Bot { id } => id.as_str(),
                }} }
                if let Some(expires) = saved.definition.expires_at {
                    p { "Expires: {crate::features::formatting::local_datetime(expires, 0)}" }
                }
                for consumer in &saved.definition.consumers {
                    p { key: "{consumer:?}", "{consumer.kind:?} · {consumer.id} · {consumer.slot}" }
                }
                Button { class: "kanto-button", disabled: pending || stale,
                    onclick: move |_| edit(editor, |draft| {
                        if draft.activity.composing || !draft.source.current() {
                            return;
                        }
                        let Some(saved) = draft.saved_conflict.take() else { return };
                        draft.expected = Some(saved.reference.revision);
                        draft.expiry = Expiry::for_saved(saved.definition.expires_at);
                        draft.baseline = Some(saved.definition.clone());
                        draft.definition = saved.definition;
                        draft.conflict = false;
                    }), "Use saved details and keep my value" }
            } else {
                Button { class: "kanto-button", disabled: pending || stale, onclick: move |_| review.call(()), "Read saved details" }
            }
        }
    }
}

/// A chip only when the secret can't be used; a configured one shows none.
fn state_chip(state: SecretState) -> Option<Element> {
    let (class, label) = match state {
        SecretState::Configured => return None,
        SecretState::Revoked => ("sk-chip bad", "Revoked"),
        SecretState::Expired => ("sk-chip bad", "Expired"),
        SecretState::Unavailable => ("sk-chip warn", "Missing"),
    };
    Some(rsx! { span { class, "{label}" } })
}
fn edit(mut editor: Signal<Option<Editor>>, update: impl FnOnce(&mut Editor)) {
    if let Some(editor) = editor.write().as_mut() {
        update(editor);
        editor.activity.edited();
    }
}
fn composition(mut editor: Signal<Option<Editor>>, active: bool) {
    if let Some(editor) = editor.write().as_mut() {
        editor.activity.composition(active);
    }
}
pub(crate) fn new_id() -> String {
    // Existing app edit identity is not a durable ID. Use browser/native-independent
    // wall clock + a mounted sequence; runtime global uniqueness rejects collisions.
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    #[cfg(target_arch = "wasm32")]
    let millis = js_sys::Date::now() as u128;
    #[cfg(not(target_arch = "wasm32"))]
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{millis:x}-{n:x}")
}

#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Probe {
        app: Option<Signal<AppState>>,
        scope: Option<ScopeId>,
    }
    impl PartialEq for Probe {
        fn eq(&self, other: &Self) -> bool {
            std::ptr::eq(self, other)
        }
    }
    fn root(probe: Rc<RefCell<Probe>>) -> Element {
        let app = use_signal(AppState::default);
        let owner = dioxus::core::current_scope_id();
        use_context_provider(|| session::Connection {
            endpoint: Err(kanto_client::connection::ClientError::Offline),
            owner,
            run_observer: Default::default(),
        });
        use_hook(|| {
            let mut p = probe.borrow_mut();
            p.app = Some(app);
            p.scope = Some(owner);
        });
        rsx! {}
    }
    #[test]
    fn runtime_and_principal_aba_never_adopt_retained_editor_or_erase_composer() {
        let probe = Rc::new(RefCell::new(Probe::default()));
        let mut dom = VirtualDom::new_with_props(root, probe.clone());
        dom.rebuild_in_place();
        let mut app = probe.borrow().app.unwrap();
        let scope = probe.borrow().scope.unwrap();
        dom.in_scope(scope, || {
            app.write().chat.input = "保持🦀\r\ncomposer\n".into();
            let original_binding = kanto_contracts::identity::SessionBinding {
                runtime_id: "0".repeat(32),
                principal_id: "a".into(),
                session_id: "a".repeat(64),
            };
            app.write().auth.binding = Some(original_binding.clone());
            let source = run_view::capture(app);
            let mut editor = Editor {
                id: "stable".into(),
                expected: None,
                definition: SecretDefinition {
                    name: "Name".into(),
                    metadata: None,
                    owner: SecretOwner::You,
                    consumers: vec![],
                    expires_at: None,
                },
                expiry: Expiry::Never,
                baseline: None,
                conflict: false,
                saved_conflict: None,
                replacement: ProtectedValue("🗝\r\nsecret\n".into()),
                activity: Activity::default(),
                source: crate::features::settings_services::RequestOwner::view(source),
            };
            let submitted = editor.activity.edit.clone();
            app.write().runtime.selection_epoch = Default::default(); // A -> B
            app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "1".repeat(32),
                principal_id: "b".into(),
                session_id: "b".repeat(64),
            });
            app.write().auth.selection_epoch = Default::default();
            app.write().runtime.selection_epoch = Default::default(); // B -> A, same labels
            app.write().auth.binding = Some(original_binding);
            app.write().auth.selection_epoch = Default::default();
            assert!(!editor.source.current());
            editor.definition.name = "Temporary".into();
            editor.activity.edited();
            editor.definition.name = "Name".into();
            editor.activity.edited();
            assert!(!editor.activity.accepts(&submitted));
            assert_eq!(
                editor.request().replacement.unwrap().expose_for_write(),
                "🗝\r\nsecret\n"
            );
            assert_eq!(app.peek().chat.input, "保持🦀\r\ncomposer\n");
        });
    }
    #[test]
    fn a_secret_belongs_to_one_place_and_a_bots_own_goes_only_to_shell_commands() {
        for (place, owner) in [
            (Place::You, SecretOwner::You),
            (
                Place::Space("team".into()),
                SecretOwner::Space { id: "team".into() },
            ),
            (
                Place::Project("project:a".into()),
                SecretOwner::Project {
                    id: "project:a".into(),
                },
            ),
            (
                Place::Bot("scout".into()),
                SecretOwner::Bot { id: "scout".into() },
            ),
        ] {
            assert_eq!(Place::parse(&place.key()), place);
            let definition = SecretDefinition {
                name: "SHOP".into(),
                metadata: None,
                owner: place.owner(),
                consumers: vec![],
                expires_at: None,
            };
            assert_eq!(Place::of(&definition), place);
            assert_eq!(definition.owner, owner);
        }
        let shell = kanto_frontend_shared::presentation::secrets::shell_use();
        assert!(Place::Bot("scout".into()).permits(&shell));
        let mut account = SecretDefinition {
            name: "Shop login".into(),
            metadata: Some(Kind::Account.metadata()),
            owner: SecretOwner::You,
            consumers: vec![],
            expires_at: None,
        };
        assert_eq!(Kind::of(&account), Kind::Account);
        assert_eq!(secret_line(&account), "Account");
        *account_mut(&mut account).unwrap().0 = "me@example.com".into();
        assert_eq!(secret_line(&account), "Account · me@example.com");
        account.metadata = None;
        assert_eq!(Kind::of(&account), Kind::Token);
    }
    #[test]
    fn protected_value_debug_never_discloses_unicode_or_newlines() {
        let value = ProtectedValue("🗝\r\nsecret\n".into());
        assert_eq!(format!("{value:?}"), "[REDACTED]");
        let input = SecretInput::new(value.0);
        assert_eq!(input.expose_for_write(), "🗝\r\nsecret\n");
    }
}
