//! Retained MCP settings using the terminal's normal text editors and authenticated client.
use super::{
    request::{Action as PanelAction, Reply, Request},
    ResourceBlockers,
};
use crate::connection::Session;
use crate::tui::{editor::Editor, events::RequestOwner};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_client::{
    connection::ClientError, mcp_settings::McpSettingsConnection, secrets::SecretsConnection,
};
use kanto_contracts::{
    mcp_settings::*,
    secrets::{SecretConsumerKind, SecretOwner, SecretRef, SecretState, SecretView},
};

mod mount;
mod render;
#[cfg(test)]
mod tests;
pub(super) use render::draw;
#[cfg(test)]
pub(super) use tests::dump_scene;

#[derive(Default)]
pub(in crate::tui) struct Owner {
    pub(super) visible: bool,
    origin: Option<RequestOwner>,
    pending: Option<Pending>,
    loaded: bool,
    reread_before_change: bool,
    unconfirmed_configure: Option<ConfigureMcpServer>,
    page: Vec<McpServerView>,
    secrets: Vec<SecretView>,
    secret_projects: Vec<Option<String>>,
    catalog_failed: bool,
    rebind: Vec<McpEnvironmentRef>,
    reselect: Vec<(String, String)>,
    reselect_changed_secrets: bool,
    next_after: Option<String>,
    view: Option<McpServerView>,
    local: bool,
    form: bool,
    server: usize,
    fields: [Editor; 8],
    baseline: [String; 8],
    selected: usize,
    confirm: Option<Operation>,
    confirm_cancel: bool,
    status: String,
    read_error: &'static str,
}
type Pending = Request<Operation>;
type Action = PanelAction<Operation>;
#[derive(Clone)]
pub(in crate::tui) enum Operation {
    Load(Option<String>),
    Save(SaveMcpServer),
    Configure(ConfigureMcpServer),
    Discover(DiscoverMcpTools),
    Remove(McpRef),
}
pub(in crate::tui) struct Job {
    owner: RequestOwner,
    operation: Operation,
    projects: Vec<String>,
}
pub(in crate::tui) type Outcome = Reply<Data>;
pub(in crate::tui) enum Data {
    Page(McpPage, Option<SecretCatalog>),
    Server(McpServerView),
    Removed,
}
pub(in crate::tui) struct SecretCatalog {
    items: Vec<SecretView>,
    projects: Vec<Option<String>>,
}

const CATALOG_ERROR: &str = "Couldn't load secret names. F5 retries.";
const CONFIGURE_UNCONFIRMED: &str = "Couldn't confirm the server change.";

impl Operation {
    fn read(&self) -> bool {
        matches!(self, Self::Load(_))
    }

    fn failure(&self) -> &'static str {
        match self {
            Self::Load(_) => "Couldn't load servers. F5 retries.",
            Self::Save(_) => "Couldn't save.",
            Self::Configure(_) => "Couldn't change the server.",
            Self::Remove(_) => "Couldn't remove the server.",
            Self::Discover(_) => "Couldn't find tools.",
        }
    }
}
impl Job {
    async fn read_or_change(&self) -> Result<Data, ClientError> {
        let connection = self.owner.session.connection();
        match self.operation.clone() {
            Operation::Load(after) => {
                let page = connection.list_mcp_settings(after).await?;
                let mut catalog = self.load_catalog(&page).await;
                if catalog.as_ref().is_err_and(|error| !super::refused(error)) {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    catalog = self.load_catalog(&page).await;
                }
                Ok(Data::Page(page, catalog.ok()))
            }
            Operation::Save(request) => connection
                .save_mcp_settings(request)
                .await
                .map(Data::Server),
            Operation::Configure(request) => connection
                .configure_mcp_settings(request)
                .await
                .map(Data::Server),
            Operation::Discover(request) => connection
                .discover_mcp_settings(request)
                .await
                .map(Data::Server),
            Operation::Remove(reference) => connection
                .remove_mcp_settings(reference)
                .await
                .map(|()| Data::Removed),
        }
    }
    async fn load_catalog(&self, page: &McpPage) -> Result<SecretCatalog, ClientError> {
        let connection = self.owner.session.connection();
        let mut projects = vec![None];
        projects.extend(
            self.owner
                .session
                .context()
                .project_directory_id
                .clone()
                .map(Some),
        );
        for project in &self.projects {
            let scope = Some(project.clone());
            if !projects.contains(&scope) {
                projects.push(scope);
            }
        }
        for server in &page.items {
            if let McpTransport::Stdio { project_id, .. } = &server.definition.transport {
                let project = Some(project_id.clone());
                if !project_id.is_empty() && !projects.contains(&project) {
                    projects.push(project);
                }
            }
        }
        let mut items = Vec::new();
        for project in &projects {
            let mut next = None;
            loop {
                let list = connection.list_secrets(project.clone(), next).await?;
                items.extend(list.items);
                next = list.next_after;
                if next.is_none() {
                    break;
                }
            }
        }
        Ok(SecretCatalog { items, projects })
    }

