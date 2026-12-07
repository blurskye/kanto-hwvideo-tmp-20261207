//! Settings › Secrets: this machine's secrets, the namespaces you made (given whole to bots and
//! projects, even while empty) and each project's own. A bot's own secrets live on its page. A row
//! opens the secret's page (`secrets_editor`). New at the top is the one way to add: a namespace or
//! a secret in any of those places. A long card shows five rows and Show N more. A value is typed
//! once and never shown.

use super::{
    catalog::Page,
    detail::{Trail, TrailEvent},
    layout::{self, card, chevron, row, row_icon, row_text, SelectMenu},
    modal,
    schedules::{chip, format_time},
    secret_spaces::{self, list_names, RenameDialog, RenameEvent},
    secrets_editor::Detail,
};
use crate::{
    composer::input::{InputEvent, TextInput},
    icons, net,
    session::Session,
    theme::{px, Theme, TEXT_BASE, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, Focusable,
    FontWeight, Render, SharedString, Subscription, Task, Window,
};
use kanto_client::{
    bots::BotConnection,
    connection::ClientError,
    conversations::ConversationConnection,
    hooks::HooksConnection,
    mcp_settings::McpSettingsConnection,
    native::NativeConnection,
    network_settings::NetworkSettingsConnection,
    projects::ProjectConnection,
    secrets::{new_secret_id, SecretSpacesConnection, SecretsConnection},
};
use kanto_contracts::{
    bots::Bot,
    projects::ProjectDirectory,
    secrets::{
        valid_command_environment_slot, SaveSecretRequest, SecretConsumer, SecretDefinition,
        SecretInput, SecretMetadata, SecretOwner, SecretSpace, SecretState, SecretView,
    },
};
use kanto_frontend_shared::presentation::secrets::{hook_uses, mcp_uses, proxy_use, ConfiguredUse};
use std::collections::HashMap;

/// Rows a card shows before its Show more.
const CARD_ROWS: usize = 5;
/// The hint under a typed value.
const KEPT: &str = "Kept encrypted. Agents use it by name and never see it";
/// The most MCP server pages read for Give to.
const MAX_MCP_PAGES: usize = 20;

/// The one namespace a secret belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    You,
    /// One you made, by its ID.
    Space(String),
    Project(String),
    Bot(String),
}

impl Owner {
    pub(super) fn of(definition: &SecretDefinition) -> Self {
        match &definition.owner {
            SecretOwner::You => Self::You,
            SecretOwner::Space { id } => Self::Space(id.clone()),
            SecretOwner::Project { id } => Self::Project(id.clone()),
            SecretOwner::Bot { id } => Self::Bot(id.clone()),
        }
    }

    pub(super) fn wire(&self) -> SecretOwner {
        match self {
            Self::You => SecretOwner::You,
            Self::Space(id) => SecretOwner::Space { id: id.clone() },
            Self::Project(id) => SecretOwner::Project { id: id.clone() },
            Self::Bot(id) => SecretOwner::Bot { id: id.clone() },
        }
    }

    /// What tells two cards with one title apart.
    fn kind_word(&self) -> &'static str {
        match self {
            Self::Project(_) => "project",
            _ => "namespace",
        }
    }
}

/// What a secret holds. Only the shape is stored; the value stays write-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Token,
    Account,
    Ssh,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Token, Self::Account, Self::Ssh];

    pub(super) fn of(metadata: Option<&SecretMetadata>) -> Self {
        match metadata {
            Some(SecretMetadata::Account { .. }) => Self::Account,
            Some(SecretMetadata::Ssh) => Self::Ssh,
            Some(SecretMetadata::Token) | None => Self::Token,
        }
    }

    fn choice(self) -> &'static str {
        match self {
            Self::Token => "Token",
            Self::Account => "Account login",
            Self::Ssh => "SSH key",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Token => "Token",
            Self::Account => "Account",
            Self::Ssh => "SSH key",
        }
    }

    pub(super) fn value_label(self) -> &'static str {
        match self {
            Self::Token => "Token",
            Self::Account => "Password",
            Self::Ssh => "Key",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Account => icons::KIT_USERS,
            Self::Token | Self::Ssh => icons::KIT_KEY,
        }
    }

    fn name_hint(self) -> &'static str {
        match self {
            Self::Token => "e.g. GITHUB_TOKEN",
            Self::Account => "e.g. Shop login",
            Self::Ssh => "e.g. BUILD_BOX_SSH_KEY",
        }
    }
}

/// A row's second line: an account's login, else what kind of secret it is.
pub(super) fn kind_line(kind: Kind, username: &str) -> String {
    match kind {
        Kind::Account if !username.is_empty() => username.to_owned(),
        kind => kind.label().to_owned(),
    }
}

pub(super) fn secret_line(definition: &SecretDefinition) -> String {
    let username = match &definition.metadata {
        Some(SecretMetadata::Account { username, .. }) => username.as_str(),
        _ => "",
    };
    kind_line(Kind::of(definition.metadata.as_ref()), username)
}

/// A token or key is offered to shell commands under its own name, when that name can be one.
/// Which chats and bots may use it is decided by their grants.
pub(super) fn with_shell(
    mut consumers: Vec<SecretConsumer>,
    kind: Kind,
    name: &str,
) -> Vec<SecretConsumer> {
    let shell = SecretConsumer::shell();
    consumers.retain(|consumer| *consumer != shell);
    if kind != Kind::Account && valid_command_environment_slot(name) {
        consumers.push(shell);
    }
    consumers.sort();
    consumers
}

/// Whether another secret in the same place has this name, ignoring case.
pub(super) fn name_taken(
    name: &str,
    owner: &Owner,
    secrets: &[SecretView],
    except: Option<&str>,
) -> bool {
    let name = name.trim().to_lowercase();
    secrets.iter().any(|secret| {
        Some(secret.reference.id.as_str()) != except
            && Owner::of(&secret.definition) == *owner
            && secret.definition.name.trim().to_lowercase() == name
    })
}

