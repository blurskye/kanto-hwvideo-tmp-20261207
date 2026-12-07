//! Installed extensions and MCP servers, with installation, grants and discovery in dialogs.

use super::layout::{
    add_row, card, change_failure, compact_row, compact_section, input_box, labelled, link_row,
    note, on_off, outline_button, primary_button_off, row_icon, run, switch, tall_box,
};
use super::modal::render as modal;
use crate::composer::input::TextInput;
use crate::icons::{SET_CONNECTORS, SET_EXTENSIONS};
use crate::session::Session;
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, ClickEvent, Context, Div, Entity, Render, SharedString, Task, Window};
use kanto_client::connection::ClientError;
use kanto_client::extension_settings::ExtensionSettingsConnection;
use kanto_client::mcp_settings::McpSettingsConnection;
use kanto_contracts::extension_settings::{
    ConfigureExtension, ExtensionBundle, ExtensionRef, ExtensionVersionPage, ExtensionView,
    InstallExtension, RollbackExtension,
};
use kanto_contracts::mcp_settings::{
    ConfigureMcpServer, DiscoverMcpTools, DiscoveryState, McpDefinition, McpRef, McpServerView,
    McpTransport, SaveMcpServer,
};
use kanto_frontend_shared::presentation::extensions::extension_kind_label;
use kanto_frontend_shared::presentation::mcp::discovery_label;
use std::{collections::HashMap, future::Future};

const EMBEDDED_EXTENSION_VERSIONS: usize = 32;

/// Which list owns the selected ID.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Extension,
    Server,
}

#[derive(PartialEq, Eq)]
enum Confirmation {
    Uninstall(ExtensionRef),
    Restore(ExtensionRef, i64),
    Remove(McpRef),
    Discover(McpRef),
}

#[derive(Clone, Copy)]
enum LoadState {
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Copy)]
enum AddDialog {
    Choose,
    Instructions,
    Bundle,
    Server,
}

struct InstallInputs {
    name: Entity<TextInput>,
    version: Entity<TextInput>,
    text: Entity<TextInput>,
    address: Entity<TextInput>,
    arguments: Entity<TextInput>,
    project: Entity<TextInput>,
}

/// The extensions and MCP settings page.
pub struct ExtensionsMcpPage {
    session: Session,
    extensions: Vec<ExtensionView>,
    servers: Vec<McpServerView>,
    confirming: Option<Confirmation>,
    selected: Option<(Kind, String)>,
    older_versions: Option<ExtensionVersionPage>,
    discoveries: HashMap<String, DiscoverMcpTools>,
    adding: Option<AddDialog>,
    inputs: InstallInputs,
    local: bool,
    busy: bool,
    original_server: Option<McpServerView>,
    new_id: u64,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    extensions_state: LoadState,
    servers_state: LoadState,
    _extensions_read: Option<Task<()>>,
    _servers_read: Option<Task<()>>,
    message: Option<String>,
}

impl ExtensionsMcpPage {
    /// Reads the page's daemon data again. The settings window calls this each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        Self {
            session,
            extensions: Vec::new(),
            servers: Vec::new(),
            confirming: None,
            selected: None,
            older_versions: None,
            discoveries: HashMap::new(),
            adding: None,
            inputs: InstallInputs {
                name: cx.new(|cx| TextInput::new(cx, "Name", false, false).faint_placeholder()),
                version: cx.new(|cx| TextInput::new(cx, "1", false, false).faint_placeholder()),
                text: cx.new(|cx| TextInput::new(cx, "", true, false).faint_placeholder()),
                address: cx.new(|cx| {
                    TextInput::new(cx, "https://example.com/mcp", false, false).faint_placeholder()
                }),
                arguments: cx.new(|cx| {
                    TextInput::new(cx, r#"["--flag", "value"]"#, true, false).faint_placeholder()
                }),
                project: cx.new(|cx| {
                    TextInput::new(cx, "Project directory ID", false, false).faint_placeholder()
                }),
            },
            local: false,
            busy: false,
            original_server: None,
            new_id: 0,
            focus: cx.focus_handle(),
            focus_pending: false,
            extensions_state: LoadState::Loading,
            servers_state: LoadState::Loading,
            _extensions_read: None,
            _servers_read: None,
            message: None,
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_extensions(cx);
        self.load_servers(cx);
    }

