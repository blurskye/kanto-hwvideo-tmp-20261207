//! Bot defaults, the saved roster and each bot’s identity page.

use super::catalog::Page;
use super::detail::{Trail, TrailEvent};
use super::layout::{
    add_row, card, chevron, compact_section, icon_column, note, outline_button, row, row_text, run,
    switch,
};
use crate::avatar;
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Entity, Render, Subscription, Window,
};
use kanto_client::bots::BotConnection;
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_contracts::bots::Bot;
use kanto_contracts::configuration::Configuration;
use kanto_contracts::projects::ProjectDirectory;
use kanto_contracts::secrets::{SecretOwner, SecretState, SecretView};
use std::{collections::HashMap, future::Future, rc::Rc, time::Duration};

mod editor;
mod model;
use editor::{engine_label, Editor, OpenBot};
pub(super) use editor::{from_bot, of_bot};

#[cfg(test)]
mod tests;

/// This machine's secrets, which a bot is given one at a time.
fn machine_secret(secret: &SecretView) -> bool {
    secret.definition.owner == SecretOwner::You && secret.state != SecretState::Revoked
}

/// What a bot's Secrets list reads: this machine's secrets, and each project's own.
type SecretsRead = (Vec<SecretView>, HashMap<String, Vec<SecretView>>);

/// The delete confirmation's line: its chats stay, and what goes with it.
pub(crate) fn removal_text(goes: &kanto_contracts::bots::BotBelongings) -> String {
    let parts: Vec<String> = [
        (goes.schedules, "schedule"),
        (goes.channels, "integration"),
        (goes.secrets, "secret"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, word)| format!("{count} {word}{}", if count == 1 { "" } else { "s" }))
    .collect();
    match parts.as_slice() {
        [] => "Its chats stay. It stops answering.".to_owned(),
        [one] => format!("Its chats stay. Deleted with it: {one}."),
        [rest @ .., last] => format!(
            "Its chats stay. Deleted with it: {} and {last}.",
            rest.join(", ")
        ),
    }
}

/// Settings › Hooks, from the bot's Hooks row.
pub(super) struct OpenHooks;
impl gpui::EventEmitter<OpenHooks> for BotsPage {}

/// A chat the bot started, opened from its page.
pub(super) struct OpenChat(pub(super) i64);
impl gpui::EventEmitter<OpenChat> for BotsPage {}

/// Deleting a bot kept or removed the projects it made.
pub(super) struct ProjectsChanged;
impl gpui::EventEmitter<ProjectsChanged> for BotsPage {}

/// A bot's memory.md block: Settings › Memory.
pub(super) use super::prompt_stack::OpenMemory;
impl gpui::EventEmitter<OpenMemory> for BotsPage {}

/// A schedule's row on the bot's Runs tab: that schedule, on Scheduled.
pub(super) struct OpenSchedule(pub(super) String);
impl gpui::EventEmitter<OpenSchedule> for BotsPage {}

/// "Open project" on a project grant: that project's page, by its folder id.
pub(super) struct OpenProject(pub(super) String);
impl gpui::EventEmitter<OpenProject> for BotsPage {}

pub struct BotsPage {
    session: Session,
    bots: Option<Vec<Bot>>,
    roster_read: Option<gpui::Task<()>>,
    roster_error: Option<ClientError>,
    busy: bool,
    active: bool,
    configuration: Option<Configuration>,
    configuration_read: Option<gpui::Task<()>>,
    configuration_error: Option<ClientError>,
    catalog_read: Option<gpui::Task<()>>,
    /// This machine's live secrets, which Add secret offers.
    machine_secrets: Vec<SecretView>,
    /// Each project's own secrets, by project id; a bot gets them with the project.
    project_secrets: HashMap<String, Vec<SecretView>>,
    secrets_read: Option<gpui::Task<()>>,
    secrets_error: Option<ClientError>,
    projects: Option<Vec<ProjectDirectory>>,
    project_names: HashMap<String, String>,
    projects_read: Option<gpui::Task<()>>,
    projects_error: Option<ClientError>,
    /// The composer's agent | model | effort picker, over the open bot's draft.
    runtime: Entity<crate::composer::Composer>,
    models: Rc<[crate::composer::ModelChoice]>,
    model_catalog: crate::composer::ModelCatalogStatus,
    trail: Entity<Trail>,
    _subscriptions: [Subscription; 2],
    /// What is running on the machine shown, for the Chats rows.
    live: Option<(
        Entity<crate::live::Live>,
        crate::live::MachineKey,
        Subscription,
    )>,
    editor: Option<Editor>,
    pending_editor: Option<OpenBot>,
    loading: bool,
    /// The open bot's Integrations tab: the integrations page, showing only its own.
    integrations: Option<Entity<super::connectors::ConnectorsPage>>,
}