/// "Used by A, B +2", or nothing.
fn used_by(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("Used by {one}"),
        [one, two] => format!("Used by {one}, {two}"),
        [one, two, rest @ ..] => format!("Used by {one}, {two} +{}", rest.len()),
    }
}

/// A label above its control, with an optional line under it.
pub(super) fn field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<String>,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(TEXT_SMALL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.secondary)
                .child(label.into()),
        )
        .child(control)
        .children(hint.map(|hint| {
            div()
                .text_size(px(TEXT_SMALL))
                .text_color(theme.muted)
                .child(hint)
        }))
}

/// Everything the page reads: the places a secret can belong to, every secret and the uses.
struct Loaded {
    projects: Vec<ProjectDirectory>,
    /// Each project's name by its folder ID; a folder without a saved project uses its label.
    titles: HashMap<String, String>,
    bots: Vec<Bot>,
    spaces: Vec<SecretSpace>,
    /// The namespaces each project was given, by the project's folder ID.
    project_spaces: HashMap<String, Vec<String>>,
    /// The projects each secret of yours was given to, by the secret's ID.
    given_to: HashMap<String, Vec<String>>,
    secrets: Vec<SecretView>,
    uses: Vec<ConfiguredUse>,
}

async fn load(connection: &NativeConnection) -> Result<Loaded, ClientError> {
    let (projects, bots, records, spaces) = futures_util::join!(
        connection.projects(),
        connection.bots(),
        connection.list_projects(),
        connection.list_secret_spaces()
    );
    let (projects, bots, spaces) = (projects?, bots?, spaces?);
    // Without the saved projects a card falls back to the folder's label.
    let records = records.unwrap_or_default();
    let titles = projects
        .iter()
        .filter_map(|project| {
            let record = records
                .iter()
                .find(|record| Some(record.id) == project.record_id)?;
            Some((project.id.clone(), record.title.clone()))
        })
        .collect();
    let mut project_spaces = HashMap::new();
    if !spaces.is_empty() {
        for project in &projects {
            let Some(record_id) = project.record_id else {
                continue;
            };
            let identity = kanto_contracts::projects::SavedProjectIdentity {
                project_id: record_id,
                directory_id: project.id.clone(),
            };
            // A project whose list can't be read shows as not given anything.
            if let Ok(view) = connection.project_secret_spaces(identity).await {
                project_spaces.insert(project.id.clone(), view.spaces);
            }
        }
    }
    let mut secrets = Vec::new();
    let scopes =
        std::iter::once(None).chain(projects.iter().map(|project| Some(project.id.clone())));
    let mut given_to: HashMap<String, Vec<String>> = HashMap::new();
    for project in scopes {
        let mut after = None;
        loop {
            let page = connection.list_secrets(project.clone(), after).await?;
            // A project's list also holds the secrets of yours given to it.
            if let Some(project) = &project {
                for secret in &page.items {
                    if secret.definition.owner == SecretOwner::You {
                        given_to
                            .entry(secret.reference.id.clone())
                            .or_default()
                            .push(project.clone());
                    }
                }
            }
            secrets.extend(page.items);
            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }
    }
    for space in &spaces {
        secrets.extend(secret_spaces::space_secrets(connection, &space.id).await?);
    }
    for bot in &bots {
        let mut after = None;
        loop {
            let page = connection.list_bot_secrets(bot.id.clone(), after).await?;
            secrets.extend(page.items);
            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }
    }
    // A project's list also holds the secrets of yours given to it; each shows once, where the
    // store first listed it.
    let mut seen = std::collections::HashSet::new();
    secrets.retain(|secret| seen.insert(secret.reference.id.clone()));
    let uses = load_uses(connection).await;
    Ok(Loaded {
        projects,
        titles,
        bots,
        spaces,
        project_spaces,
        given_to,
        secrets,
        uses,
    })
}

/// What a secret can be given to on this machine: proxies, hooks and MCP server slots. A read
/// that fails leaves its uses out.
async fn load_uses(connection: &NativeConnection) -> Vec<ConfiguredUse> {
    let mut uses = Vec::new();
    if let Ok(view) = connection.load_network_settings().await {
        uses.extend(view.configuration.proxies.iter().map(proxy_use));
    }
    if let Ok(hooks) = connection.hooks().await {
        uses.extend(hooks.iter().flat_map(hook_uses));
    }
    let mut after: Option<String> = None;
    for _ in 0..MAX_MCP_PAGES {
        let Ok(page) = connection.list_mcp_settings(after.take()).await else {
            break;
        };
        uses.extend(page.items.iter().flat_map(mcp_uses));
        match page.next_after {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    uses.sort_by(|a, b| a.consumer.cmp(&b.consumer));
    uses.dedup_by(|a, b| a.consumer == b.consumer);
    uses
}

/// The New secret dialog. Kind comes first: it decides which fields follow.
struct NewSecret {
    /// A retried add reuses the record's ID.
    id: String,
    kind: Kind,
    owner: Owner,
    name: Entity<TextInput>,
    value: Entity<TextInput>,
    key: Entity<TextInput>,
    login: Entity<TextInput>,
    note: Entity<TextInput>,
    owner_menu: bool,
    tried: bool,
    saving: bool,
}

impl NewSecret {
    fn secret<'a>(&self, cx: &'a App) -> &'a str {
        match self.kind {
            Kind::Ssh => self.key.read(cx).text(),
            Kind::Token | Kind::Account => self.value.read(cx).text(),
        }
    }

    fn problem(&self, secrets: &[SecretView], cx: &App) -> Option<String> {
        let name = self.name.read(cx).text().trim();
        if name.is_empty() {
            return Some("Give it a name.".into());
        }
        if name_taken(name, &self.owner, secrets, None) {
            return Some("That name is taken here.".into());
        }
        if self.kind == Kind::Account && self.login.read(cx).text().trim().is_empty() {
            return Some("Add the login.".into());
        }
        if self.secret(cx).is_empty() {
            return Some(format!(
                "Add the {}.",
                self.kind.value_label().to_lowercase()
            ));
        }
        None
    }

    fn request(&self, cx: &App) -> SaveSecretRequest {
        let name = self.name.read(cx).text().trim().to_owned();
        let metadata = match self.kind {
            Kind::Token => SecretMetadata::Token,
            Kind::Account => SecretMetadata::Account {
                username: self.login.read(cx).text().trim().to_owned(),
                note: self.note.read(cx).text().trim().to_owned(),
            },
            Kind::Ssh => SecretMetadata::Ssh,
        };
        SaveSecretRequest {
            id: self.id.clone(),
            expected_revision: None,
            definition: SecretDefinition {
                consumers: with_shell(Vec::new(), self.kind, &name),
                name,
                metadata: Some(metadata),
                owner: self.owner.wire(),
                expires_at: None,
            },
            replacement: Some(SecretInput::new(self.secret(cx).to_owned())),
        }
    }
}