    fn load_extensions(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.extensions_state, LoadState::Ready) {
            self.extensions_state = LoadState::Loading;
        }
        let connection = self.session.connection.clone();
        let pending = crate::net::spawn(cx, async move {
            let mut extensions = Vec::new();
            let mut after = None;
            loop {
                let page = connection.list_extensions(after).await?;
                extensions.extend(page.items);
                after = page.next_after;
                if after.is_none() {
                    return Ok::<_, ClientError>(extensions);
                }
            }
        });
        self._extensions_read = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(extensions) => {
                        page.extensions = extensions;
                        page.extensions_state = LoadState::Ready;
                        page.close_missing_detail(Kind::Extension, cx);
                    }
                    Err(_) => page.extensions_state = LoadState::Failed,
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn load_servers(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.servers_state, LoadState::Ready) {
            self.servers_state = LoadState::Loading;
        }
        let connection = self.session.connection.clone();
        let pending = crate::net::spawn(cx, async move {
            let mut servers = Vec::new();
            let mut after = None;
            loop {
                let page = connection.list_mcp_settings(after).await?;
                servers.extend(page.items);
                after = page.next_after;
                if after.is_none() {
                    return Ok::<_, ClientError>(servers);
                }
            }
        });
        self._servers_read = Some(cx.spawn(async move |this, cx| {
            let result = pending.await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(servers) => {
                        page.servers = servers;
                        page.servers_state = LoadState::Ready;
                        page.close_missing_detail(Kind::Server, cx);
                    }
                    Err(_) => page.servers_state = LoadState::Failed,
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn close_missing_detail(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some((selected_kind, id)) = &self.selected else {
            return;
        };
        if *selected_kind == kind && !self.has_detail(kind, id) {
            self.clear_detail();
            self.message = None;
            cx.notify();
        }
    }

    fn has_detail(&self, kind: Kind, id: &str) -> bool {
        match kind {
            Kind::Extension => extension_by_id(&self.extensions, id).is_some(),
            Kind::Server => self.server(id).is_some(),
        }
    }

    fn select_detail(&mut self, kind: Kind, id: &str, cx: &mut Context<Self>) {
        if self.busy || !self.has_detail(kind, id) {
            return;
        }
        self.clear_detail();
        self.message = None;
        self.selected = Some((kind, id.to_owned()));
        self.focus_pending = true;
        cx.notify();
    }

    fn clear_detail(&mut self) {
        self.selected = None;
        self.older_versions = None;
        self.confirming = None;
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.clear_detail();
            self.adding = None;
            self.original_server = None;
            self.message = None;
            cx.notify();
        }
    }

    fn server(&self, id: &str) -> Option<&McpServerView> {
        self.servers.iter().find(|server| server.reference.id == id)
    }

    fn current_extension(&self, reference: &ExtensionRef) -> Option<&ExtensionView> {
        extension_by_id(&self.extensions, &reference.id).filter(|v| &v.reference == reference)
    }

    fn current_server(&self, reference: &McpRef) -> Option<&McpServerView> {
        self.server(&reference.id)
            .filter(|v| &v.reference == reference)
    }

    fn begin_change(&mut self, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        self.message = None;
        self.confirming = None;
        cx.notify();
        true
    }

    /// Runs one change, then reloads both lists. A failure keeps the lists and says what failed.
    fn perform<F>(&mut self, cx: &mut Context<Self>, action: &'static str, work: F)
    where
        F: Future<Output = Result<(), ClientError>> + Send + 'static,
    {
        if !self.begin_change(cx) {
            return;
        }
        let submitted = (self.input_texts(cx), self.local);
        run(
            cx,
            async move { work.await.map_err(change_failure) },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(()) => {
                        if page.adding.is_some() && (page.input_texts(cx), page.local) == submitted
                        {
                            page.close_dialog(cx);
                        }
                        page.reload(cx);
                    }
                    Err(error) => crate::toast::show(format!("Couldn't {action}: {error}"), cx),
                }
                cx.notify();
            },
        );
    }

    /// The second click must confirm the same action on the same revision.
    fn confirmed(&mut self, action: Confirmation, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        if self.confirming.as_ref() == Some(&action) {
            self.confirming = None;
            return true;
        }
        self.confirming = Some(action);
        self.message = None;
        cx.notify();
        false
    }

    fn input_texts(&self, cx: &gpui::App) -> Vec<String> {
        [
            &self.inputs.name,
            &self.inputs.version,
            &self.inputs.text,
            &self.inputs.address,
            &self.inputs.arguments,
            &self.inputs.project,
        ]
        .into_iter()
        .map(|input| input.read(cx).text().to_owned())
        .collect()
    }

    fn begin_add(&mut self, kind: AddDialog, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.adding = Some(kind);
        self.clear_detail();
        self.original_server = None;
        self.message = None;
        self.local = false;
        for input in [
            &self.inputs.name,
            &self.inputs.text,
            &self.inputs.address,
            &self.inputs.arguments,
            &self.inputs.project,
        ] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.inputs
            .version
            .update(cx, |input, cx| input.set_text("1", cx));
        self.focus_pending = true;
        cx.notify();
    }

    fn edit_server(&mut self, reference: &McpRef, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(server) = self.current_server(reference).cloned() else {
            return;
        };
        self.begin_add(AddDialog::Server, cx);
        self.inputs
            .name
            .update(cx, |input, cx| input.set_text(&server.definition.label, cx));
        match &server.definition.transport {
            McpTransport::StreamableHttp { endpoint, .. } => {
                self.inputs
                    .address
                    .update(cx, |input, cx| input.set_text(endpoint, cx));
            }
            McpTransport::Stdio {
                executable,
                arguments,
                project_id,
                ..
            } => {
                self.local = true;
                self.inputs
                    .address
                    .update(cx, |input, cx| input.set_text(executable, cx));
                let arguments = serde_json::to_string(arguments)
                    .expect("serializing a list of argument strings cannot fail");
                self.inputs
                    .arguments
                    .update(cx, |input, cx| input.set_text(&arguments, cx));
                self.inputs
                    .project
                    .update(cx, |input, cx| input.set_text(project_id, cx));
            }
        }
        self.original_server = Some(server);
        cx.notify();
    }

    fn next_id(&mut self) -> String {
        self.new_id += 1;
        format!(
            "desktop-{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros(),
            self.new_id
        )
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(kind) = self.adding else {
            return;
        };
        let connection = self.session.connection.clone();
        match kind {
            AddDialog::Choose => {}
            AddDialog::Instructions | AddDialog::Bundle => {
                let bundle = if matches!(kind, AddDialog::Bundle) {
                    match serde_json::from_str::<ExtensionBundle>(self.inputs.text.read(cx).text())
                    {
                        Ok(bundle) => bundle,
                        Err(_) => {
                            self.message =
                                Some("Paste a Kanto ExtensionBundle JSON object.".into());
                            cx.notify();
                            return;
                        }
                    }
                } else {
                    ExtensionBundle::Instructions {
                        id: self.next_id(),
                        name: self.inputs.name.read(cx).text().trim().to_owned(),
                        version: self.inputs.version.read(cx).text().trim().to_owned(),
                        text: self.inputs.text.read(cx).text().to_owned(),
                    }
                };
                self.perform(cx, "install the extension", async move {
                    connection
                        .install_extension(InstallExtension {
                            expected_revision: None,
                            bundle,
                        })
                        .await
                        .map(|_| ())
                });
            }
            AddDialog::Server => self.save_server(cx),
        }
    }

    fn read_server_definition(&self, id: String, cx: &gpui::App) -> Result<McpDefinition, String> {
        let original = self.original_server.as_ref().map(|v| &v.definition);
        let label = form_value(
            self.inputs.name.read(cx).text(),
            original.map(|d| d.label.as_str()),
        );
        let mut transport = match (self.local, original.map(|d| &d.transport)) {
            (true, Some(transport @ McpTransport::Stdio { .. }))
            | (false, Some(transport @ McpTransport::StreamableHttp { .. })) => transport.clone(),
            (true, _) => McpTransport::Stdio {
                executable: String::new(),
                arguments: Vec::new(),
                project_id: String::new(),
                environment: Vec::new(),
            },
            (false, _) => McpTransport::StreamableHttp {
                endpoint: String::new(),
                bearer: None,
            },
        };
        let address = self.inputs.address.read(cx).text();
        match &mut transport {
            McpTransport::Stdio {
                executable,
                arguments,
                project_id,
                ..
            } => {
                let input = self.inputs.arguments.read(cx).text().trim();
                *arguments = if input.is_empty() {
                    Vec::new()
                } else {
                    serde_json::from_str(input)
                        .map_err(|_| "Enter arguments as a JSON list of strings.".to_owned())?
                };
                *executable = form_value(address, Some(executable.as_str()));
                *project_id = form_value(
                    self.inputs.project.read(cx).text(),
                    Some(project_id.as_str()),
                );
            }
            McpTransport::StreamableHttp { endpoint, .. } => {
                *endpoint = form_value(address, Some(endpoint.as_str()));
            }
        }
        Ok(McpDefinition {
            id,
            label,
            transport,
        })
    }

    fn save_server(&mut self, cx: &mut Context<Self>) {
        let (id, expected_revision) = match &self.original_server {
            Some(server) => (server.reference.id.clone(), Some(server.reference.revision)),
            None => (self.next_id(), None),
        };
        let definition = match self.read_server_definition(id, cx) {
            Ok(definition) => definition,
            Err(error) => {
                self.message = Some(error);
                cx.notify();
                return;
            }
        };
        if self
            .original_server
            .as_ref()
            .is_some_and(|original| original.definition == definition)
        {
            self.close_dialog(cx);
            return;
        }
        if !self.begin_change(cx) {
            return;
        }
        let submitted = (self.input_texts(cx), self.local);
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .save_mcp_settings(SaveMcpServer {
                        expected_revision,
                        definition,
                    })
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(server) => {
                        if (page.input_texts(cx), page.local) == submitted {
                            page.close_dialog(cx);
                        } else {
                            page.original_server = Some(server);
                        }
                        page.load_servers(cx);
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't save the server: {error}"), cx);
                    }
                }
                cx.notify();
            },
        );
    }

    fn discover(&mut self, reference: &McpRef, cx: &mut Context<Self>) {
        if self.discoveries.contains_key(&reference.id)
            || !self
                .current_server(reference)
                .is_some_and(|server| server.enabled)
            || !self.confirmed(Confirmation::Discover(reference.clone()), cx)
            || !self.begin_change(cx)
        {
            return;
        }
        let request = DiscoverMcpTools {
            reference: reference.clone(),
            operation_id: self.next_id(),
        };
        self.discoveries
            .insert(reference.id.clone(), request.clone());
        let id = reference.id.clone();
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .discover_mcp_settings(request)
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(_) => {
                        page.discoveries.remove(&id);
                    }
                    Err(error) => {
                        crate::toast::show(
                            format!("Couldn't find the server's tools: {error}"),
                            cx,
                        );
                    }
                }
                page.load_servers(cx);
                cx.notify();
            },
        );
    }

    fn check_discovery(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(request) = self.discoveries.get(id).cloned() else {
            return;
        };
        if !self.begin_change(cx) {
            return;
        }
        let connection = self.session.connection.clone();
        let reference = request.reference;
        let expected = reference.clone();
        run(
            cx,
            async move {
                let view = connection
                    .inspect_mcp_discovery(request.operation_id)
                    .await
                    .map_err(change_failure)?;
                if view.as_ref().is_some_and(|view| view.reference != expected) {
                    return Err(change_failure(ClientError::InvalidResponse));
                }
                Ok(view.map(|view| view.state))
            },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(state) => {
                        if state != Some(DiscoveryState::Pending) {
                            page.discoveries.remove(&reference.id);
                        }
                        page.message = Some(match state {
                            Some(state) => format!("Finding tools: {}.", discovery_label(state)),
                            None => "No discovery found.".into(),
                        });
                    }
                    Err(_) => {
                        crate::toast::show("Couldn't check status.", cx);
                    }
                }
                page.load_servers(cx);
                cx.notify();
            },
        );
    }

    fn set_extension_enabled(
        &mut self,
        reference: &ExtensionRef,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(extension) = self.current_extension(reference).cloned() else {
            return;
        };
        let connection = self.session.connection.clone();
        self.perform(cx, "change the extension", async move {
            connection
                .configure_extension(ConfigureExtension {
                    reference: extension.reference,
                    policy_revision: extension.policy_revision,
                    enabled,
                    allowed_tools: extension.allowed_tools,
                    instructions_granted: extension.instructions_granted,
                })
                .await
                .map(|_| ())
        });
    }

    fn set_extension_tool(
        &mut self,
        reference: &ExtensionRef,
        tool: String,
        granted: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(extension) = self.current_extension(reference).cloned() else {
            return;
        };
        let allowed_tools = with_grant(&extension.allowed_tools, &tool, granted);
        let connection = self.session.connection.clone();
        self.perform(cx, "change the tool grants", async move {
            connection
                .configure_extension(ConfigureExtension {
                    reference: extension.reference,
                    policy_revision: extension.policy_revision,
                    enabled: extension.enabled,
                    allowed_tools,
                    instructions_granted: extension.instructions_granted,
                })
                .await
                .map(|_| ())
        });
    }

    fn set_extension_instructions(
        &mut self,
        reference: &ExtensionRef,
        granted: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(extension) = self.current_extension(reference).cloned() else {
            return;
        };
        let connection = self.session.connection.clone();
        self.perform(cx, "change the instruction grant", async move {
            connection
                .configure_extension(ConfigureExtension {
                    reference: extension.reference,
                    policy_revision: extension.policy_revision,
                    enabled: extension.enabled,
                    allowed_tools: extension.allowed_tools,
                    instructions_granted: granted,
                })
                .await
                .map(|_| ())
        });
    }

    fn uninstall_extension(&mut self, reference: &ExtensionRef, cx: &mut Context<Self>) {
        if self.current_extension(reference).is_none()
            || !self.confirmed(Confirmation::Uninstall(reference.clone()), cx)
        {
            return;
        }
        let reference = reference.clone();
        let connection = self.session.connection.clone();
        self.perform(cx, "uninstall the extension", async move {
            connection.uninstall_extension(reference).await
        });
    }

    fn restore_extension(
        &mut self,
        reference: &ExtensionRef,
        revision: i64,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.current_extension(reference).is_none() {
            return;
        }
        if !self.confirmed(Confirmation::Restore(reference.clone(), revision), cx) {
            self.message = Some(
                "Restore this install? It turns off and its tools need allowing again. Click Restore again to confirm."
                    .into(),
            );
            return;
        }
        let reference = reference.clone();
        let connection = self.session.connection.clone();
        self.perform(cx, "restore the extension", async move {
            connection
                .rollback_extension(RollbackExtension {
                    reference,
                    version_revision: revision,
                })
                .await
                .map(|_| ())
        });
    }

    fn load_older_versions(&mut self, reference: &ExtensionRef, cx: &mut Context<Self>) {
        let Some(extension) = self.current_extension(reference) else {
            return;
        };
        let history = self
            .older_versions
            .as_ref()
            .filter(|page| &page.reference == reference);
        let before = match history {
            Some(page) => page.next_before,
            None => extension.versions.last().copied(),
        };
        let Some(before) = before else {
            return;
        };
        if !self.begin_change(cx) {
            return;
        }
        let connection = self.session.connection.clone();
        let reference = reference.clone();
        let requested = reference.clone();
        run(
            cx,
            async move {
                connection
                    .extension_versions(requested, Some(before))
                    .await
                    .map_err(change_failure)
            },
            move |page, result, cx| {
                page.busy = false;
                let selected =
                    matches!(&page.selected, Some((Kind::Extension, id)) if id == &reference.id);
                if selected && page.current_extension(&reference).is_some() {
                    match result {
                        Ok(older) => match &mut page.older_versions {
                            Some(history) if history.reference == older.reference => {
                                history.revisions.extend(older.revisions);
                                history.next_before = older.next_before;
                            }
                            _ => page.older_versions = Some(older),
                        },
                        Err(error) => {
                            crate::toast::show(
                                format!("Couldn't load older versions: {error}"),
                                cx,
                            );
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    fn set_server_enabled(&mut self, reference: &McpRef, enabled: bool, cx: &mut Context<Self>) {
        let Some(server) = self.current_server(reference).cloned() else {
            return;
        };
        let connection = self.session.connection.clone();
        self.perform(cx, "change the MCP server", async move {
            connection
                .configure_mcp_settings(ConfigureMcpServer {
                    reference: server.reference,
                    policy_revision: server.policy_revision,
                    expected_discovery: None,
                    enabled,
                    allowed_tools: server.allowed_tools,
                })
                .await
                .map(|_| ())
        });
    }

    fn set_server_tool(
        &mut self,
        reference: &McpRef,
        tool: String,
        granted: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.current_server(reference).cloned() else {
            return;
        };
        let allowed_tools = with_grant(&server.allowed_tools, &tool, granted);
        let connection = self.session.connection.clone();
        self.perform(cx, "change the tool grants", async move {
            connection
                .configure_mcp_settings(ConfigureMcpServer {
                    reference: server.reference,
                    policy_revision: server.policy_revision,
                    expected_discovery: None,
                    enabled: server.enabled,
                    allowed_tools,
                })
                .await
                .map(|_| ())
        });
    }

    fn remove_server(&mut self, reference: &McpRef, cx: &mut Context<Self>) {
        if self.current_server(reference).is_none()
            || !self.confirmed(Confirmation::Remove(reference.clone()), cx)
        {
            return;
        }
        let reference = reference.clone();
        let connection = self.session.connection.clone();
        self.perform(cx, "remove the MCP server", async move {
            connection.remove_mcp_settings(reference).await
        });
    }
}

impl Render for ExtensionsMcpPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let page = div()
            .id("extensions-settings")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(px(28.))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && (this.selected.is_some() || this.adding.is_some())
                    && !this.busy
                {
                    this.close_dialog(cx);
                    cx.stop_propagation();
                }
            }));
        let mut page = page
            .child(self.extensions_section(cx, theme))
            .child(self.servers_section(cx, theme));
        if self.adding.is_some() {
            page = page.child(self.install_dialog(window, cx, theme));
        } else if let Some((kind, id)) = &self.selected {
            let detail = match kind {
                Kind::Extension => extension_by_id(&self.extensions, id)
                    .map(|entry| (entry.name.as_str(), self.extension_row(entry, cx, theme))),
                Kind::Server => self.server(id).map(|entry| {
                    (
                        entry.definition.label.as_str(),
                        self.server_row(entry, cx, theme),
                    )
                }),
            };
            if let Some((title, body)) = detail {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(body)
                    .when_some(self.message.clone(), |s, message| {
                        s.child(note(message, theme))
                    });
                page = page.child(modal(
                    title,
                    body,
                    outline_button("extensions-close", "Close", theme)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_dialog(cx))),
                    theme,
                    window,
                    cx,
                    Self::close_dialog,
                ));
            }
        } else if let Some(message) = &self.message {
            page = page.child(note(message.clone(), theme));
        }
        page
    }
}