impl BotsPage {
    pub fn new(session: Session, trail: Entity<Trail>, cx: &mut Context<Self>) -> Self {
        // Deeper details, such as the full prompt, close themselves.
        let changes = cx.subscribe(&trail, |page, _, event: &TrailEvent, cx| {
            if matches!(
                event,
                TrailEvent::Close {
                    page: Page::Bots,
                    depth: 1,
                }
            ) {
                page.flush_bot(cx);
                page.flush_stack(cx);
                page.hide_editor(cx);
                cx.notify();
            }
        });
        let runtime = cx.new(crate::composer::Composer::field);
        let picks = cx.subscribe(&runtime, Self::runtime_event);
        Self {
            session,
            bots: None,
            roster_read: None,
            roster_error: None,
            busy: false,
            active: false,
            configuration: None,
            configuration_read: None,
            configuration_error: None,
            projects: None,
            project_names: HashMap::new(),
            projects_read: None,
            projects_error: None,
            runtime,
            models: Rc::default(),
            model_catalog: crate::composer::ModelCatalogStatus::Idle,
            _subscriptions: [changes, picks],
            live: None,
            catalog_read: None,
            machine_secrets: Vec::new(),
            project_secrets: HashMap::new(),
            secrets_read: None,
            secrets_error: None,
            trail,
            editor: None,
            pending_editor: None,
            loading: false,
            integrations: None,
        }
    }

    pub(super) fn set_integrations(&mut self, page: Entity<super::connectors::ConnectorsPage>) {
        self.integrations = Some(page);
    }

    /// What is running on the machine Settings shows, for the Chats rows' Running marks.
    pub(super) fn set_live(
        &mut self,
        live: Entity<crate::live::Live>,
        key: crate::live::MachineKey,
        cx: &mut Context<Self>,
    ) {
        let changes = cx.observe(&live, |_, _, cx| cx.notify());
        self.live = Some((live, key, changes));
        cx.notify();
    }