    async fn execute(self) -> Outcome {
        let mut result = self.read_or_change().await;
        if matches!(self.operation, Operation::Load(_))
            && result.as_ref().is_err_and(|error| !super::refused(error))
        {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            result = self.read_or_change().await;
        }
        Outcome {
            owner: self.owner,
            result,
        }
    }
}
impl Owner {
    pub(super) fn search_on_slash(&self) -> bool {
        !self.form || (self.selected == 0 && self.view.is_some() && self.confirm.is_none())
    }

    pub(super) fn find(&mut self, query: &str) {
        if query.is_empty() || self.confirm.is_some() || self.pending.is_some() {
            return;
        }
        if self.form {
            if let Some(index) = self.form_fields().iter().copied().find(|&i| {
                render::field_label(i, self.local)
                    .to_lowercase()
                    .contains(query)
            }) {
                self.selected = index;
                self.status.clear();
            }
        } else if let Some(index) = self
            .page
            .iter()
            .position(|server| server.definition.label.to_lowercase().contains(query))
        {
            self.server = index;
        }
    }

    pub(super) fn shows_saved(&self) -> bool {
        self.loaded
            && (!self.form || self.view.is_some())
            && self.confirm.is_none()
            && self.status.is_empty()
            && self.read_error.is_empty()
            && !self.blockers().pending_effect
    }