impl ExtensionsMcpPage {
    fn install_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> gpui::AnyElement {
        let kind = self.adding.unwrap();
        let title = match kind {
            AddDialog::Choose => "Add extension",
            AddDialog::Instructions => "Add instruction bundle",
            AddDialog::Bundle => "Import extension",
            AddDialog::Server if self.original_server.is_some() => "Edit definition",
            AddDialog::Server => "Add server",
        };
        let mut body = div().flex().flex_col().gap(px(12.));
        match kind {
            AddDialog::Choose => {
                body = body
                    .child(
                        outline_button("extension-instructions", "Add instruction bundle", theme)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.begin_add(AddDialog::Instructions, cx)
                            })),
                    )
                    .child(
                        outline_button("extension-import", "Import extension", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.begin_add(AddDialog::Bundle, cx)
                            }),
                        ),
                    );
            }
            AddDialog::Instructions => {
                body = body
                    .child(note("Starts off", theme))
                    .child(note("Name", theme))
                    .child(input_box(self.inputs.name.clone(), theme))
                    .child(note("Version", theme))
                    .child(input_box(self.inputs.version.clone(), theme))
                    .child(note("Instructions", theme))
                    .child(tall_box(self.inputs.text.clone(), theme));
            }
            AddDialog::Bundle => {
                body = body
                    .child(note("ExtensionBundle JSON · Starts off", theme))
                    .child(tall_box(self.inputs.text.clone(), theme));
            }
            AddDialog::Server => {
                body = body
                    .child(note("Name", theme))
                    .child(input_box(self.inputs.name.clone(), theme))
                    .child(labelled(
                        "Local command",
                        switch("mcp-local", self.local, theme).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                if !this.busy {
                                    this.local = !this.local;
                                    cx.notify();
                                }
                            },
                        )),
                        theme,
                    ))
                    .child(note(if self.local { "Command" } else { "Address" }, theme))
                    .child(input_box(self.inputs.address.clone(), theme));
                if self.local {
                    body = body
                        .child(note("Arguments (JSON list)", theme))
                        .child(tall_box(self.inputs.arguments.clone(), theme))
                        .child(note("Project directory ID", theme))
                        .child(input_box(self.inputs.project.clone(), theme));
                }
                body = body.child(note(
                    if self.original_server.is_some() {
                        "Changes turn the server off and clear tool grants."
                    } else {
                        "Starts off. Enable it before finding tools. No tools are allowed yet."
                    },
                    theme,
                ));
            }
        }
        if let Some(message) = &self.message {
            body = body.child(note(message.clone(), theme));
        }
        let mut footer = div().flex().justify_end().gap(px(8.)).child(
            outline_button("install-cancel", "Cancel", theme)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_dialog(cx))),
        );
        if !matches!(kind, AddDialog::Choose) {
            footer = footer.child(
                super::layout::outline_action(
                    "install-save",
                    if matches!(kind, AddDialog::Server) {
                        "Save"
                    } else {
                        "Install"
                    },
                    self.busy,
                    theme,
                )
                .when(!self.busy, |button| {
                    button.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install(cx)))
                }),
            );
        }
        modal(title, body, footer, theme, window, cx, Self::close_dialog)
    }

    fn extensions_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let mut list = card(theme);
        match self.extensions_state {
            LoadState::Loading => list = list.child(crate::motion::loading("Loading", theme)),
            LoadState::Failed => {
                list = list.child(list_retry(
                    "Couldn't load extensions.",
                    "retry-extensions",
                    theme,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.load_extensions(cx)),
                ));
            }
            LoadState::Ready => {}
        }
        // Like the mock: a kit row per extension ("1 of 2 tools on · 1.0.0"), then Add extension.
        for extension in &self.extensions {
            let id = extension.reference.id.clone();
            let mut meta = if extension.kind
                == kanto_contracts::extension_settings::ExtensionKind::Instructions
            {
                "Instructions".to_owned()
            } else {
                format!(
                    "{} of {} tools on",
                    extension.allowed_tools.len(),
                    extension.available_tools.len()
                )
            };
            meta.push_str(&format!(" · {}", extension.version));
            if !extension.enabled {
                meta.push_str(" · Off");
            }
            list = list.child(
                link_row(
                    SharedString::from(format!("extension-open-{id}")),
                    row_icon(SET_EXTENSIONS, theme).into_any_element(),
                    extension.name.clone(),
                    meta,
                    None,
                    false,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_detail(Kind::Extension, &id, cx);
                })),
            );
        }
        list = list.child(add_row("extension-add", "Add extension", theme).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| this.begin_add(AddDialog::Choose, cx)),
        ));
        compact_section("Extensions", div(), list, theme)
    }

    fn extension_row(
        &self,
        extension: &ExtensionView,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> Div {
        let reference = extension.reference.clone();
        let enable_on = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_extension_enabled(&reference, true, cx)
        });
        let reference = extension.reference.clone();
        let enable_off = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_extension_enabled(&reference, false, cx)
        });
        let reference = extension.reference.clone();
        let remove_label = if self.confirming == Some(Confirmation::Uninstall(reference.clone())) {
            "Confirm uninstall"
        } else {
            "Uninstall"
        };
        let uninstall = cx
            .listener(move |this, _: &ClickEvent, _, cx| this.uninstall_extension(&reference, cx));
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .child(extension.name.clone()),
            )
            .child(note(
                format!(
                    "{} · version {}",
                    extension_kind_label(extension.kind),
                    extension.version
                ),
                theme,
            ))
            .child(labelled(
                "Enabled",
                on_off(
                    ("ext-enabled", 0),
                    extension.enabled,
                    theme,
                    enable_on,
                    enable_off,
                ),
                theme,
            ));
        if !extension.available_tools.is_empty() {
            row = row.child(note("Tools the agent may use", theme));
            for (tool_index, tool) in extension.available_tools.iter().enumerate() {
                let reference = extension.reference.clone();
                row = row.child(self.grant_row(
                    ("ext-tool", tool_index),
                    tool,
                    extension.allowed_tools.contains(tool),
                    cx,
                    theme,
                    move |this, tool, granted, cx| {
                        this.set_extension_tool(&reference, tool, granted, cx)
                    },
                ));
            }
        }
        if extension.kind == kanto_contracts::extension_settings::ExtensionKind::Instructions {
            let reference = extension.reference.clone();
            let grant_on = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_extension_instructions(&reference, true, cx)
            });
            let reference = extension.reference.clone();
            let grant_off = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_extension_instructions(&reference, false, cx)
            });
            row = row.child(labelled(
                "Instructions granted",
                on_off(
                    ("ext-instructions", 0),
                    extension.instructions_granted,
                    theme,
                    grant_on,
                    grant_off,
                ),
                theme,
            ));
        }
        let older = self
            .older_versions
            .as_ref()
            .filter(|page| page.reference == extension.reference);
        let revisions = extension
            .versions
            .iter()
            .chain(older.into_iter().flat_map(|page| &page.revisions));
        for &revision in revisions {
            if revision == extension.reference.revision {
                continue;
            }
            let reference = extension.reference.clone();
            row = row.child(
                outline_button(
                    SharedString::from(format!("ext-restore-{revision}")),
                    &format!("Restore install {revision}"),
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.restore_extension(&reference, revision, cx)
                })),
            );
        }
        let has_older = older.map_or(
            extension.versions.len() == EMBEDDED_EXTENSION_VERSIONS,
            |page| page.next_before.is_some(),
        );
        if has_older {
            let reference = extension.reference.clone();
            row = row.child(
                outline_button("ext-older-versions", "Older versions", theme).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.load_older_versions(&reference, cx)
                    }),
                ),
            );
        }
        row.child(
            div().child(outline_button("ext-uninstall", remove_label, theme).on_click(uninstall)),
        )
    }

    fn servers_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let mut list = card(theme);
        match self.servers_state {
            LoadState::Loading => list = list.child(crate::motion::loading("Loading", theme)),
            LoadState::Failed => {
                list = list.child(list_retry(
                    "Couldn't load MCP servers.",
                    "retry-mcp-servers",
                    theme,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.load_servers(cx)),
                ));
            }
            LoadState::Ready => {}
        }
        // Like the mock: the tools that are on once discovered, else where it runs; a switch and
        // the chevron; then Add server.
        for server in &self.servers {
            let id = server.reference.id.clone();
            let meta = if server.discovery == DiscoveryState::Confirmed {
                format!(
                    "{} of {} tools on",
                    server.allowed_tools.len(),
                    server.tools.len()
                )
            } else {
                match &server.definition.transport {
                    McpTransport::StreamableHttp { endpoint, .. } => endpoint.clone(),
                    McpTransport::Stdio { executable, .. } => executable.clone(),
                }
            };
            let reference = server.reference.clone();
            let enabled = server.enabled;
            let toggle = switch(
                SharedString::from(format!("server-on-{id}")),
                enabled,
                theme,
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.set_server_enabled(&reference, !enabled, cx);
            }));
            list = list.child(
                link_row(
                    SharedString::from(format!("server-open-{id}")),
                    row_icon(SET_CONNECTORS, theme).into_any_element(),
                    server.definition.label.clone(),
                    meta,
                    Some(toggle.into_any_element()),
                    false,
                    theme,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_detail(Kind::Server, &id, cx);
                })),
            );
        }
        list = list.child(add_row("server-add", "Add server", theme).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| this.begin_add(AddDialog::Server, cx)),
        ));
        compact_section("MCP servers", div(), list, theme)
    }

    fn server_row(&self, server: &McpServerView, cx: &mut Context<Self>, theme: Theme) -> Div {
        let reference = server.reference.clone();
        let enable_on = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_server_enabled(&reference, true, cx)
        });
        let reference = server.reference.clone();
        let enable_off = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.set_server_enabled(&reference, false, cx)
        });
        let reference = server.reference.clone();
        let remove_label = if self.confirming == Some(Confirmation::Remove(reference.clone())) {
            "Confirm remove"
        } else {
            "Remove"
        };
        let remove =
            cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_server(&reference, cx));
        let reference = server.reference.clone();
        let edit = cx.listener(move |this, _: &ClickEvent, _, cx| this.edit_server(&reference, cx));
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .child(server.definition.label.clone()),
            )
            .child(self.discovery_button(server, cx, theme))
            .when(!server.enabled, |row| {
                row.child(note("Enable this server to find tools.", theme))
            })
            .child(note(
                format!(
                    "{} · tools {}",
                    transport_label(&server.definition.transport),
                    discovery_label(server.discovery).to_lowercase()
                ),
                theme,
            ))
            .child(labelled(
                "Enabled",
                on_off(
                    ("mcp-enabled", 0),
                    server.enabled,
                    theme,
                    enable_on,
                    enable_off,
                ),
                theme,
            ));
        if !server.tools.is_empty() {
            row = row.child(note("Tools the agent may use", theme));
            for (tool_index, tool) in server.tools.iter().enumerate() {
                let reference = server.reference.clone();
                row = row.child(self.grant_row(
                    ("mcp-tool", tool_index),
                    &tool.name,
                    server.allowed_tools.contains(&tool.name),
                    cx,
                    theme,
                    move |this, tool, granted, cx| {
                        this.set_server_tool(&reference, tool, granted, cx)
                    },
                ));
            }
        }
        row.child(
            div()
                .flex()
                .gap(px(8.))
                .child(outline_button("mcp-remove", remove_label, theme).on_click(remove))
                .child(outline_button("mcp-edit", "Edit definition", theme).on_click(edit)),
        )
    }

    fn discovery_button(
        &self,
        server: &McpServerView,
        cx: &mut Context<Self>,
        theme: Theme,
    ) -> gpui::AnyElement {
        let reference = server.reference.clone();
        if self.discoveries.contains_key(&reference.id) {
            return outline_button("mcp-discover", "Check status", theme)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.check_discovery(&reference.id, cx)
                }))
                .into_any_element();
        }
        if !server.enabled {
            return primary_button_off("mcp-discover", "Find tools", theme).into_any_element();
        }
        let label = if self.confirming == Some(Confirmation::Discover(reference.clone())) {
            "Confirm: contact server"
        } else {
            "Find tools"
        };
        outline_button("mcp-discover", label, theme)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.discover(&reference, cx)))
            .into_any_element()
    }

    /// One tool: its name, and whether the agent may use it.
    fn grant_row(
        &self,
        id: (&'static str, usize),
        tool: &str,
        granted: bool,
        cx: &mut Context<Self>,
        theme: Theme,
        change: impl Fn(&mut Self, String, bool, &mut Context<Self>) + Clone + 'static,
    ) -> Div {
        let tool_name = tool.to_owned();
        compact_row(
            tool,
            "",
            switch(id, granted, theme).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                change(this, tool_name.clone(), !granted, cx)
            })),
            theme,
        )
    }
}