    fn chat_running(&self, chat_id: i64, cx: &gpui::App) -> bool {
        self.live
            .as_ref()
            .is_some_and(|(live, key, _)| live.read(cx).running(key, chat_id))
    }

    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.active = true;
        self.load_machine_secrets(cx);
        self.load_projects(cx);
        self.models = Rc::default();
        self.seed_new();
        self.load_configuration(cx);
        self.load_model_catalogs(cx);
        self.load_roster(cx);
        // A schedule changed on Scheduled shows when the bot's page comes back.
        self.load_schedules(cx);
    }

    pub(super) fn on_close(&mut self) {
        self.active = false;
        if self.catalog_read.take().is_some() {
            self.model_catalog = crate::composer::ModelCatalogStatus::Idle;
        }
        self.secrets_read = None;
        self.projects_read = None;
        self.configuration_read = None;
        self.roster_read = None;
    }

    fn load_configuration(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.configuration_read.is_some() {
            return;
        }
        self.configuration_error = None;
        let connection = self.session.connection.clone();
        let work = crate::net::spawn(cx, async move { connection.load_configuration().await });
        self.configuration_read = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| page.on_configuration(result, cx));
        }));
        cx.notify();
    }

    fn on_configuration(
        &mut self,
        result: Result<Configuration, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.configuration_read = None;
        match result {
            Ok(configuration) => {
                self.configuration_error = None;
                self.configuration = Some(configuration);
                self.seed_new();
                self.sync_agent_stack(cx);
            }
            Err(error) => self.configuration_error = Some(error),
        }
        cx.notify();
    }

    fn load_roster(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.roster_read.is_some() {
            return;
        }
        self.roster_error = None;
        let connection = self.session.connection.clone();
        let work = crate::net::spawn(cx, async move { connection.bots().await });
        self.roster_read = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| page.on_roster(result, cx));
        }));
        cx.notify();
    }

    fn on_roster(&mut self, result: Result<Vec<Bot>, ClientError>, cx: &mut Context<Self>) {
        self.roster_read = None;
        match result {
            Ok(bots) => self.bots = Some(bots),
            Err(error) => self.roster_error = Some(error),
        }
        cx.notify();
    }

    fn load_projects(&mut self, cx: &mut Context<Self>) {
        if self.projects_read.is_some() {
            return;
        }
        self.projects_error = None;
        let connection = self.session.connection.clone();
        let work = crate::net::spawn(cx, async move {
            use kanto_client::projects::ProjectConnection;
            let connection = &connection;
            read_grants(move || connection.projects()).await
        });
        self.projects_read = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| page.on_projects(result, cx));
        }));
        cx.notify();
    }

    fn on_projects(
        &mut self,
        result: Result<Vec<ProjectDirectory>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.projects_read = None;
        match result {
            Ok(projects) => {
                self.project_names = projects
                    .iter()
                    .filter(|p| !p.label.trim().is_empty())
                    .map(|p| (p.id.clone(), p.label.clone()))
                    .collect();
                self.projects = Some(projects);
            }
            Err(error) => self.projects_error = Some(error),
        }
        cx.notify();
    }

    fn load_machine_secrets(&mut self, cx: &mut Context<Self>) {
        if self.secrets_read.is_some() {
            return;
        }
        self.secrets_error = None;
        let connection = self.session.connection.clone();
        let work = crate::net::spawn(cx, async move {
            use kanto_client::projects::ProjectConnection;
            let connection = &connection;
            read_grants(move || async move {
                let machine = read_secrets(connection, None, machine_secret).await?;
                let mut projects = HashMap::new();
                for project in connection.projects().await? {
                    let owner = SecretOwner::Project {
                        id: project.id.clone(),
                    };
                    let own = read_secrets(connection, Some(project.id.clone()), |s| {
                        s.definition.owner == owner && s.state != SecretState::Revoked
                    })
                    .await?;
                    if !own.is_empty() {
                        projects.insert(project.id, own);
                    }
                }
                Ok::<SecretsRead, ClientError>((machine, projects))
            })
            .await
        });
        self.secrets_read = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |page, cx| page.on_secrets(result, cx));
        }));
        cx.notify();
    }

    fn on_secrets(&mut self, result: Result<SecretsRead, ClientError>, cx: &mut Context<Self>) {
        self.secrets_read = None;
        match result {
            Ok((machine, projects)) => {
                self.machine_secrets = machine;
                self.project_secrets = projects;
            }
            // What was read before stays.
            Err(error) => self.secrets_error = Some(error),
        }
        cx.notify();
    }

    fn read_failure(
        id: &'static str,
        message: &'static str,
        retry: fn(&mut Self, &mut Context<Self>),
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(note(message, theme))
            .child(
                outline_button(id, "Retry", theme)
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| retry(page, cx))),
            )
    }

    fn sections(&self, theme: Theme, cx: &mut Context<Self>) -> [(&'static str, AnyElement); 2] {
        let in_place = super::prefs::current().bots_in_place;
        let mut defaults = card(theme).child(
            row(theme, true)
                .child(row_text("Keep bots in place", "", theme))
                .child(
                    switch("bots-in-place", in_place, theme).on_click(cx.listener(
                        move |_, _: &ClickEvent, _, cx| {
                            super::general::save(
                                "Couldn't save the bot order.",
                                move |prefs| prefs.bots_in_place = !in_place,
                                cx,
                            );
                        },
                    )),
                ),
        );
        if self.configuration_error.is_some() {
            defaults = defaults.child(Self::read_failure(
                "retry-bot-configuration",
                "Couldn't load bot defaults.",
                Self::load_configuration,
                theme,
                cx,
            ));
        }
        let mut list = match &self.bots {
            Some(bots) => {
                let mut list = card(theme);
                if bots.is_empty() {
                    list = list.child(
                        icon_column(row(theme, false))
                            .text_size(px(13.))
                            .text_color(theme.muted)
                            .child("No bots yet"),
                    );
                }
                for (index, bot) in bots.iter().enumerate() {
                    // A running bot says what it is running; otherwise where it runs.
                    let meta = self
                        .live
                        .as_ref()
                        .and_then(|(live, key, _)| live.read(cx).bot_running_line(key, &bot.id))
                        .unwrap_or_else(|| engine_label(&bot.engine).to_owned());
                    list = list.child(
                        row(theme, false)
                            .id(("settings-bot-row", index))
                            .when(self.editor.is_none(), |row| {
                                row.cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover))
                                    .active(move |s| s.bg(theme.hover))
                            })
                            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                                page.open(Some(index), window, cx);
                            }))
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(avatar::avatar(
                                        ("settings-bot-face", index),
                                        avatar::Look::of(bot),
                                        20.,
                                        theme,
                                    )),
                            )
                            .child(row_text(bot.name.clone(), meta, theme))
                            .child(chevron(theme)),
                    );
                }
                list.child(
                    add_row("settings-new-bot", "Add bot", theme).on_click(cx.listener(
                        |page, _: &ClickEvent, window, cx| {
                            if page.editor.is_some() {
                                page.resume_editor(window, cx);
                            } else {
                                page.open(None, window, cx);
                            }
                        },
                    )),
                )
            }
            None => div(),
        };
        if self.roster_error.is_some() {
            list = list.child(Self::read_failure(
                "retry-bot-roster",
                "Couldn't load bots.",
                Self::load_roster,
                theme,
                cx,
            ));
        }
        [
            ("Bot defaults", defaults.into_any_element()),
            ("Bots", list.into_any_element()),
        ]
    }
}

