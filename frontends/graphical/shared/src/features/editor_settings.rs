//! Saved machine editor/shell choices. Opening Settings never launches anything.
mod desktop;
mod phone;
use crate::{
    features::run_view,
    models::AppState,
    primitives::controls::{Button, Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::projects::language::LanguageConnection;
use kanto_contracts::configuration::{
    Configuration, EditorCommand, EditorPreferences, LanguageServerChoice,
};
use kanto_contracts::lsp::{KnownLspServer, LspServerConfig};
use kanto_contracts::projects::language::{server_compatible, TrustedServerView};
use std::collections::BTreeMap;

#[derive(Clone)]
struct Draft {
    base: Configuration,
    value: EditorPreferences,
    edit: u64,
    operation: u64,
    composing: bool,
    pending: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Capture {
    revision: i64,
    edit: u64,
    operation: u64,
}
#[derive(Clone)]
struct Reviewed {
    saved: Configuration,
    capture: Capture,
}
impl Draft {
    fn new(base: Configuration) -> Self {
        Self {
            value: base.preferences.editor.clone(),
            base,
            edit: 0,
            operation: 0,
            composing: false,
            pending: false,
        }
    }
    fn edited(&mut self) {
        self.edit = self
            .edit
            .checked_add(1)
            .expect("editor Settings generation exhausted");
    }
    fn capture(&self) -> Capture {
        Capture {
            revision: self.base.revision,
            edit: self.edit,
            operation: self.operation,
        }
    }
    fn matches(&self, capture: Capture) -> bool {
        !self.composing && self.capture() == capture
    }
    fn advance(&mut self) {
        self.operation = self
            .operation
            .checked_add(1)
            .expect("editor operation generation exhausted");
    }
    fn can_review(&self, reviewed: &Reviewed) -> bool {
        self.matches(reviewed.capture)
            && reviewed.saved.revision >= self.base.revision
            && (!self.pending || reviewed.saved.revision > self.base.revision)
    }
    fn request(&self) -> Option<Configuration> {
        if self.composing
            || self.pending
            || !self.value.valid()
            || self.value == self.base.preferences.editor
        {
            return None;
        }
        let mut next = self.base.clone();
        next.preferences.editor = self.value.clone();
        Some(next)
    }
    fn ack(&mut self, saved: Configuration, edit: u64, form: bool) {
        self.pending = false;
        self.advance();
        if form && self.edit == edit && !self.composing {
            self.value = saved.preferences.editor.clone();
        }
        // The immediate Vim switch is independent of the larger command form.
        if !form {
            self.value.vim_mode = saved.preferences.editor.vim_mode;
        }
        self.base = saved;
    }
}
#[component]
pub(crate) fn EditorSettingsPanel(
    mut app: Signal<AppState>,
    #[props(default)] compact: bool,
) -> Element {
    let source =
        use_hook(move || super::settings_services::RequestOwner::runtime(run_view::capture(app)));
    let mut draft = use_signal(|| None::<Draft>);
    let mut error = use_signal(|| None::<String>);
    let mut reviewed = use_signal(|| None::<Reviewed>);
    let mut retry = use_signal(|| 0u64);
    let mut review_generation = use_signal(|| 0u64);
    let load_source = source.clone();
    use_effect(move || {
        let read = retry();
        if draft.peek().is_some() {
            return;
        }
        let source = load_source.clone();
        spawn(async move {
            let result = async {
                source.revalidate().await?;
                if retry() != read || draft.peek().is_some() {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                source.endpoint()?.load_configuration().await
            }
            .await;
            if source.revalidate().await.is_err()
                || !source.current()
                || retry() != read
                || draft.peek().is_some()
            {
                return;
            }
            match result {
                Ok(value) => draft.set(Some(Draft::new(value))),
                Err(_) => error.set(Some("Editor settings could not be loaded.".into())),
            }
        });
    });
    let page_source = source.clone();
    let on_save =
        use_callback(move |vim: Option<bool>| save(app, draft, error, page_source.clone(), vim));
    let servers = use_servers(source.clone());
    let setup_source = source.clone();
    let on_setup = use_callback(move |server: KnownLspServer| {
        set_up(app, draft, error, setup_source.clone(), servers, server);
    });
    let Some(value) = draft() else {
        return rsx! { if let Some(message) = error() { p { role: "alert", "{message}" } Button { onclick: move |_| retry += 1, "Retry" } } };
    };
    let current = source.current();
    let switch_source = source.clone();
    let save_source = source.clone();
    let review_source = source.clone();
    let dirty = value.value != value.base.preferences.editor;
    let vim = value.base.preferences.editor.vim_mode;
    let actions = rsx! {
        Div { class: "flex gap-2",
            Button { class: "kanto-button", disabled: value.pending || value.composing || !dirty, onclick: move |_| draft.with_mut(|d| if let Some(d) = d { d.value = d.base.preferences.editor.clone(); d.edited(); }), "Discard changes" }
            Button { class: "kanto-button", disabled: !current || draft.peek().as_ref().and_then(Draft::request).is_none(), onclick: move |_| save(app, draft, error, save_source.clone(), None), if value.pending { "Saving…" } else if compact { "Save" } else { "Save editor settings" } }
            Button { class: "kanto-button", disabled: !current || value.composing, onclick: move |_| {
                let Some(capture) = draft.peek().as_ref().map(Draft::capture) else { return; };
                let source = review_source.clone(); review_generation += 1; let review = review_generation();
                spawn(async move { let result = async { source.revalidate().await?;
                    if review_generation() != review || !draft.peek().as_ref().is_some_and(|d| d.matches(capture)) { return Err(kanto_client::connection::ClientError::StaleContext); }
                    source.endpoint()?.load_configuration().await }.await;
                    if source.revalidate().await.is_err() || !source.current() || review_generation() != review || !draft.peek().as_ref().is_some_and(|d| d.matches(capture)) { return; }
                    match result { Ok(saved) if saved.revision >= capture.revision && app.peek().configuration.as_ref().is_none_or(|known| known.revision <= saved.revision) => reviewed.set(Some(Reviewed { saved, capture })),
                        Ok(_) => save_failed(app, error, "Older saved settings were returned. Your edits were kept."), Err(_) => save_failed(app, error, "Could not read the current saved settings.") }
                });
            }, "Review saved version" }
        }
        if let Some(comparison) = reviewed() {
            p { "Saved version {comparison.saved.revision}. Compare before keeping your edits." }
            pre { class: "whitespace-pre-wrap", {serde_json::to_string_pretty(&comparison.saved.preferences.editor).unwrap_or_else(|_| "Saved editor preview unavailable.".into())} }
            if value.pending && comparison.saved.revision <= value.base.revision { p { role: "status", "Still checking whether it saved. Your edits were kept." } }
            Button { disabled: !current || !value.can_review(&comparison), onclick: { let source = source.clone(); move |_| {
                let source = source.clone(); let comparison = comparison.clone();
                spawn(async move {
                    if source.revalidate().await.is_err() || !source.current() || app.peek().configuration.as_ref().is_some_and(|c| c.revision > comparison.saved.revision) { return; }
                    let applied = draft.with_mut(|d| { let Some(d) = d else { return false; };
                        if !d.can_review(&comparison) { return false; }
                        d.base = comparison.saved.clone(); d.pending = false; d.advance(); d.edited(); true });
                    if applied { app.write().configuration = Some(comparison.saved); reviewed.set(None); error.set(None); }
                });
            } }, "Keep my edits on this version" }
        }
    };
    if compact {
        return rsx! { phone::PhoneEditorSettings { draft, error, current, servers, on_setup,
            on_vim: move |_| save(app, draft, error, switch_source.clone(), Some(!vim)),
            {actions}
        } };
    }
    let show_actions = dirty || value.pending || error().is_some() || reviewed().is_some();
    rsx! { desktop::EditorPage { draft, current, servers, on_setup, on_save, actions, show_actions } }
}
#[derive(Clone, Copy, PartialEq)]
struct Servers {
    found: Signal<Option<Vec<KnownLspServer>>>,
    registered: Signal<BTreeMap<String, RegisteredFiles>>,
    error: Signal<Option<&'static str>>,
    retry: Signal<()>,
}

struct RegisteredFiles {
    language_id: String,
    extensions: Vec<String>,
}

#[derive(PartialEq, Eq)]
enum Registration {
    Missing,
    Compatible,
    Incompatible,
}

fn use_servers(source: super::settings_services::RequestOwner) -> Servers {
    let mut servers = Servers {
        found: use_signal(|| None),
        registered: use_signal(Default::default),
        error: use_signal(|| None),
        retry: use_signal(|| ()),
    };
    use_effect(move || {
        let _ = (servers.retry)();
        if !source.current() {
            return;
        }
        servers.error.set(None);
        servers.found.set(None);
        let source = source.clone();
        spawn(async move {
            let listed = async {
                source.revalidate().await?;
                let endpoint = source.endpoint()?;
                let registered = endpoint.trusted_language_servers().await?;
                let found = endpoint.known_language_servers().await?;
                Ok::<_, kanto_client::connection::ClientError>((registered, found))
            }
            .await;
            if !source.current() {
                return;
            }
            match listed {
                Ok((registered, found)) => {
                    servers.set_registered(registered);
                    servers.found.set(Some(found));
                }
                Err(_) => servers.error.set(Some("Couldn't find language servers.")),
            }
        });
    });
    servers
}

impl Servers {
    fn set_registered(mut self, servers: Vec<TrustedServerView>) {
        self.registered.set(
            servers
                .into_iter()
                .map(|server| {
                    (
                        server.id,
                        RegisteredFiles {
                            language_id: server.language_id,
                            extensions: server.file_extensions,
                        },
                    )
                })
                .collect(),
        );
    }

    fn registration(self, server: &KnownLspServer) -> Registration {
        let registered = self.registered.read();
        let Some(files) = registered.get(&server.id) else {
            return Registration::Missing;
        };
        if server.file_extensions.iter().all(|extension| {
            server_compatible(
                &files.language_id,
                &files.extensions,
                &server.language_id,
                &format!("file.{extension}"),
            )
        }) {
            Registration::Compatible
        } else {
            Registration::Incompatible
        }
    }
}

#[component]
fn ServerDiscoveryError(servers: Servers) -> Element {
    let mut retry = servers.retry;
    rsx! {
        if let Some(message) = (servers.error)() {
            p { role: "status", "{message}" }
            Button { class: "kanto-button", r#type: "button",
                onclick: move |_| retry.set(()), "Retry" }
        }
    }
}

#[component]
fn ArgumentFields(args: Vec<String>, on_change: EventHandler<Vec<String>>) -> Element {
    rsx! {
        Div { class: "grid gap-2", role: "group", aria_label: "Arguments",
            span { "Arguments" }
            for (index, argument) in args.iter().enumerate() {
                Div { class: "flex gap-2",
                    Textarea { class: "kanto-field", rows: 1, aria_label: format!("Argument {}", index + 1),
                        value: argument.to_owned(), oninput: {
                            let args = args.clone();
                            move |event: FormEvent| {
                                let mut next = args.clone();
                                next[index] = event.value();
                                on_change.call(next);
                            }
                        }
                    }
                    Button { class: "kanto-button", r#type: "button", aria_label: format!("Remove argument {}", index + 1),
                        onclick: {
                            let args = args.clone();
                            move |_| {
                                let mut next = args.clone();
                                next.remove(index);
                                on_change.call(next);
                            }
                        }, "Remove" }
                }
            }
            Button { class: "kanto-button", r#type: "button", disabled: args.len() >= 32,
                onclick: move |_| {
                    let mut next = args.clone();
                    next.push(String::new());
                    on_change.call(next);
                }, "Add argument" }
        }
    }
}

fn saved_server(draft: &Draft, server: &KnownLspServer) -> bool {
    draft
        .base
        .preferences
        .editor
        .language_servers
        .iter()
        .any(|row| {
            row.language == server.language_id
                && row.server_id.as_deref() == Some(server.id.as_str())
        })
}

fn setup_request(draft: &Draft, server: &KnownLspServer) -> Option<Draft> {
    if draft.pending || draft.composing {
        return None;
    }
    let mut next = draft.clone();
    if !adopt_server(&mut next, &server.language_id, &server.id) {
        return None;
    }
    next.value.valid().then_some(next)
}

fn set_up(
    app: Signal<AppState>,
    mut draft: Signal<Option<Draft>>,
    mut error: Signal<Option<String>>,
    source: super::settings_services::RequestOwner,
    mut servers: Servers,
    server: KnownLspServer,
) {
    if !source.current() {
        return;
    }
    let set_up_missing = servers.registration(&server) == Registration::Missing;
    let Some((capture, mut next)) = draft.with_mut(|draft| {
        let draft = draft.as_mut()?;
        let next = setup_request(draft, &server)?;
        draft.advance();
        draft.pending = true;
        Some((draft.capture(), next))
    }) else {
        return;
    };
    error.set(None);
    spawn(async move {
        let unchanged = || {
            draft
                .peek()
                .as_ref()
                .is_some_and(|d| d.pending && d.matches(capture))
        };
        let result = async {
            source.revalidate().await?;
            if !unchanged() {
                return Err(kanto_client::connection::ClientError::StaleContext);
            }
            let endpoint = source.endpoint()?;
            let registered = endpoint.trusted_language_servers().await?;
            if !source.current() || !unchanged() {
                return Err(kanto_client::connection::ClientError::StaleContext);
            }
            servers.set_registered(registered);
            match servers.registration(&server) {
                Registration::Compatible => Ok(false),
                Registration::Missing if set_up_missing => {
                    let path = server
                        .path
                        .clone()
                        .ok_or(kanto_client::connection::ClientError::StaleContext)?;
                    endpoint
                        .register_language_server_if_absent(LspServerConfig {
                            id: server.id.clone(),
                            language_id: server.language_id.clone(),
                            command: path,
                            args: server.args.clone(),
                            env: BTreeMap::new(),
                            file_extensions: server.file_extensions.clone(),
                        })
                        .await?;
                    Ok(true)
                }
                _ => Err(kanto_client::connection::ClientError::Conflict),
            }
        }
        .await;
        let can_save = unchanged();
        let current = source.current();
        draft.with_mut(|d| {
            if let Some(d) = d {
                if d.pending && d.operation == capture.operation {
                    d.pending = false;
                }
            }
        });
        if !current {
            return;
        }
        let Ok(registered) = result else {
            if can_save {
                save_failed(app, error, "Couldn't set up the language server.");
            }
            return;
        };
        if registered {
            servers.registered.write().insert(
                server.id,
                RegisteredFiles {
                    language_id: server.language_id,
                    extensions: server.file_extensions,
                },
            );
        }
        if !can_save {
            if registered {
                save_failed(app, error, "Server registered. Try again to enable it.");
            }
            return;
        }
        if next.request().is_some() {
            next.operation = capture.operation;
            draft.set(Some(next));
            save(app, draft, error, source, None);
        }
    });
}

/// The notice says what went wrong; the review of the saved version stays offered.
fn save_failed(
    app: Signal<AppState>,
    mut error: Signal<Option<String>>,
    message: impl Into<String>,
) {
    let message = message.into();
    error.set(Some(message.clone()));
    crate::features::notice::show(app, message);
}

/// Sets the row for `language` to use `server_id` with errors on. The row is added when there is none.
/// False when the form already holds as many rows as it allows.
fn adopt_server(draft: &mut Draft, language: &str, server_id: &str) -> bool {
    let index = match draft
        .value
        .language_servers
        .iter()
        .position(|row| row.language == language)
    {
        Some(index) => index,
        None => {
            if draft.value.language_servers.len() >= 32 {
                return false;
            }
            draft.value.language_servers.push(LanguageServerChoice {
                language: language.to_owned(),
                server_id: None,
                formatting: true,
                diagnostics: true,
            });
            draft.value.language_servers.len() - 1
        }
    };
    let row = &mut draft.value.language_servers[index];
    row.server_id = Some(server_id.to_owned());
    row.diagnostics = true;
    draft.edited();
    true
}

fn save(
    mut app: Signal<AppState>,
    mut draft: Signal<Option<Draft>>,
    mut error: Signal<Option<String>>,
    source: super::settings_services::RequestOwner,
    vim: Option<bool>,
) {
    let Some(current) = draft() else {
        return;
    };
    if current.pending || current.composing || !source.current() {
        return;
    }
    let (mut request, form) = if vim.is_some() {
        (current.base.clone(), false)
    } else {
        let Some(value) = current.request() else {
            return;
        };
        (value, true)
    };
    if let Some(vim) = vim {
        request.preferences.editor.vim_mode = vim;
    }
    let edit = current.edit;
    let expected_revision = current.base.revision;
    let Some(capture) = draft.with_mut(|d| {
        d.as_mut().map(|d| {
            d.advance();
            d.pending = true;
            d.capture()
        })
    }) else {
        return;
    };
    spawn(async move {
        let unchanged = || {
            draft
                .peek()
                .as_ref()
                .is_some_and(|d| d.pending && d.matches(capture))
        };
        let preflight = source.revalidate().await;
        let current = source.current();
        if preflight.is_err() || !current || !unchanged() {
            // Nothing was sent: release this save even if edits followed it.
            let released = draft.with_mut(|d| {
                if let Some(d) = d {
                    if d.pending && d.operation == capture.operation {
                        d.pending = false;
                        return true;
                    }
                }
                false
            });
            if let Err(failure) = preflight {
                if current && released {
                    save_failed(
                        app,
                        error,
                        crate::features::errors::client_message(
                            &failure,
                            "Couldn't connect to save editor settings.",
                        ),
                    );
                }
            }
            return;
        }
        let result = match source.endpoint() {
            Ok(e) => e.save_configuration(request).await,
            Err(e) => Err(e),
        };
        if source.revalidate().await.is_err() || !source.current() || !unchanged() {
            return;
        }
        match result {
            Ok(saved) => {
                if Some(saved.revision) != expected_revision.checked_add(1)
                    || app
                        .peek()
                        .configuration
                        .as_ref()
                        .is_some_and(|c| c.revision > saved.revision)
                {
                    save_failed(app, error, "The settings changed. Your edits were kept; check them before saving again.");
                    return;
                }
                {
                    // The live preferences carry the editor slice too; without this,
                    // the saved and live copies disagree and block switching machines.
                    let mut app = app.write();
                    app.preferences.editor = saved.preferences.editor.clone();
                    app.configuration = Some(saved.clone());
                }
                draft.with_mut(|d| {
                    if let Some(d) = d {
                        d.ack(saved, edit, form);
                    }
                });
                error.set(None);
            }
            Err(failure) => {
                if super::settings_services::write_settled::<Configuration>(&Err(failure)) {
                    draft.with_mut(|d| {
                        if let Some(d) = d {
                            if d.matches(capture) {
                                d.pending = false;
                                d.advance();
                            }
                        }
                    });
                }
                save_failed(
                    app,
                    error,
                    "Couldn't confirm the save. Review the saved settings before saving again.",
                );
            }
        }
    });
}
#[cfg(all(test, target_os = "linux", not(target_arch = "wasm32")))]
mod paired_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn code_tools_start_off_and_save_with_the_form() {
        let mut draft = Draft::new(Configuration {
            revision: 1,
            ..Default::default()
        });
        assert!(!draft.value.code_tools && draft.request().is_none());
        draft.value.code_tools = true;
        draft.edited();
        assert!(draft.request().unwrap().preferences.editor.code_tools);
    }
    #[test]
    fn format_after_edits_starts_off_and_saves_with_the_form() {
        let mut draft = Draft::new(Configuration {
            revision: 1,
            ..Default::default()
        });
        assert!(!draft.value.format_after_edits && draft.request().is_none());
        draft.value.format_after_edits = true;
        draft.edited();
        assert!(
            draft
                .request()
                .unwrap()
                .preferences
                .editor
                .format_after_edits
        );
    }
    #[test]
    fn plain_default_immediate_vim_and_form_ack_preserve_newer_input() {
        let mut base = Configuration {
            revision: 1,
            ..Default::default()
        };
        base.set_primary_agent_prompt_text(" exact\r\n".into());
        let mut draft = Draft::new(base.clone());
        assert!(!draft.value.vim_mode);
        draft.value.external_editor = Some(EditorCommand {
            executable: "code".into(),
            arguments: vec!["--wait".into()],
        });
        draft.edited();
        base.preferences.editor.vim_mode = true;
        base.revision += 1;
        draft.ack(base, draft.edit, false);
        assert_eq!(
            draft.value.external_editor.as_ref().unwrap().executable,
            "code"
        );
        let mut saved = draft.request().unwrap();
        saved.revision += 1;
        let edit = draft.edit;
        draft
            .value
            .external_editor
            .as_mut()
            .unwrap()
            .arguments
            .push("newer".into());
        draft.edited();
        draft.composing = true;
        draft.ack(saved, edit, true);
        assert_eq!(
            draft
                .value
                .external_editor
                .unwrap()
                .arguments
                .last()
                .unwrap(),
            "newer"
        );
        assert_eq!(draft.base.primary_agent_prompt_text(), " exact\r\n");
    }
}