/// What the New secret dialog tells the page it was opened from.
pub(super) enum NewSecretEvent {
    Added,
    Closed,
}

/// Settings › Secrets' New also makes a namespace, which is just a name.
struct NewSpace {
    making: bool,
    name: Entity<TextInput>,
    /// Every namespace, so a name isn't used twice.
    spaces: Vec<SecretSpace>,
}

/// The New secret dialog. From Settings › Secrets you pick where it belongs, or make a namespace
/// instead; a project's page fixes it to that project and says so under the title.
pub(super) struct NewSecretDialog {
    session: Session,
    form: NewSecret,
    /// Where it can belong, with each place's name; empty when the owner is fixed.
    places: Vec<(Owner, SharedString)>,
    /// "Only site can use it", when the page it is made from fixes the owner.
    subtitle: Option<String>,
    /// The secrets already saved, so a name isn't used twice in one place.
    secrets: Vec<SecretView>,
    /// Offered from Settings › Secrets' New: Secret | Namespace.
    space: Option<NewSpace>,
}

impl EventEmitter<NewSecretEvent> for NewSecretDialog {}

impl NewSecretDialog {
    pub(super) fn new(
        session: Session,
        owner: Owner,
        places: Vec<(Owner, SharedString)>,
        subtitle: Option<String>,
        secrets: Vec<SecretView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let single = |cx: &mut Context<Self>, placeholder: &'static str, masked: bool| {
            cx.new(|cx| {
                let input = TextInput::new(cx, placeholder, false, masked)
                    .faint_placeholder()
                    .tab_stop();
                if masked {
                    input.reject_multiline_paste()
                } else {
                    input
                }
            })
        };
        let name = single(cx, Kind::Token.name_hint(), false);
        let value = single(cx, "Paste the token", true);
        let login = single(cx, "name@example.com", false);
        let key = cx.new(|cx| {
            TextInput::new(cx, "Paste the private key", true, true)
                .faint_placeholder()
                .tab_stop()
        });
        let note = cx.new(|cx| {
            TextInput::new(
                cx,
                "Where it signs in, how to get past a second step",
                true,
                false,
            )
            .faint_placeholder()
            .tab_stop()
        });
        for input in [&name, &value, &login, &key, &note] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        window.focus(&name.read(cx).focus_handle(cx));
        Self {
            session,
            form: NewSecret {
                id: new_secret_id(),
                kind: Kind::Token,
                owner,
                name,
                value,
                key,
                login,
                note,
                owner_menu: false,
                tried: false,
                saving: false,
            },
            places,
            subtitle,
            secrets,
            space: None,
        }
    }

    /// Settings › Secrets' New: a Secret | Namespace switch above the form.
    fn offering_spaces(mut self, spaces: Vec<SecretSpace>, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            TextInput::new(cx, "e.g. Acme", false, false)
                .faint_placeholder()
                .tab_stop()
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        self.space = Some(NewSpace {
            making: false,
            name,
            spaces,
        });
        self
    }

    fn making_space(&self) -> bool {
        self.space.as_ref().is_some_and(|space| space.making)
    }

    fn set_making(&mut self, making: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(space) = &mut self.space else {
            return;
        };
        space.making = making;
        self.form.tried = false;
        self.form.owner_menu = false;
        let focus = if making {
            space.name.read(cx).focus_handle(cx)
        } else {
            self.form.name.read(cx).focus_handle(cx)
        };
        window.focus(&focus);
        cx.notify();
    }

    fn space_problem(&self, cx: &App) -> Option<&'static str> {
        let space = self.space.as_ref()?;
        secret_spaces::name_problem(space.name.read(cx).text(), &space.spaces, None)
    }

    fn add_space(&mut self, cx: &mut Context<Self>) {
        if self.form.saving {
            return;
        }
        self.form.tried = true;
        let Some(space) = &self.space else {
            return;
        };
        if self.space_problem(cx).is_some() {
            return cx.notify();
        }
        let name = space.name.read(cx).text().trim().to_owned();
        self.form.saving = true;
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .save_secret_space(None, name)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            |dialog, result, cx| {
                match result {
                    Ok(()) => cx.emit(NewSecretEvent::Added),
                    Err(_) => {
                        dialog.form.saving = false;
                        crate::toast::show("Couldn't add the namespace.", cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let form = &mut self.form;
        form.kind = kind;
        form.name
            .update(cx, |input, cx| input.set_placeholder(kind.name_hint(), cx));
        let placeholder = match kind {
            Kind::Token => "Paste the token",
            Kind::Account | Kind::Ssh => "",
        };
        form.value
            .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        if self.making_space() {
            return self.add_space(cx);
        }
        let form = &mut self.form;
        if form.saving {
            return;
        }
        form.tried = true;
        if form.problem(&self.secrets, cx).is_some() {
            cx.notify();
            return;
        }
        let request = form.request(cx);
        form.saving = true;
        let connection = self.session.connection.clone();
        cx.notify();
        net::run(
            cx,
            async move {
                connection
                    .save_secret(request)
                    .await
                    .map(|_| ())
                    .map_err(|_| String::new())
            },
            |dialog, result, cx| {
                match result {
                    Ok(()) => cx.emit(NewSecretEvent::Added),
                    Err(_) => {
                        dialog.form.saving = false;
                        crate::toast::show("Couldn't add the secret.", cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.form.saving {
            cx.emit(NewSecretEvent::Closed);
        }
    }

    /// Escape closes the Belongs to menu first, then the dialog.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.form.owner_menu {
            self.form.owner_menu = false;
            cx.notify();
        } else {
            self.close(cx);
        }
    }
}

impl Render for NewSecretDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let form = &self.form;
        let mut kinds = layout::segments(theme).w_full();
        for (index, kind) in Kind::ALL.into_iter().enumerate() {
            kinds = kinds.child(
                layout::segment(
                    ("secret-kind", index),
                    kind.choice(),
                    form.kind == kind,
                    theme,
                )
                .flex_1()
                .on_click(
                    cx.listener(move |dialog, _: &ClickEvent, _, cx| dialog.set_kind(kind, cx)),
                ),
            );
        }
        // Secret | Namespace, when New was pressed at the top of Settings › Secrets.
        let mut fields = div().flex().flex_col().gap(px(14.));
        if let Some(space) = &self.space {
            let mut what = layout::segments(theme).w_full();
            for (index, (label, making)) in [("Secret", false), ("Namespace", true)]
                .into_iter()
                .enumerate()
            {
                what = what.child(
                    layout::segment(
                        ("secret-new-what", index),
                        label,
                        space.making == making,
                        theme,
                    )
                    .flex_1()
                    .on_click(cx.listener(
                        move |dialog, _: &ClickEvent, window, cx| {
                            dialog.set_making(making, window, cx)
                        },
                    )),
                );
            }
            fields = fields.child(what);
            if space.making {
                let problem = form.tried.then(|| self.space_problem(cx)).flatten();
                fields = fields
                    .child(field(
                        "Name",
                        layout::input_box(space.name.clone(), theme),
                        Some("Give it to bots and projects; they get every secret in it".into()),
                        theme,
                    ))
                    .children(problem.map(|problem| layout::alert(problem.to_owned(), theme)));
            }
        }
        // Where it belongs comes first: it decides who may use what follows.
        if !self.making_space() && !self.places.is_empty() {
            let owners: Vec<Owner> = self.places.iter().map(|(owner, _)| owner.clone()).collect();
            let labels: Vec<SharedString> =
                self.places.iter().map(|(_, name)| name.clone()).collect();
            let selected = owners.iter().position(|owner| *owner == form.owner);
            let place = layout::select_with_hint(
                "secret-new-owner",
                320.,
                &labels,
                selected,
                form.owner_menu,
                form.saving,
                "",
                None,
                SelectMenu::Inline,
                theme,
                cx,
                |dialog, open, cx| {
                    dialog.form.owner_menu = open;
                    cx.notify();
                },
                move |dialog, index, cx| {
                    if let Some(owner) = owners.get(index) {
                        dialog.form.owner = owner.clone();
                        dialog.form.owner_menu = false;
                        cx.notify();
                    }
                },
            );
            let name = self
                .places
                .iter()
                .find(|(owner, _)| *owner == form.owner)
                .map_or_else(String::new, |(_, name)| name.to_string());
            let hint = match &form.owner {
                Owner::You => "Given to chats, bots and projects".to_owned(),
                Owner::Space(_) => format!("Everyone given {name} can use it"),
                Owner::Project(_) | Owner::Bot(_) => format!("Only {name} can use it"),
            };
            fields = fields.child(field("Belongs to", place, Some(hint), theme));
        }
        if self.making_space() {
            return self.frame(fields, theme, window, cx);
        }
        let form = &self.form;
        fields = fields.child(kinds).child(field(
            "Name",
            layout::input_box(form.name.clone(), theme),
            None,
            theme,
        ));
        // Where a value is typed, it says what happens to it.
        let kept = || Some(KEPT.to_owned());
        fields = match form.kind {
            Kind::Token => fields.child(field(
                "Token",
                layout::input_box(form.value.clone(), theme),
                kept(),
                theme,
            )),
            Kind::Ssh => fields.child(field(
                "Key",
                layout::input_box(form.key.clone(), theme),
                kept(),
                theme,
            )),
            Kind::Account => fields
                .child(field(
                    "Login",
                    layout::input_box(form.login.clone(), theme),
                    None,
                    theme,
                ))
                .child(field(
                    "Password",
                    layout::input_box(form.value.clone(), theme),
                    kept(),
                    theme,
                ))
                .child(field(
                    "Note",
                    layout::tall_box(form.note.clone(), theme),
                    Some("Where it signs in, how to get past a second step".into()),
                    theme,
                )),
        };
        let problem = form
            .tried
            .then(|| form.problem(&self.secrets, cx))
            .flatten();
        fields = fields.children(problem.map(|problem| layout::alert(problem, theme)));
        self.frame(fields, theme, window, cx)
    }
}

impl NewSecretDialog {
    /// The dialog around the fields: the subtitle a fixed place gives, Cancel and Add.
    fn frame(
        &self,
        fields: Div,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = &self.form;
        let subtitle = self.subtitle.clone().map(|subtitle| {
            div()
                .mt(px(-6.))
                .mb(px(8.))
                .text_size(px(13.))
                .text_color(theme.muted)
                .child(subtitle)
        });
        let body = div().flex().flex_col().children(subtitle).child(fields);
        let footer = layout::footer()
            .child(
                layout::ghost_button("secret-new-cancel", "Cancel", theme)
                    .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.close(cx))),
            )
            .child(
                layout::primary_action("secret-new-add", "Add", form.saving, theme)
                    .on_click(cx.listener(|dialog, _: &ClickEvent, _, cx| dialog.add(cx))),
            );
        let title = if self.space.is_some() {
            "New"
        } else {
            "New secret"
        };
        modal::render(title, body, footer, theme, window, cx, Self::close)
    }
}

/// One namespace's card: its secrets, in the store's order.
struct Group<'a> {
    owner: Owner,
    title: String,
    secrets: Vec<&'a SecretView>,
}

/// The secrets settings page.
pub struct SecretsPage {
    pub(super) session: Session,
    pub(super) trail: Entity<Trail>,
    pub(super) projects: Vec<ProjectDirectory>,
    titles: HashMap<String, String>,
    pub(super) bots: Vec<Bot>,
    pub(super) spaces: Vec<SecretSpace>,
    project_spaces: HashMap<String, Vec<String>>,
    given_to: HashMap<String, Vec<String>>,
    pub(super) secrets: Vec<SecretView>,
    pub(super) uses: Vec<ConfiguredUse>,
    loaded: bool,
    failed: bool,
    _load: Option<Task<()>>,
    search: Entity<TextInput>,
    /// The cards whose Show more was pressed.
    expanded: Vec<Owner>,
    creating: Option<(Entity<NewSecretDialog>, Subscription)>,
    /// The namespace whose ⋯ menu is open.
    space_menu: Option<String>,
    renaming: Option<(Entity<RenameDialog>, Subscription)>,
    /// Delete namespace asks first; true while the delete is on its way.
    deleting: Option<(String, bool)>,
    pub(super) detail: Option<Detail>,
    /// A save is in flight; the next change waits here and goes after it.
    pub(super) saving: bool,
    pub(super) queued: Option<SaveSecretRequest>,
    _subscriptions: Vec<Subscription>,
}

impl SecretsPage {
    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(cx, "Search secrets", false, false).tab_stop());
        let typed = cx.subscribe(&search, |_: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                cx.notify();
            }
        });
        // A crumb above the secret closes it; what was typed saves first.
        let crumbs = cx.subscribe(&trail, |page: &mut Self, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Secrets,
                    depth: 1,
                }
            ) {
                page.leave_secret(cx);
            }
        });
        Self {
            session,
            trail,
            projects: Vec::new(),
            titles: HashMap::new(),
            bots: Vec::new(),
            spaces: Vec::new(),
            project_spaces: HashMap::new(),
            given_to: HashMap::new(),
            secrets: Vec::new(),
            uses: Vec::new(),
            loaded: false,
            failed: false,
            _load: None,
            search,
            expanded: Vec::new(),
            creating: None,
            space_menu: None,
            renaming: None,
            deleting: None,
            detail: None,
            saving: false,
            queued: None,
            _subscriptions: vec![typed, crumbs],
        }
    }

    /// Reads the page's daemon data again. The settings window calls this each time it opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move { load(&connection).await });
        self._load = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(loaded) => {
                        page.projects = loaded.projects;
                        page.titles = loaded.titles;
                        page.bots = loaded.bots;
                        page.spaces = loaded.spaces;
                        page.project_spaces = loaded.project_spaces;
                        page.given_to = loaded.given_to;
                        page.secrets = loaded.secrets;
                        page.uses = loaded.uses;
                        page.loaded = true;
                        page.failed = false;
                        page.refresh_secret(cx);
                    }
                    // A list already shown stays; only a first read that fails says so.
                    Err(_) => page.failed = !page.loaded,
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The place's name as people read it: This machine, the namespace's, the project's or the
    /// bot's.
    pub(super) fn place(&self, owner: &Owner) -> String {
        match owner {
            Owner::You => "This machine".into(),
            Owner::Space(id) => self
                .spaces
                .iter()
                .find(|space| &space.id == id)
                .map_or_else(|| "A removed namespace".into(), |space| space.name.clone()),
            Owner::Project(id) => self
                .projects
                .iter()
                .find(|project| &project.id == id)
                .map_or_else(
                    || "A removed project".into(),
                    |project| {
                        self.titles
                            .get(&project.id)
                            .cloned()
                            .unwrap_or_else(|| project.label.clone())
                    },
                ),
            Owner::Bot(id) => self
                .bots
                .iter()
                .find(|bot| &bot.id == id)
                .map_or_else(|| "A removed bot".into(), |bot| bot.name.clone()),
        }
    }

    /// The bots that use a secret: its own bot, the bots that can work in its project, or for
    /// yours the bots given it by ID. Bots are never given a namespace.
    pub(super) fn users(&self, secret_id: &str, definition: &SecretDefinition) -> Vec<&Bot> {
        match Owner::of(definition) {
            Owner::Bot(id) => self.bots.iter().filter(|bot| bot.id == id).collect(),
            Owner::Space(_) => Vec::new(),
            Owner::Project(id) => self
                .bots
                .iter()
                // Its own row, or Any project.
                .filter(|bot| bot.projects.reaches(&id))
                .collect(),
            Owner::You => self
                .bots
                .iter()
                .filter(|bot| bot.secrets.iter().any(|grant| grant.id == secret_id))
                .collect(),
        }
    }

    /// Every place a secret can be made in from here: this machine, your namespaces, each project.
    /// A bot's own are made on its page.
    fn owners(&self) -> Vec<Owner> {
        std::iter::once(Owner::You)
            .chain(
                self.spaces
                    .iter()
                    .map(|space| Owner::Space(space.id.clone())),
            )
            .chain(
                self.projects
                    .iter()
                    .map(|project| Owner::Project(project.id.clone())),
            )
            .collect()
    }

    /// The projects a namespace was given to.
    fn holders(&self, id: &str) -> Vec<String> {
        self.projects
            .iter()
            .filter(|project| {
                self.project_spaces
                    .get(&project.id)
                    .is_some_and(|spaces| spaces.iter().any(|space| space == id))
            })
            .map(|project| self.place(&Owner::Project(project.id.clone())))
            .collect()
    }

    /// The secrets this page lists: every one but a bot's own.
    fn listed(&self) -> impl Iterator<Item = &SecretView> {
        self.secrets
            .iter()
            .filter(|secret| !matches!(secret.definition.owner, SecretOwner::Bot { .. }))
    }

    /// The secrets grouped by place: this machine, the namespaces you made (even empty ones,
    /// unless a search is on), each project.
    fn groups(&self, query: &str) -> Vec<Group<'_>> {
        let order = self.owners();
        let mut groups: Vec<Group> = self
            .spaces
            .iter()
            .map(|space| Group {
                owner: Owner::Space(space.id.clone()),
                title: space.name.clone(),
                secrets: Vec::new(),
            })
            .collect();
        for secret in self.listed() {
            let owner = Owner::of(&secret.definition);
            let title = self.place(&owner);
            let username = match &secret.definition.metadata {
                Some(SecretMetadata::Account { username, .. }) => username.as_str(),
                _ => "",
            };
            let words = format!("{} {username} {title}", secret.definition.name).to_lowercase();
            if !words.contains(query) {
                continue;
            }
            match groups.iter_mut().find(|group| group.owner == owner) {
                Some(group) => group.secrets.push(secret),
                None => groups.push(Group {
                    owner,
                    title,
                    secrets: vec![secret],
                }),
            }
        }
        let rank = |owner: &Owner| {
            order
                .iter()
                .position(|known| known == owner)
                .unwrap_or(order.len())
        };
        groups.retain(|group| {
            !group.secrets.is_empty()
                || (query.is_empty() && matches!(group.owner, Owner::Space(_)))
        });
        groups.sort_by_key(|group| rank(&group.owner));
        groups
    }

    /// New: a namespace, or a secret in a picked place.
    fn open_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.loaded || self.creating.is_some() {
            return;
        }
        let places = self
            .owners()
            .into_iter()
            .map(|owner| {
                let name = SharedString::from(self.place(&owner));
                (owner, name)
            })
            .collect();
        let (session, secrets) = (self.session.clone(), self.secrets.clone());
        let spaces = self.spaces.clone();
        let dialog = cx.new(|cx| {
            NewSecretDialog::new(session, Owner::You, places, None, secrets, window, cx)
                .offering_spaces(spaces, cx)
        });
        self.watch_new(dialog, cx);
    }

    fn watch_new(&mut self, dialog: Entity<NewSecretDialog>, cx: &mut Context<Self>) {
        let events = cx.subscribe(&dialog, |page: &mut Self, _, event: &NewSecretEvent, cx| {
            if matches!(event, NewSecretEvent::Added) {
                page.reload(cx);
            }
            page.creating = None;
            cx.notify();
        });
        self.creating = Some((dialog, events));
        cx.notify();
    }

    /// Escape closes the open dialog or menu first.
    pub(super) fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some((dialog, _)) = &self.creating {
            dialog.update(cx, |dialog, cx| dialog.dismiss(cx));
            return true;
        }
        if let Some((dialog, _)) = &self.renaming {
            dialog.update(cx, |dialog, cx| dialog.close(cx));
            return true;
        }
        if self.deleting.is_some() || self.space_menu.is_some() {
            self.close_space_dialogs(cx);
            return true;
        }
        self.dismiss_secret_dialog(cx)
    }

    fn set_space_menu(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.space_menu = id;
        cx.notify();
    }

    fn rename_space(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.space_menu = None;
        let Some(space) = self.spaces.iter().find(|space| space.id == id).cloned() else {
            return cx.notify();
        };
        let (session, spaces) = (self.session.clone(), self.spaces.clone());
        let dialog = cx.new(|cx| RenameDialog::new(session, &space, spaces, window, cx));
        let events = cx.subscribe(&dialog, |page: &mut Self, _, event: &RenameEvent, cx| {
            if matches!(event, RenameEvent::Renamed) {
                page.reload(cx);
            }
            page.renaming = None;
            cx.notify();
        });
        self.renaming = Some((dialog, events));
        cx.notify();
    }

    fn ask_delete_space(&mut self, id: &str, cx: &mut Context<Self>) {
        self.space_menu = None;
        self.deleting = Some((id.to_owned(), false));
        cx.notify();
    }

    fn close_space_dialogs(&mut self, cx: &mut Context<Self>) {
        self.space_menu = None;
        if !self.deleting.as_ref().is_some_and(|(_, busy)| *busy) {
            self.deleting = None;
        }
        cx.notify();
    }

    /// Deletes the namespace, its secrets and every grant of it.
    fn delete_space(&mut self, cx: &mut Context<Self>) {
        let Some((id, busy)) = &mut self.deleting else {
            return;
        };
        if *busy {
            return;
        }
        *busy = true;
        let (connection, id) = (self.session.connection.clone(), id.clone());
        net::run(
            cx,
            async move {
                connection
                    .delete_secret_space(id)
                    .await
                    .map_err(|_| String::new())
            },
            |page, result, cx| {
                page.deleting = None;
                match result {
                    Ok(()) => page.reload(cx),
                    Err(_) => crate::toast::show("Couldn't delete the namespace.", cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// "Delete Acme?": what goes with it, and who loses it.
    fn delete_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, busy) = self.deleting.as_ref()?;
        let theme = Theme::for_appearance(window.appearance());
        let inside = self
            .secrets
            .iter()
            .filter(|secret| secret_spaces::in_space(secret, id))
            .count();
        let holders = self.holders(id);
        let lines = [
            match inside {
                0 => String::new(),
                1 => "Its secret is deleted too.".into(),
                count => format!("Its {count} secrets are deleted too."),
            },
            match holders.len() {
                0 => String::new(),
                1 => format!("{} loses it.", holders[0]),
                _ => format!("{} lose it.", list_names(&holders)),
            },
        ];
        let text: Vec<&str> = lines
            .iter()
            .map(String::as_str)
            .filter(|line| !line.is_empty())
            .collect();
        let text = if text.is_empty() {
            "It has nothing in it.".to_owned()
        } else {
            text.join(" ")
        };
        let footer = layout::footer()
            .child(
                layout::outline_button("space-delete-cancel", "Cancel", theme).on_click(
                    cx.listener(|page, _: &ClickEvent, _, cx| page.close_space_dialogs(cx)),
                ),
            )
            .child(
                layout::danger_button("space-delete-confirm", "Delete", theme)
                    .when(*busy, |button| button.opacity(0.5))
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.delete_space(cx))),
            );
        let body = div()
            .text_size(px(TEXT_BASE))
            .text_color(theme.secondary)
            .child(text);
        let title = format!("Delete {}?", self.place(&Owner::Space(id.clone())));
        Some(modal::render(
            &title,
            body,
            footer,
            theme,
            window,
            cx,
            Self::close_space_dialogs,
        ))
    }

    /// A namespace's ⋯: Rename and Delete namespace.
    fn space_actions(
        &self,
        id: &str,
        title: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.space_menu.as_deref() == Some(id);
        let toggle = id.to_owned();
        let trigger = layout::icon_button(
            SharedString::from(format!("space-menu-{id}")),
            icons::MORE,
            "",
            theme,
        )
        .border_color(gpui::transparent_black())
        .debug_selector({
            let label = format!("{title} actions");
            move || label.clone()
        })
        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
            let next = (!open).then(|| toggle.clone());
            page.set_space_menu(next, cx)
        }));
        let menu = open.then(|| {
            let (rename, delete) = (id.to_owned(), id.to_owned());
            crate::dropdown::surface(theme)
                .min_w(px(180.))
                .child(
                    crate::dropdown::row("space-rename", theme)
                        .child(crate::dropdown::row_icon(icons::KIT_EDIT, theme))
                        .child(crate::dropdown::label("Rename", None, theme))
                        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                            page.rename_space(&rename, window, cx)
                        })),
                )
                .child(
                    crate::dropdown::row("space-delete", theme)
                        .foreground(theme.danger, theme.danger, theme.danger)
                        .child(icons::icon(icons::KIT_TRASH, px(14.), theme.danger))
                        .child(crate::dropdown::label("Delete namespace", None, theme))
                        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                            page.ask_delete_space(&delete, cx)
                        })),
                )
                .into_any_element()
        });
        crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|page, _, _, cx| page.set_space_menu(None, cx)),
        )
    }

    fn group_head(
        &self,
        group: &Group,
        duplicate: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let lead = icons::icon(
            match &group.owner {
                Owner::Project(_) => icons::KIT_FOLDER,
                Owner::Space(_) => icons::KIT_LAYERS,
                Owner::You | Owner::Bot(_) => icons::KIT_MONITOR,
            },
            px(15.),
            theme.secondary,
        );
        // The mock's head: the kind tucked after the name, the count in medium, who holds a
        // namespace a little further off.
        let muted = |text: String| div().text_size(px(13.)).text_color(theme.muted).child(text);
        div()
            .min_h(px(20.))
            .mb(px(8.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .child(lead)
            .child(layout::section_title(group.title.clone(), theme))
            .when(duplicate, |head| {
                head.child(muted(format!("· {}", group.owner.kind_word())).ml(px(-4.)))
            })
            .child(muted(group.secrets.len().to_string()).font_weight(gpui::FontWeight::MEDIUM))
            .when_some(
                match &group.owner {
                    Owner::Space(id) => Some(id.clone()),
                    _ => None,
                },
                |head, id| {
                    let holders = self.holders(&id);
                    let given = if holders.is_empty() {
                        "Not given to anyone yet".to_owned()
                    } else {
                        format!("Given to {}", list_names(&holders))
                    };
                    head.child(muted(given).ml(px(8.)))
                        .child(div().flex_1())
                        .child(self.space_actions(&id, &group.title, theme, cx))
                },
            )
    }

    fn secret_row(
        &self,
        secret: &SecretView,
        last: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let definition = &secret.definition;
        // One line: when it expires, else who uses it, else its kind or login.
        let meta = match definition
            .expires_at
            .filter(|_| secret.state != SecretState::Expired)
        {
            Some(at) => format!("Expires {}", format_time(at)),
            None => {
                let mut users: Vec<String> = match Owner::of(definition) {
                    Owner::Space(_) | Owner::Bot(_) => Vec::new(),
                    _ => self
                        .users(&secret.reference.id, definition)
                        .into_iter()
                        .map(|bot| bot.name.clone())
                        .collect(),
                };
                for project in self
                    .given_to
                    .get(&secret.reference.id)
                    .into_iter()
                    .flatten()
                {
                    let name = self.place(&Owner::Project(project.clone()));
                    if !users.contains(&name) {
                        users.push(name);
                    }
                }
                let users: Vec<&str> = users.iter().map(String::as_str).collect();
                Some(used_by(&users))
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| secret_line(definition))
            }
        };
        let state = match secret.state {
            SecretState::Revoked => Some(chip("Revoked", Some(theme.danger), theme)),
            SecretState::Expired => Some(chip("Expired", Some(theme.danger), theme)),
            SecretState::Unavailable => Some(chip("Missing", None, theme)),
            SecretState::Configured => None,
        };
        let id = secret.reference.id.clone();
        row(theme, last)
            .id(SharedString::from(format!("secret-{id}")))
            .cursor_pointer()
            .hover(move |row| row.bg(theme.hover))
            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                page.open_secret(&id, window, cx)
            }))
            .child(row_icon(
                Kind::of(definition.metadata.as_ref()).icon(),
                theme,
            ))
            .child(row_text(definition.name.clone(), meta, theme))
            .children(state)
            .child(chevron(theme))
    }

    fn list(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let groups = self.groups(&query);
        let mut page = layout::page();
        // The search (once there are a few) and New, which asks where the secret belongs.
        page = page.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(self.listed().count() > 3, |top| {
                            top.child(layout::search_box(self.search.clone(), theme))
                        }),
                )
                .child(
                    layout::add_button("secrets-new", "New", true, theme).on_click(
                        cx.listener(|page, _: &ClickEvent, window, cx| page.open_new(window, cx)),
                    ),
                ),
        );
        if groups.is_empty() {
            let empty = if query.is_empty() {
                "No secrets yet"
            } else {
                "No secrets match"
            };
            return page.child(card(theme).child(layout::empty(empty, theme).pl(px(40.))));
        }
        for (index, group) in groups.iter().enumerate() {
            // A search shows every match; otherwise a card shows its first few.
            let shown = if query.is_empty() && !self.expanded.contains(&group.owner) {
                group.secrets.len().min(CARD_ROWS)
            } else {
                group.secrets.len()
            };
            let duplicate = groups
                .iter()
                .any(|other| other.owner != group.owner && other.title == group.title);
            let mut rows = card(theme);
            if group.secrets.is_empty() {
                rows = rows.child(layout::empty("Nothing in it yet", theme).pl(px(40.)));
            }
            for (row, secret) in group.secrets.iter().take(shown).enumerate() {
                rows = rows.child(self.secret_row(secret, row + 1 == shown, theme, cx));
            }
            let hidden = group.secrets.len() - shown;
            let owner = group.owner.clone();
            // Show more sits at the left, under the card.
            let more = (hidden > 0).then(|| {
                div().mt(px(4.)).flex().flex_row().child(
                    layout::ghost_button(
                        ("secrets-more", index),
                        &format!("Show {hidden} more"),
                        theme,
                    )
                    .on_click(cx.listener(
                        move |page, _: &ClickEvent, _, cx| {
                            page.expanded.push(owner.clone());
                            cx.notify();
                        },
                    )),
                )
            });
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .child(self.group_head(group, duplicate, theme, cx))
                    .child(rows)
                    .children(more),
            );
        }
        page
    }
}