// One retry is enough to recover a brief outage; anything else gets a Retry button.
async fn read_grants<T, F: Future<Output = Result<T, ClientError>>>(
    mut read: impl FnMut() -> F,
) -> Result<T, ClientError> {
    match read().await {
        Err(ClientError::Offline | ClientError::Rejected(502..=504)) => {
            tokio::time::sleep(Duration::from_secs(2)).await;
            read().await
        }
        result => result,
    }
}

/// Every page of one secrets list, sorted by name, keeping what `keep` takes.
async fn read_secrets(
    connection: &kanto_client::native::NativeConnection,
    project: Option<String>,
    keep: impl Fn(&SecretView) -> bool,
) -> Result<Vec<SecretView>, ClientError> {
    use kanto_client::secrets::SecretsConnection;
    let mut kept = Vec::new();
    let mut after = None;
    loop {
        let list = connection.list_secrets(project.clone(), after).await?;
        kept.extend(list.items.into_iter().filter(|secret| keep(secret)));
        after = list.next_after;
        if after.is_none() {
            break;
        }
    }
    kept.sort_by(|a, b| a.definition.name.cmp(&b.definition.name));
    Ok(kept)
}

impl gpui::EventEmitter<super::prompt_stack::OpenPrompt> for BotsPage {}

impl Render for BotsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        self.open_pending(window, cx);
        self.autosave(cx);
        if let Some(preview) = self.stack_preview(theme, cx) {
            return preview;
        }
        if self.detail_open(cx) && self.editor.is_some() {
            return self.detail(theme, window, cx);
        }
        let mut page = div().flex().flex_col().gap(px(32.));
        for (title, body) in self.sections(theme, cx) {
            page = page.child(compact_section(title, div(), body, theme));
        }
        page.into_any_element()
    }
}