fn list_retry(
    message: &str,
    button: &'static str,
    theme: Theme,
    retry: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .p(px(12.))
        .child(note(message.to_owned(), theme))
        .child(outline_button(button, "Try again", theme).on_click(retry))
}

fn extension_by_id<'a>(extensions: &'a [ExtensionView], id: &str) -> Option<&'a ExtensionView> {
    extensions
        .iter()
        .find(|extension| extension.reference.id == id)
}

/// Keep valid stored text exactly as it was unless the field was edited.
fn form_value(text: &str, original: Option<&str>) -> String {
    if original == Some(text) {
        text.to_owned()
    } else {
        text.trim().to_owned()
    }
}

/// The grant list with one tool added or taken out.
fn with_grant(granted: &[String], tool: &str, value: bool) -> Vec<String> {
    let mut tools: Vec<String> = granted
        .iter()
        .filter(|name| name.as_str() != tool)
        .cloned()
        .collect();
    if value {
        tools.push(tool.to_owned());
    }
    tools
}

fn transport_label(transport: &McpTransport) -> &'static str {
    match transport {
        McpTransport::StreamableHttp { .. } => "Remote server",
        McpTransport::Stdio { .. } => "Local program",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_changes_do_not_retarget_an_open_extension() {
        let extension = |id: &str| ExtensionView {
            reference: ExtensionRef {
                id: id.into(),
                revision: 1,
            },
            name: id.into(),
            version: "1".into(),
            kind: kanto_contracts::extension_settings::ExtensionKind::Instructions,
            enabled: false,
            policy_revision: 0,
            allowed_tools: vec![],
            instructions_granted: false,
            available_tools: vec![],
            digest: String::new(),
            versions: vec![1],
        };
        let mut extensions = vec![extension("b")];
        let selected = extensions[0].reference.id.clone();
        extensions.insert(0, extension("a"));
        assert_eq!(extension_by_id(&extensions, &selected), extensions.get(1));
        extensions.remove(1);
        assert!(extension_by_id(&extensions, &selected).is_none());
    }

    #[test]
    fn granting_one_tool_preserves_other_grants_without_duplicates() {
        let grants = vec!["read".into(), "write".into()];
        assert_eq!(with_grant(&grants, "read", true), vec!["write", "read"]);
        assert_eq!(
            with_grant(&grants, "search", true),
            vec!["read", "write", "search"]
        );
        assert_eq!(with_grant(&grants, "read", false), vec!["write"]);
    }

    #[test]
    fn instruction_bundle_keeps_exact_text_and_typed_module_import_rejects_unknown_fields() {
        let text = "日本語\r\n\nend\r\n";
        let bundle = ExtensionBundle::Instructions {
            id: "bundle".into(),
            name: "Instructions".into(),
            version: "1".into(),
            text: text.into(),
        };
        let json = serde_json::to_string(&bundle).unwrap();
        assert_eq!(
            serde_json::from_str::<ExtensionBundle>(&json).unwrap(),
            bundle
        );
        assert!(serde_json::from_str::<ExtensionBundle>(
            &json.replace("\"kind\":", "\"command\":\"sh\",\"kind\":")
        )
        .is_err());
    }
}