    pub(super) fn chrome(&self) -> (usize, usize) {
        if self.form {
            (
                self.form_fields().len(),
                self.fields
                    .iter()
                    .zip(&self.baseline)
                    .enumerate()
                    .filter(|(i, (field, base))| {
                        field.text() != *base
                            || (*i == self.secret_field() && !self.rebind.is_empty())
                    })
                    .count(),
            )
        } else {
            (self.page.len(), 0)
        }
    }
    fn form_fields(&self) -> &'static [usize] {
        if self.local {
            &[0, 1, 2, 3, 4, 5, 7]
        } else {
            &[0, 1, 2, 6, 7]
        }
    }

    fn secret_name(&self, reference: &SecretRef) -> &str {
        self.secrets
            .iter()
            .find(|secret| secret.reference.id == reference.id)
            .map_or("Saved secret", |secret| secret.definition.name.as_str())
    }

    fn eligible(&self, secret: &SecretView, slot: &str) -> bool {
        let id = self
            .view
            .as_ref()
            .map_or(self.fields[0].text(), |view| view.reference.id.as_str());
        secret.state == SecretState::Configured
            && secret.definition.consumers.iter().any(|consumer| {
                consumer.kind == SecretConsumerKind::McpEnvironment
                    && consumer.id == id
                    && consumer.slot == slot
            })
    }

    fn owner_matches(owner: &SecretOwner, project: Option<&str>) -> bool {
        match owner {
            SecretOwner::You => project.is_none(),
            SecretOwner::Project { id } => project == Some(id.as_str()),
            SecretOwner::Bot { .. } | SecretOwner::Space { .. } => false,
        }
    }

    fn named_secret(&self, name: &str, project: &str, slot: &str) -> Option<SecretRef> {
        let in_place = |place: Option<&str>| {
            let mut matches = self.secrets.iter().filter(|secret| {
                self.eligible(secret, slot)
                    && secret.definition.name == name
                    && Self::owner_matches(&secret.definition.owner, place)
            });
            let secret = matches.next()?;
            matches.next().is_none().then(|| secret.reference.clone())
        };
        (!project.is_empty())
            .then(|| in_place(Some(project)))
            .flatten()
            .or_else(|| in_place(None))
    }

    fn current_secret(&self, saved: &SecretRef, project: &str, slot: &str) -> Option<&SecretRef> {
        self.secrets
            .iter()
            .find(|secret| {
                secret.reference.id == saved.id
                    && (secret.definition.owner == SecretOwner::You
                        || Self::owner_matches(&secret.definition.owner, Some(project)))
                    && self.eligible(secret, slot)
            })
            .map(|secret| &secret.reference)
    }

    fn saved_bindings(&self) -> impl Iterator<Item = (&str, &SecretRef)> {
        let (environment, bearer) = match self.view.as_ref().map(|v| &v.definition.transport) {
            Some(McpTransport::Stdio { environment, .. }) => (environment.as_slice(), None),
            Some(McpTransport::StreamableHttp { bearer, .. }) => (&[][..], bearer.as_ref()),
            None => (&[][..], None),
        };
        environment
            .iter()
            .map(|slot| (slot.name.as_str(), &slot.secret))
            .chain(bearer.map(|secret| ("BEARER_TOKEN", secret)))
    }

    fn secret_field(&self) -> usize {
        if self.local {
            4
        } else {
            6
        }
    }

    fn draft_secret_names(&self) -> Option<Vec<(String, String, bool)>> {
        if !self.local {
            let bearer = self.fields[6].text();
            return Some(if bearer.is_empty() {
                Vec::new()
            } else {
                vec![(
                    "BEARER_TOKEN".into(),
                    bearer.into(),
                    bearer == self.baseline[6],
                )]
            });
        }
        let baseline = shlex::split(&self.baseline[4])?;
        shlex::split(self.fields[4].text())?
            .into_iter()
            .map(|entry| {
                let (slot, name) = entry.split_once('=')?;
                Some((slot.to_owned(), name.to_owned(), baseline.contains(&entry)))
            })
            .collect()
    }

    fn catalog_has_project(&self, project: &str) -> bool {
        let scope = (!project.is_empty()).then_some(project);
        self.secret_projects
            .iter()
            .any(|loaded| loaded.as_deref() == scope)
    }

    fn replace_catalog(&mut self, catalog: SecretCatalog) {
        let project = self.fields[5].text();
        let mut previous = Vec::new();
        if self.form && self.dirty() {
            match self.draft_secret_names() {
                Some(names) if self.catalog_has_project(project) => {
                    for (slot, name, unchanged) in names {
                        if !unchanged {
                            if let Some(reference) = self.named_secret(&name, project, &slot) {
                                previous.push((slot, name, reference));
                            }
                        }
                    }
                }
                // An unfinished entry can hide changed bindings elsewhere in the field.
                None => self.reselect_changed_secrets = true,
                Some(_) => {}
            }
        }
        self.secrets = catalog.items;
        self.secret_projects = catalog.projects;
        for (slot, name, reference) in previous {
            if self.named_secret(&name, project, &slot).as_ref() != Some(&reference)
                && !self.needs_reselection(&slot, &name)
            {
                self.reselect.push((slot, name));
            }
        }
    }

    fn needs_reselection(&self, slot: &str, name: &str) -> bool {
        self.reselect_changed_secrets
            || self
                .reselect
                .iter()
                .any(|entry| entry.0 == slot && entry.1 == name)
    }

    fn replacement_secret(
        &self,
        saved: &SecretRef,
        name: &str,
        project: &str,
        slot: &str,
    ) -> Option<SecretRef> {
        self.current_secret(saved, project, slot)
            .cloned()
            .or_else(|| self.named_secret(name, project, slot))
    }

    fn reselect_secrets(&mut self) -> Option<Action> {
        let project = self.fields[5].text();
        if self.fields[self.secret_field()].is_empty() {
            return None;
        }
        if self.catalog_failed || !self.catalog_has_project(project) {
            self.status = "Press F7 again after secret names load.".into();
            return Some(Action::Request(Operation::Load(None)));
        }
        let Some(names) = self.draft_secret_names() else {
            self.status = "Check the secret names.".into();
            return None;
        };
        let mut rebind = Vec::new();
        let mut reselect = std::mem::take(&mut self.reselect);
        let reselect_changed = std::mem::take(&mut self.reselect_changed_secrets);
        let mut changed = false;
        for (slot, name, unchanged) in names {
            if unchanged {
                if let Some((_, saved)) = self.saved_bindings().find(|(key, _)| *key == slot) {
                    if let Some(secret) = self.replacement_secret(saved, &name, project, &slot) {
                        if secret != *saved {
                            rebind.push(McpEnvironmentRef { name: slot, secret });
                        }
                    }
                }
            } else if self.named_secret(&name, project, &slot).is_some() {
                let before = reselect.len();
                reselect.retain(|entry| entry.0 != slot || entry.1 != name);
                changed |= reselect_changed || reselect.len() != before;
            } else if reselect_changed {
                let entry = (slot, name);
                if !reselect.contains(&entry) {
                    reselect.push(entry);
                }
            }
        }
        self.reselect = reselect;
        self.rebind = rebind;
        if changed || !self.rebind.is_empty() {
            self.status = "Ctrl+S saves the selected secrets.".into();
        }
        None
    }

    fn selected_secret(
        &self,
        name: &str,
        project: &str,
        slot: &str,
        unchanged: bool,
    ) -> Option<SecretRef> {
        if unchanged {
            if let Some((_, saved)) = self.saved_bindings().find(|(name, _)| *name == slot) {
                if let Some(choice) = self.rebind.iter().find(|binding| binding.name == slot) {
                    // A later refresh cannot silently replace a choice made by the owner.
                    return (self.replacement_secret(saved, name, project, slot).as_ref()
                        == Some(&choice.secret))
                    .then(|| choice.secret.clone());
                }
                let in_scope = self.secrets.iter().any(|secret| {
                    secret.reference.id == saved.id
                        && (secret.definition.owner == SecretOwner::You
                            || Self::owner_matches(&secret.definition.owner, Some(project)))
                });
                return (self.baseline[5] == project || in_scope).then(|| saved.clone());
            }
        }
        if self.needs_reselection(slot, name) {
            return None;
        }
        self.named_secret(name, project, slot)
    }

    fn environment(&self, text: &str, project: &str) -> Option<Vec<McpEnvironmentRef>> {
        let baseline = shlex::split(&self.baseline[4])?;
        shlex::split(text)?
            .into_iter()
            .map(|entry| {
                let (slot, name) = entry.split_once('=')?;
                Some(McpEnvironmentRef {
                    name: slot.to_owned(),
                    secret: self.selected_secret(name, project, slot, baseline.contains(&entry))?,
                })
            })
            .collect()
    }

    #[cfg(test)]
    fn raw(&self) -> [String; 8] {
        std::array::from_fn(|i| self.fields[i].text().to_owned())
    }
    fn dirty(&self) -> bool {
        self.definition_dirty() || self.fields[7].text() != self.baseline[7]
    }
    fn definition_dirty(&self) -> bool {
        !self.rebind.is_empty()
            || self.fields[..7]
                .iter()
                .zip(&self.baseline[..7])
                .any(|(field, baseline)| field.text() != baseline)
    }
    pub(in crate::tui) fn blockers(&self) -> ResourceBlockers {
        ResourceBlockers {
            dirty: self.dirty(),
            live: false,
            // A read only fills the form, so an expired one must not block navigation or close.
            pending_effect: self
                .pending
                .as_ref()
                .is_some_and(|pending| !pending.operation.read()),
        }
    }
    fn install(&mut self, view: Option<McpServerView>, local: bool) {
        self.local = local;
        self.form = true;
        let mut values = [
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ];
        if let Some(view) = &view {
            values[0] = view.definition.id.clone();
            values[1] = view.definition.label.clone();
            values[7] = words(view.allowed_tools.iter().map(String::as_str));
            match &view.definition.transport {
                McpTransport::Stdio {
                    executable,
                    arguments,
                    environment,
                    project_id,
                } => {
                    self.local = true;
                    values[2] = executable.clone();
                    values[3] = words(arguments.iter().map(String::as_str));
                    values[4] =
                        words(environment.iter().map(|slot| {
                            format!("{}={}", slot.name, self.secret_name(&slot.secret))
                        }));
                    values[5] = project_id.clone();
                }
                McpTransport::StreamableHttp { endpoint, bearer } => {
                    self.local = false;
                    values[2] = endpoint.clone();
                    values[6] = bearer
                        .as_ref()
                        .map(|secret| self.secret_name(secret).to_owned())
                        .unwrap_or_default();
                }
            }
        }
        for (editor, value) in self.fields.iter_mut().zip(&values) {
            editor.set_exact(value);
        }
        self.baseline = values;
        self.rebind.clear();
        self.reselect.clear();
        self.reselect_changed_secrets = false;
        if let Some(index) = view.as_ref().and_then(|view| {
            self.page
                .iter()
                .position(|server| server.reference.id == view.reference.id)
        }) {
            self.server = index;
        }
        self.view = view;
        self.selected = 0;
        self.confirm = None;
        self.status.clear();
    }
    fn save(&self) -> Result<SaveMcpServer, String> {
        let fields = self.fields.each_ref().map(Editor::text);
        let transport = if self.local {
            McpTransport::Stdio {
                executable: fields[2].to_owned(),
                arguments: shlex::split(fields[3]).ok_or("Check the arguments.")?,
                environment: self
                    .environment(fields[4], fields[5])
                    .ok_or("Check the secret names.")?,
                project_id: fields[5].to_owned(),
            }
        } else {
            McpTransport::StreamableHttp {
                endpoint: fields[2].to_owned(),
                bearer: if fields[6].is_empty() {
                    None
                } else {
                    Some(
                        self.selected_secret(
                            fields[6],
                            "",
                            "BEARER_TOKEN",
                            fields[6] == self.baseline[6],
                        )
                        .ok_or("Check the sign-in details.")?,
                    )
                },
            }
        };
        Ok(SaveMcpServer {
            expected_revision: self.view.as_ref().map(|v| v.reference.revision),
            definition: McpDefinition {
                id: self
                    .view
                    .as_ref()
                    .map_or_else(|| fields[0].to_owned(), |view| view.reference.id.clone()),
                label: fields[1].to_owned(),
                transport,
            },
        })
    }
    fn begin(&mut self, owner: RequestOwner, operation: Operation) -> Result<Job, ClientError> {
        if self.pending.is_some()
            || (self.reread_before_change && !operation.read())
            || self.origin.as_ref().is_some_and(|origin| {
                origin.session.context() != owner.session.context()
                    || origin
                        .session
                        .reply(Ok(()))
                        .into_current(&owner.session)
                        .is_err()
            })
        {
            return Err(ClientError::StaleContext);
        }
        self.origin.get_or_insert_with(|| owner.clone());
        self.pending = Some(Pending {
            owner: owner.clone(),
            operation: operation.clone(),
        });
        if !operation.read() {
            self.unconfirmed_configure = None;
            self.status.clear();
        }
        let project = self.fields[5].text();
        let projects = (self.form && self.local && !project.is_empty())
            .then(|| project.to_owned())
            .into_iter()
            .collect();
        Ok(Job {
            owner,
            operation,
            projects,
        })
    }
    /// A read is valid only for the navigation that issued it. Once that navigation is gone, its reply is
    /// refused by the registry, so clear the read here or the form stays blocked. Effects are kept.
    pub(in crate::tui) fn invalidate_read(&mut self, session: &Session, selection: u64) {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.operation.read() && pending.expired(session, selection));
        if expired {
            self.pending = None;
        }
    }
    fn accept(&mut self, outcome: Outcome) -> bool {
        let Some(pending) = self.pending.take_if(|p| p.matches(&outcome.owner)) else {
            return false;
        };
        match outcome.result {
            Ok(Data::Page(page, catalog)) => {
                let dirty = self.dirty();
                self.catalog_failed = catalog.is_none();
                self.read_error = if self.catalog_failed {
                    CATALOG_ERROR
                } else {
                    ""
                };
                if let Some(catalog) = catalog {
                    self.replace_catalog(catalog);
                }
                self.loaded = true;
                if matches!(pending.operation, Operation::Load(None)) {
                    self.reread_before_change = false;
                }
                let confirmed_configure = self.unconfirmed_configure.as_ref().and_then(|change| {
                    page.items
                        .iter()
                        .find(|view| {
                            view.reference.id == change.reference.id
                                && view.reference.revision > change.reference.revision
                                && view.enabled == change.enabled
                                && view.allowed_tools == change.allowed_tools
                        })
                        .cloned()
                });
                if confirmed_configure.is_some() {
                    self.unconfirmed_configure = None;
                    if self.status == CONFIGURE_UNCONFIRMED {
                        self.status.clear();
                    }
                }
                self.page = page.items;
                self.next_after = page.next_after;
                self.server = self.server.min(self.page.len().saturating_sub(1));
                if self.form && !dirty && self.view.is_some() {
                    let selected = self.selected;
                    // Restoring the form must not erase outstanding feedback.
                    let status = std::mem::take(&mut self.status);
                    self.restore_form();
                    if !status.is_empty() {
                        self.status = if self.status.is_empty() {
                            status
                        } else {
                            format!("{status} {}", self.status)
                        };
                    }
                    if self.form_fields().contains(&selected) {
                        self.selected = selected;
                    }
                } else if let Some(view) = confirmed_configure.filter(|view| {
                    self.form
                        && !self.definition_dirty()
                        && self
                            .view
                            .as_ref()
                            .is_some_and(|old| old.reference.id == view.reference.id)
                }) {
                    self.install_changed_server(view);
                }
            }
            Ok(Data::Server(view)) => {
                if let Some(saved) = self
                    .page
                    .iter_mut()
                    .find(|v| v.reference.id == view.reference.id)
                {
                    *saved = view.clone();
                } else {
                    self.page.push(view.clone());
                }
                self.install_changed_server(view);
            }
            Ok(Data::Removed) => {
                if let Some(view) = &self.view {
                    self.page.retain(|v| v.reference.id != view.reference.id);
                }
                self.install(None, true);
                self.form = false;
                self.server = self.server.min(self.page.len().saturating_sub(1));
                self.status.clear();
            }
            Err(error) if !pending.operation.read() => {
                self.status = pending.operation.failure().into();
                if !super::refused(&error) {
                    if let Operation::Configure(change) = pending.operation {
                        self.unconfirmed_configure = Some(change);
                        self.status = CONFIGURE_UNCONFIRMED.into();
                    }
                    self.reread_before_change = true;
                    return true;
                }
            }
            Err(_) => self.read_error = pending.operation.failure(),
        }
        false
    }
    fn install_changed_server(&mut self, view: McpServerView) {
        let keep_grants = self.fields[7].text() != self.baseline[7]
            && shlex::split(self.fields[7].text()).as_ref() != Some(&view.allowed_tools);
        let grants = keep_grants.then(|| std::mem::take(&mut self.fields[7]));
        self.install(Some(view), self.local);
        if let Some(grants) = grants {
            self.fields[7] = grants;
            self.selected = 7;
        }
    }

    fn restore_form(&mut self) {
        if let Some(old) = &self.view {
            let view = self
                .page
                .iter()
                .find(|v| v.reference.id == old.reference.id);
            if let Some(view) = view.cloned() {
                self.install(Some(view), self.local);
            } else {
                self.install(None, self.local);
                self.form = false;
                self.status = "Server isn't on this page.".into();
            }
        } else {
            self.install(None, self.local);
        }
    }

    fn save_action(&mut self) -> Option<Action> {
        if self.view.is_none() || self.definition_dirty() {
            let project = self.fields[5].text();
            let Some(names) = self.draft_secret_names() else {
                self.status = "Check the secret names.".into();
                return None;
            };
            let needs_catalog = !self.rebind.is_empty()
                || names
                    .iter()
                    .any(|(_, _, unchanged)| !*unchanged || self.baseline[5] != project);
            if needs_catalog && (self.catalog_failed || !self.catalog_has_project(project)) {
                self.status = "Press Ctrl+S again after secret names load.".into();
                return Some(Action::Request(Operation::Load(None)));
            }
            if names.iter().any(|(slot, name, unchanged)| {
                if *unchanged {
                    self.selected_secret(name, project, slot, true).is_none()
                } else {
                    self.needs_reselection(slot, name)
                }
            }) {
                self.selected = self.secret_field();
                self.status = "Check secret names. F7 selects current secrets.".into();
                return None;
            }
            match self.save() {
                Ok(request) => {
                    if self
                        .view
                        .as_ref()
                        .is_none_or(|view| request.definition != view.definition)
                    {
                        return Some(Action::Request(Operation::Save(request)));
                    }
                    for (field, baseline) in self.fields[..7].iter_mut().zip(&self.baseline[..7]) {
                        if field.text() != baseline {
                            field.set_exact(baseline);
                        }
                    }
                    self.rebind.clear();
                }
                Err(error) => {
                    self.status = error;
                    return None;
                }
            }
        }
        self.save_grants()
    }

    fn save_grants(&mut self) -> Option<Action> {
        let view = self.view.as_ref()?;
        let Some(allowed_tools) = shlex::split(self.fields[7].text()) else {
            self.status = "Check the tool names.".into();
            return None;
        };
        if allowed_tools == view.allowed_tools {
            self.fields[7].set_exact(&self.baseline[7]);
            self.status = "No changes to save.".into();
            return None;
        }
        self.confirm = Some(Operation::Configure(ConfigureMcpServer {
            expected_discovery: Some(view.discovery),
            reference: view.reference.clone(),
            policy_revision: view.policy_revision,
            enabled: view.enabled,
            allowed_tools,
        }));
        self.confirm_cancel = false;
        self.status.clear();
        None
    }

    fn input(&mut self, event: &Event) -> Option<Action> {
        if let Event::Key(key) = event {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            if ctrl && key.code == KeyCode::Char('q') {
                return Some(Action::Quit);
            }
            if let Some(operation) = self.confirm.take() {
                match key.code {
                    KeyCode::Enter | KeyCode::Char('y') if key.modifiers.is_empty() => {
                        if !self.confirm_cancel {
                            return Some(Action::Request(operation));
                        }
                        self.status.clear();
                    }
                    KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                        self.confirm_cancel = !self.confirm_cancel;
                        self.confirm = Some(operation);
                    }
                    KeyCode::Esc | KeyCode::Char('n') => self.status.clear(),
                    _ => self.confirm = Some(operation),
                }
                return None;
            }
            if key.code == KeyCode::Esc {
                if self.form && !self.dirty() && self.pending.is_none() {
                    self.form = false;
                    self.status.clear();
                    return None;
                }
                self.visible = false;
                return Some(Action::Closed);
            }
            if self.pending.is_some() {
                return None;
            }
            if key.code == KeyCode::F(5) {
                return Some(Action::Request(Operation::Load(None)));
            }
            if key.code == KeyCode::F(6) && !self.dirty() {
                return self
                    .next_after
                    .clone()
                    .map(|after| Action::Request(Operation::Load(Some(after))));
            }
            if !self.form {
                match key.code {
                    KeyCode::Up => self.server = self.server.saturating_sub(1),
                    KeyCode::Down => {
                        self.server = (self.server + 1).min(self.page.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        if let Some(view) = self.page.get(self.server).cloned() {
                            self.install(Some(view), true);
                        }
                    }
                    KeyCode::Char('n' | 'h') if ctrl => {
                        self.install(None, key.code == KeyCode::Char('n'))
                    }
                    KeyCode::Char('r') if key.modifiers.is_empty() => self.install(None, false),
                    _ => {}
                }
                return None;
            }
            if matches!(
                key.code,
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down
            ) {
                self.status.clear();
            }
            if key.code == KeyCode::F(7)
                && key.modifiers.is_empty()
                && self.selected == self.secret_field()
            {
                return self.reselect_secrets();
            }
            if ctrl {
                match key.code {
                    KeyCode::Char('s') => return self.save_action(),
                    KeyCode::Char('d') => self.restore_form(),
                    KeyCode::Char('n' | 'h') if !self.dirty() => {
                        self.install(None, key.code == KeyCode::Char('n'))
                    }
                    KeyCode::Up | KeyCode::Down if !self.dirty() && !self.page.is_empty() => {
                        let index = self
                            .view
                            .as_ref()
                            .and_then(|v| {
                                self.page
                                    .iter()
                                    .position(|row| row.reference.id == v.reference.id)
                            })
                            .unwrap_or(0);
                        let index = if key.code == KeyCode::Up {
                            index.saturating_sub(1)
                        } else {
                            (index + 1).min(self.page.len() - 1)
                        };
                        self.install(Some(self.page[index].clone()), self.local);
                    }
                    KeyCode::Char('e' | 'g' | 'l' | 'r') => {
                        if self.definition_dirty()
                            || (self.dirty() && key.code == KeyCode::Char('r'))
                        {
                            self.status = "Save or discard edits first.".into();
                            return None;
                        }
                        let view = self.view.as_ref()?;
                        if key.code == KeyCode::Char('e')
                            && !view.enabled
                            && self.fields[7].text() != self.baseline[7]
                        {
                            self.selected = 7;
                            self.status = "Save allowed tools with Ctrl+G before enabling.".into();
                            return None;
                        }
                        let operation = match key.code {
                            KeyCode::Char('g') => return self.save_grants(),
                            KeyCode::Char('e') => Operation::Configure(ConfigureMcpServer {
                                reference: view.reference.clone(),
                                policy_revision: view.policy_revision,
                                enabled: !view.enabled,
                                allowed_tools: view.allowed_tools.clone(),
                                expected_discovery: Some(view.discovery),
                            }),
                            KeyCode::Char('l') => Operation::Discover(DiscoverMcpTools {
                                reference: view.reference.clone(),
                                operation_id: format!(
                                    "mcp-{}-{}",
                                    std::process::id(),
                                    std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_nanos()
                                ),
                            }),
                            _ => Operation::Remove(view.reference.clone()),
                        };
                        self.confirm = Some(operation);
                        self.confirm_cancel = false;
                        self.status.clear();
                    }
                    _ => {}
                }
                if matches!(
                    key.code,
                    KeyCode::Char('s' | 'd' | 'n' | 'h' | 'e' | 'g' | 'l' | 'r')
                        | KeyCode::Up
                        | KeyCode::Down
                ) {
                    return None;
                }
            }
            if matches!(
                key.code,
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down
            ) {
                let fields = self.form_fields();
                let index = fields
                    .iter()
                    .position(|&field| field == self.selected)
                    .unwrap_or(0);
                let step = if matches!(key.code, KeyCode::Tab | KeyCode::Down) {
                    1
                } else {
                    fields.len() - 1
                };
                self.selected = fields[(index + step) % fields.len()];
                return None;
            }
        }
        if !self.form
            || self.pending.is_some()
            || self.confirm.is_some()
            || (self.selected == 0 && self.view.is_some())
        {
            return None;
        }
        let editor = &mut self.fields[self.selected];
        match event {
            Event::Paste(text) if editor.text().len() + text.len() <= 64 * 1024 => {
                editor.insert(text)
            }
            Event::Key(key) => super::input::edit_key(editor, key, 64 * 1024),
            _ => {}
        }
        None
    }
}

fn words(values: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    values
        .into_iter()
        .map(|word| {
            shlex::try_quote(word.as_ref())
                .map(|word| word.into_owned())
                .unwrap_or_else(|_| word.as_ref().to_owned())
        })
        .collect::<Vec<_>>()
        .join(" ")
}