impl Render for SecretsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.detail.is_some() && self.trail.read(cx).on(Page::Secrets).next().is_some() {
            return self.secret_page(theme, window, cx);
        }
        let list = if self.failed {
            layout::page().child(layout::note("Couldn't load secrets.", theme))
        } else if !self.loaded {
            layout::page().child(crate::motion::loading("Loading", theme))
        } else {
            self.list(theme, cx)
        };
        let dialog = self.creating.as_ref().map(|(dialog, _)| dialog.clone());
        let renaming = self.renaming.as_ref().map(|(dialog, _)| dialog.clone());
        let deleting = self.delete_dialog(window, cx);
        div()
            .child(list)
            .children(dialog)
            .children(renaming)
            .children(deleting)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::secrets::{SecretConsumerKind, SecretRef};

    fn secret(id: &str, name: &str, project: Option<&str>, bot: Option<&str>) -> SecretView {
        SecretView {
            reference: SecretRef {
                id: id.into(),
                revision: 1,
            },
            definition: SecretDefinition {
                name: name.into(),
                metadata: None,
                owner: match (bot, project) {
                    (Some(bot), _) => SecretOwner::Bot { id: bot.into() },
                    (None, Some(project)) => SecretOwner::Project { id: project.into() },
                    (None, None) => SecretOwner::You,
                },
                consumers: Vec::new(),
                expires_at: None,
            },
            state: SecretState::Configured,
            updated_at: 0,
        }
    }

    #[test]
    fn a_row_says_the_kind_and_an_accounts_login() {
        let mut definition = secret("a", "Shop login", None, None).definition;
        assert_eq!(secret_line(&definition), "Token");
        definition.metadata = Some(SecretMetadata::Account {
            username: "me@example.com".into(),
            note: String::new(),
        });
        assert_eq!(secret_line(&definition), "me@example.com");
        definition.metadata = Some(SecretMetadata::Ssh);
        assert_eq!(secret_line(&definition), "SSH key");
        assert_eq!(Kind::Account.value_label(), "Password");
    }

    #[test]
    fn tokens_reach_shell_commands_under_a_valid_name_only() {
        let shell = SecretConsumer::shell();
        assert_eq!(
            with_shell(Vec::new(), Kind::Token, "GITHUB_TOKEN"),
            [shell.clone()]
        );
        assert!(with_shell(vec![shell.clone()], Kind::Token, "my token").is_empty());
        assert!(with_shell(vec![shell.clone()], Kind::Account, "SHOP").is_empty());
        let mcp = SecretConsumer {
            kind: SecretConsumerKind::McpEnvironment,
            id: "github".into(),
            slot: "GITHUB_TOKEN".into(),
        };
        let mut definition = secret("a", "KEY", None, None).definition;
        definition.consumers = with_shell(vec![mcp], Kind::Ssh, "KEY");
        assert_eq!(definition.consumers.len(), 2);
    }

    #[test]
    fn names_are_unique_within_a_place_only() {
        let secrets = [
            secret("a", "TOKEN", None, None),
            secret("b", "TOKEN", Some("site"), None),
        ];
        assert!(name_taken("token ", &Owner::You, &secrets, None));
        assert!(!name_taken("TOKEN", &Owner::You, &secrets, Some("a")));
        assert!(!name_taken(
            "TOKEN",
            &Owner::Bot("x".into()),
            &secrets,
            None
        ));
    }

    #[test]
    fn a_namespace_owner_round_trips_and_users_are_listed_short() {
        let mut spaced = secret("d", "TOKEN", None, None);
        spaced.definition.owner = SecretOwner::Space { id: "acme".into() };
        assert_eq!(Owner::of(&spaced.definition), Owner::Space("acme".into()));
        assert_eq!(Owner::Space("acme".into()).wire(), spaced.definition.owner);
        assert_eq!(used_by(&["A", "B", "C", "D"]), "Used by A, B +2");
        assert_eq!(used_by(&[]), "");
    }
}
