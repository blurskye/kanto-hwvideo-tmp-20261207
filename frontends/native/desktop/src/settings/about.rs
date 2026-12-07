//! About & updates: this app, the background service it talks to, and that service's updates. The
//! service's installer applies an update. This page asks it to check and review, and it installs
//! only after the person confirms the restart.

use super::diagnostics::DiagnosticsPage;
use super::layout::{
    alert, card, chevron, compact_row, labelled, note, outline_button, row, row_icon, row_text,
    section, titled,
};
use super::modal::render as modal;
use crate::session::Session;
use crate::theme::{px, Theme};
use crate::{icons, net};
use gpui::{
    div, prelude::*, App, ClickEvent, Context, Div, Entity, Render, Stateful, Task, Window,
};
use kanto_client::configuration::ConfigurationConnection;
use kanto_client::connection::ClientError;
use kanto_client::update_metadata::UpdateMetadataConnection;
use kanto_contracts::update_metadata::{
    ApplyUpdate, InstallationMetadata, InstalledBuild, InstalledLicences, UpdateCheck,
    UpdateOutcome, UpdatePreview, UpdateSupport,
};
use std::{cell::RefCell, rc::Rc};

/// The machine's unresolved update, retained by the workspace when Settings closes.
pub(crate) type PendingUpdate = Rc<RefCell<Option<String>>>;

/// The licence notices packaged with this app.
const BUNDLED_NOTICES: [(&str, &str); 3] = [
    (
        "Feather icons",
        include_str!("../../../../../licenses/feather.txt"),
    ),
    (
        "QuickJS",
        include_str!("../../../../../licenses/quickjs.txt"),
    ),
    (
        "Bubblewrap",
        include_str!("../../../../../licenses/bubblewrap.txt"),
    ),
];

/// Whether the install button may be pressed. The restart must be confirmed for the current
/// preview, and no earlier install may still be waiting for its outcome.
fn can_install(preview: Option<&UpdatePreview>, reviewed: bool, ready: bool) -> bool {
    ready && reviewed && preview.is_some_and(|preview| preview.can_apply)
}

/// The words for a failed update request. The daemon answers 503 when this install has no update
/// owner, so that case gets its own sentence. Other failures keep the client's description.
fn request_failure(error: ClientError, what: &str) -> String {
    match error {
        ClientError::Rejected(503) => "The runtime rejected the request (HTTP 503).".to_owned(),
        other => format!("{what} {other}"),
    }
}

/// What the installer reported, in the words the page shows.
fn outcome_text(outcome: &UpdateOutcome) -> String {
    match outcome {
        UpdateOutcome::Accepted { .. } => "Updating…".to_owned(),
        UpdateOutcome::Applied { installed, .. } => {
            format!("Updated to build {}.", installed.build_id)
        }
        UpdateOutcome::Blocked { reason, .. } => reason.clone(),
        UpdateOutcome::Unknown { .. } => {
            "Couldn't confirm the update. Check its status.".to_owned()
        }
    }
}

/// The install that still needs its outcome. An accepted or unknown install stays pending until a
/// status check says it is finished.
fn pending_after(outcome: &UpdateOutcome) -> Option<String> {
    match outcome {
        UpdateOutcome::Accepted { operation_id } | UpdateOutcome::Unknown { operation_id } => {
            Some(operation_id.clone())
        }
        UpdateOutcome::Applied { .. } | UpdateOutcome::Blocked { .. } => None,
    }
}

/// A new id for one install. Its status is asked by this id.
fn new_operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    format!("desktop-update-{nanos}")
}

fn restart_word(required: bool) -> &'static str {
    if required {
        "Required"
    } else {
        "Not required by this preview"
    }
}

/// One value in a fact row.
fn value(text: &str, theme: Theme) -> Div {
    div()
        .text_size(px(13.))
        .text_color(theme.text)
        .child(text.to_owned())
}

/// The facts about one installed build.
fn build_facts(build: &InstalledBuild, theme: Theme) -> Div {
    let mut facts = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(labelled("Version", value(&build.version, theme), theme))
        .child(labelled(
            "Artifact build",
            value(&build.build_id, theme),
            theme,
        ))
        .child(labelled(
            "Source revision",
            value(&build.source_revision, theme),
            theme,
        ))
        .child(labelled("Target", value(&build.target, theme), theme));
    if let Some(installed_at) = &build.installed_at {
        facts = facts.child(labelled("Installed at", value(installed_at, theme), theme));
    }
    facts
}

/// A checkbox with its label, filled while checked. The caller adds the click handler.
fn checkbox(id: &'static str, label: &'static str, checked: bool, theme: Theme) -> Stateful<Div> {
    let mark = div()
        .w(px(16.))
        .h(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .border_1()
        .border_color(if checked { theme.primary } else { theme.muted })
        .bg(if checked {
            theme.primary
        } else {
            gpui::transparent_black()
        });
    let mark = if checked {
        mark.child(icons::icon(icons::CHECK, px(12.), theme.on_primary))
    } else {
        mark
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .text_color(theme.text)
        .cursor_pointer()
        .child(mark)
        .child(label)
}

/// A licence title that opens its notice text when chosen.
fn notice_row(
    id: (&'static str, usize),
    title: String,
    text: &str,
    open: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    theme: Theme,
) -> Div {
    let mut row = div().flex().flex_col().gap(px(6.)).child(
        div()
            .id(id)
            .text_size(px(13.))
            .text_color(theme.text)
            .cursor_pointer()
            .on_click(on_click)
            .child(title),
    );
    if open {
        // One line per element, so the notice keeps its line breaks.
        let mut lines = div()
            .flex()
            .flex_col()
            .p(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.line)
            .text_size(px(12.))
            .text_color(theme.secondary);
        for line in text.lines() {
            lines = lines.child(div().min_h(px(16.)).child(line.to_owned()));
        }
        row = row.child(lines);
    }
    row
}

/// The About & updates page. An install runs only after the person has checked, reviewed and
/// confirmed the restart.
pub struct AboutPage {
    session: Session,
    metadata: Option<InstallationMetadata>,
    metadata_fresh: bool,
    licences: Option<InstalledLicences>,
    check: Option<UpdateCheck>,
    preview: Option<UpdatePreview>,
    /// "I understand Kanto will restart", for the current preview.
    reviewed: bool,
    /// What the installer last reported.
    outcome: Option<UpdateOutcome>,
    /// An install that has no final outcome yet. Installing again waits for it.
    pending: PendingUpdate,
    /// The machine's saved name, for "Server on …".
    machine: Option<String>,
    _metadata_read: Option<Task<()>>,
    _name_read: Option<Task<()>>,
    _licences_read: Option<Task<()>>,
    _action_read: Option<Task<()>>,
    open_installed: Option<usize>,
    open_bundled: Option<usize>,
    busy: bool,
    /// Why the licence list could not be read.
    licence_error: Option<String>,
    /// Why the last check, review, install or status request failed.
    show_licences: bool,
    focus: gpui::FocusHandle,
    focus_pending: bool,
    diagnostics: Entity<DiagnosticsPage>,
}

impl AboutPage {
    pub fn new(session: Session, pending: PendingUpdate, cx: &mut Context<Self>) -> Self {
        let diagnostics = cx.new(|cx| DiagnosticsPage::new(session.clone(), cx));
        Self {
            session,
            metadata: None,
            metadata_fresh: false,
            licences: None,
            check: None,
            preview: None,
            reviewed: false,
            outcome: None,
            pending,
            machine: None,
            _metadata_read: None,
            _name_read: None,
            _licences_read: None,
            _action_read: None,
            open_installed: None,
            open_bundled: None,
            busy: false,
            licence_error: None,
            show_licences: false,
            focus: cx.focus_handle(),
            focus_pending: false,
            diagnostics,
        }
    }

    /// Reads the service's details and licences each time the page opens. A check or review from
    /// an earlier visit is dropped, so the next one runs against the service as it is now.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        if !self.update_pending() {
            self._action_read = None;
            self.busy = false;
            self.outcome = None;
        }
        self.open_installed = None;
        self.reload(cx);
    }

    /// Reads the service's details and its licences. The two reads are separate, so one that fails
    /// does not hide the other.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.metadata_fresh = false;
        self.check = None;
        self.preview = None;
        self.reviewed = false;
        let connection = self.session.connection.clone();
        self._metadata_read = Some(net::run_owned(
            cx,
            async move { connection.installation_metadata().await },
            // A failed background read stays quiet: the rows keep what they last showed.
            |page, result, cx| {
                if let Ok(metadata) = result {
                    page.metadata = Some(metadata);
                    page.metadata_fresh = true;
                }
                cx.notify();
            },
        ));
        let connection = self.session.connection.clone();
        self._name_read = Some(net::run_owned(
            cx,
            async move {
                connection
                    .load_configuration()
                    .await
                    .map(|configuration| configuration.machine_name)
            },
            |page, result, cx| {
                // The name only labels a row; without it the row says "This machine".
                if let Ok(name) = result {
                    page.machine = name;
                    cx.notify();
                }
            },
        ));
        let connection = self.session.connection.clone();
        self._licences_read = Some(net::run_owned(
            cx,
            async move {
                connection
                    .installation_licences()
                    .await
                    .map_err(|error| request_failure(error, "Couldn't load the licence list."))
            },
            |page, result, cx| {
                match result {
                    Ok(licences) => {
                        page.licences = Some(licences);
                        page.licence_error = None;
                    }
                    Err(error) => page.licence_error = Some(error),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn update_pending(&self) -> bool {
        self.pending.borrow().is_some()
    }

    fn can_check_or_install(&self) -> bool {
        self.metadata_fresh && !self.busy && !self.update_pending()
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self.metadata.as_ref().map(|metadata| metadata.revision) else {
            return;
        };
        if !self.can_check_or_install() {
            return;
        }
        self.busy = true;
        self.preview = None;
        self.reviewed = false;
        let connection = self.session.connection.clone();
        self._action_read = Some(net::run_owned(
            cx,
            async move {
                connection
                    .check_update(revision)
                    .await
                    .map_err(|error| request_failure(error, "Couldn't check for updates."))
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(check) => page.check = Some(check),
                    Err(error) => {
                        page.check = None;
                        crate::toast::show(error, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    fn review_update(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self.metadata.as_ref().map(|metadata| metadata.revision) else {
            return;
        };
        let Some(UpdateCheck::Available { candidate_id, .. }) = &self.check else {
            return;
        };
        if !self.can_check_or_install() {
            return;
        }
        let candidate_id = candidate_id.clone();
        self.busy = true;
        self.reviewed = false;
        let connection = self.session.connection.clone();
        self._action_read = Some(net::run_owned(
            cx,
            async move {
                connection
                    .preview_update(revision, candidate_id)
                    .await
                    .map_err(|error| request_failure(error, "Couldn't review the update."))
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(preview) => page.preview = Some(preview),
                    Err(error) => {
                        page.preview = None;
                        crate::toast::show(error, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    fn toggle_reviewed(&mut self, cx: &mut Context<Self>) {
        let can_confirm = self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.can_apply);
        if !self.can_check_or_install() || !can_confirm {
            return;
        }
        self.reviewed = !self.reviewed;
        cx.notify();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        if !can_install(
            self.preview.as_ref(),
            self.reviewed,
            self.can_check_or_install(),
        ) {
            return;
        }
        let Some(preview) = self.preview.clone() else {
            return;
        };
        let operation_id = new_operation_id();
        // Recorded before the request is sent, so an install whose reply is lost is checked, not
        // sent again.
        *self.pending.borrow_mut() = Some(operation_id.clone());
        let request = ApplyUpdate {
            operation_id: operation_id.clone(),
            expected_revision: preview.expected_revision,
            preview_id: preview.preview_id,
            candidate_id: preview.candidate_id,
        };
        self.busy = true;
        self.outcome = None;
        let connection = self.session.connection.clone();
        let applying = net::spawn(cx, async move { connection.apply_update(request).await });
        let pending = self.pending.clone();
        cx.spawn(async move |this, cx| {
            let result = applying.await;
            let rejected = result.as_ref().is_err_and(ClientError::definitely_rejected);
            // The page may be gone; clear a refused operation in the shared state before
            // trying to update the page. A lost reply still needs a status check.
            let cleared = {
                let mut pending = pending.borrow_mut();
                if rejected && pending.as_deref() == Some(operation_id.as_str()) {
                    *pending = None;
                    true
                } else {
                    false
                }
            };
            let updated = this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(outcome) => {
                        page.preview = None;
                        page.reviewed = false;
                        page.record_outcome(outcome, cx);
                    }
                    Err(error) => {
                        let message = if rejected {
                            page.preview = None;
                            page.reviewed = false;
                            "Couldn't install the update."
                        } else {
                            "Couldn't confirm the update. Check its status."
                        };
                        crate::toast::show(request_failure(error, message), cx);
                        cx.notify();
                    }
                }
            });
            if cleared && updated.is_err() {
                // Settings may have reopened and rendered the old pending ID.
                cx.update(|cx| cx.refresh_windows()).ok();
            }
        })
        .detach();
    }

    /// Asks the installer for the outcome of the pending install.
    fn reload_status(&mut self, cx: &mut Context<Self>) {
        let Some(operation_id) = self.pending.borrow().clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        let connection = self.session.connection.clone();
        self._action_read = Some(net::run_owned(
            cx,
            async move {
                connection
                    .update_status(operation_id)
                    .await
                    .map_err(|error| request_failure(error, "Couldn't check the update status."))
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(outcome) => page.record_outcome(outcome, cx),
                    Err(error) => {
                        crate::toast::show(error, cx);
                        cx.notify();
                    }
                }
            },
        ));
    }

    /// Keeps what the installer reported. Once an install has applied, the service is read again,
    /// since its build and revision have changed.
    fn record_outcome(&mut self, outcome: UpdateOutcome, cx: &mut Context<Self>) {
        *self.pending.borrow_mut() = pending_after(&outcome);
        let applied = matches!(outcome, UpdateOutcome::Applied { .. });
        self.outcome = Some(outcome);
        if applied {
            self.check = None;
            self.preview = None;
            self.reviewed = false;
            self.reload(cx);
        }
        cx.notify();
    }

    fn toggle_installed(&mut self, index: usize, cx: &mut Context<Self>) {
        self.open_installed = if self.open_installed == Some(index) {
            None
        } else {
            Some(index)
        };
        cx.notify();
    }

    fn toggle_bundled(&mut self, index: usize, cx: &mut Context<Self>) {
        self.open_bundled = if self.open_bundled == Some(index) {
            None
        } else {
            Some(index)
        };
        cx.notify();
    }

    /// Version: this app, the server and its updates, as the mock's Version section.
    fn update_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let owner = matches!(
            self.metadata
                .as_ref()
                .map(|metadata| &metadata.update_support),
            Some(UpdateSupport::InstallationOwner { .. })
        );
        let action = owner.then(|| {
            outline_button(
                "about-check",
                if self.busy {
                    "Checking…"
                } else {
                    "Check for updates"
                },
                theme,
            )
            .when(!self.can_check_or_install(), |b| b.opacity(0.5))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_for_updates(cx)))
        });
        let manual = match self
            .metadata
            .as_ref()
            .map(|metadata| &metadata.update_support)
        {
            Some(UpdateSupport::Manual { reason }) => Some(if reason.trim().is_empty() {
                "Managed by whoever installed Kanto".to_owned()
            } else {
                reason.clone()
            }),
            _ => None,
        };
        let server = format!(
            "Server on {}",
            crate::live::machine_label(self.machine.as_deref().unwrap_or_default())
        );
        let server_version = self
            .metadata
            .as_ref()
            .map_or(String::new(), |metadata| metadata.daemon.version.clone());
        let mut facts = card(theme)
            .child(
                row(theme, false)
                    .child(row_icon(icons::KIT_INFO, theme))
                    .child(row_text("Kanto", "", theme))
                    .child(value(env!("CARGO_PKG_VERSION"), theme).text_color(theme.secondary)),
            )
            .child(
                row(theme, manual.is_none())
                    .child(row_icon(icons::KIT_MONITOR, theme))
                    .child(row_text(server, "", theme))
                    .child(value(&server_version, theme).text_color(theme.secondary)),
            );
        if let Some(reason) = manual {
            facts = facts.child(
                row(theme, true)
                    .child(row_icon(icons::KIT_DOWNLOAD, theme))
                    .child(row_text("Updates", reason, theme)),
            );
        }
        let mut body = div().flex().flex_col().gap(px(8.)).child(facts);
        if let Some(check) = &self.check {
            body = body.child(self.check_view(check, cx, theme));
        }
        if self.update_pending() {
            let status = cx.listener(|this, _: &ClickEvent, _, cx| this.reload_status(cx));
            // An accepted install already says it is updating, so only an install without a final
            // answer is called unconfirmed.
            if !matches!(self.outcome, Some(UpdateOutcome::Accepted { .. })) {
                body = body.child(note(
                    "An earlier update wasn't confirmed. Check its status.",
                    theme,
                ));
            }
            body = body.child(
                div().flex().flex_row().child(
                    outline_button("about-status", "Reload update status", theme)
                        .when(self.busy, |b| b.opacity(0.5))
                        .on_click(status),
                ),
            );
        }
        if let Some(outcome) = &self.outcome {
            body = body.child(note(outcome_text(outcome), theme));
        }
        titled("Version", action, body)
    }

    fn check_view(&self, check: &UpdateCheck, cx: &mut Context<Self>, theme: Theme) -> Div {
        match check {
            UpdateCheck::Current { checked_at } => note(
                format!("No update is available. Checked {checked_at}."),
                theme,
            ),
            UpdateCheck::Available { candidate, .. } => {
                let review = cx.listener(|this, _: &ClickEvent, _, cx| this.review_update(cx));
                card(theme).child(compact_row(
                    &format!("Version {} available", candidate.version),
                    "Server restarts; the Kanto app reconnects",
                    outline_button("about-review", "Review update", theme)
                        .when(!self.can_check_or_install(), |b| b.opacity(0.5))
                        .on_click(review),
                    theme,
                ))
            }
            UpdateCheck::Unavailable { reason } => note(reason.clone(), theme),
        }
    }

    fn preview_view(&self, preview: &UpdatePreview, cx: &mut Context<Self>, theme: Theme) -> Div {
        let confirm = cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_reviewed(cx));
        let install = cx.listener(|this, _: &ClickEvent, _, cx| this.install(cx));
        let can_confirm = preview.can_apply && self.can_check_or_install();
        let ready = can_install(Some(preview), self.reviewed, self.can_check_or_install());
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(12.))
            .border_t_1()
            .border_color(theme.line)
            .child(note(preview.impact.explanation.clone(), theme))
            .child(labelled(
                "Frontend reconnect",
                value(restart_word(preview.impact.frontend_reconnect), theme),
                theme,
            ))
            .child(labelled(
                "Background service restart",
                value(restart_word(preview.impact.daemon_restart), theme),
                theme,
            ))
            .child(note(
                "Finish drafts, uploads, terminals and running work before updating.",
                theme,
            ));
        if let Some(reason) = &preview.blocked_reason {
            block = block.child(alert(reason.clone(), theme));
        }
        block
            .child(
                checkbox(
                    "about-restart-confirm",
                    "I understand Kanto will restart",
                    self.reviewed,
                    theme,
                )
                .when(!can_confirm, |b| b.opacity(0.5))
                .on_click(confirm),
            )
            .child(
                div().flex().flex_row().child(
                    outline_button("about-install", "Install update", theme)
                        .when(!ready, |b| b.opacity(0.5))
                        .on_click(install),
                ),
            )
    }

    fn licences_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap(px(12.));
        if let Some(error) = &self.licence_error {
            body = body.child(alert(error.clone(), theme));
        }
        if let Some(licences) = &self.licences {
            body = body
                .child(labelled(
                    "Artifact",
                    value(&licences.build_id, theme),
                    theme,
                ))
                .child(note(
                    if licences.complete {
                        "This is the complete licence list for the installed build."
                    } else {
                        "The licence list for the installed build may be incomplete."
                    },
                    theme,
                ));
            for (index, notice) in licences.notices.iter().enumerate() {
                let toggle = cx
                    .listener(move |this, _: &ClickEvent, _, cx| this.toggle_installed(index, cx));
                body = body.child(notice_row(
                    ("installed-notice", index),
                    format!(
                        "{} {}, {}",
                        notice.package, notice.version, notice.expression
                    ),
                    &notice.notice,
                    self.open_installed == Some(index),
                    toggle,
                    theme,
                ));
            }
        }
        section("Background service licences", body)
    }

    fn bundled_section(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let mut body = div().flex().flex_col().gap(px(12.)).child(note(
            "These are not a full list of third-party licences.",
            theme,
        ));
        for (index, (name, text)) in BUNDLED_NOTICES.iter().enumerate() {
            let toggle =
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_bundled(index, cx));
            body = body.child(notice_row(
                ("bundled-notice", index),
                name.to_string(),
                text,
                self.open_bundled == Some(index),
                toggle,
                theme,
            ));
        }
        section("Bundled licence notices", body)
    }
}

impl Render for AboutPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let licences_meta = match &self.licences {
            Some(licences) if !licences.complete => "List may be incomplete".to_owned(),
            Some(licences) => format!("{} packages", licences.notices.len()),
            None => String::new(),
        };
        let licences = titled(
            "Open source",
            None::<Div>,
            card(theme).child(
                div()
                    .id("about-licences")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_licences = true;
                        this.focus_pending = true;
                        cx.notify();
                    }))
                    .child(
                        row(theme, true)
                            .child(row_icon(icons::KIT_BOOK, theme))
                            .child(row_text("Licenses", licences_meta, theme))
                            .child(chevron(theme)),
                    ),
            ),
        );
        let mut page = div()
            .id("about-settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && (this.show_licences || this.preview.is_some())
                    && !this.busy
                {
                    this.show_licences = false;
                    this.preview = None;
                    this.reviewed = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .gap(px(32.))
            .child(self.update_section(cx, theme))
            .child(self.diagnostics.clone())
            .child(licences);
        if let Some(preview) = &self.preview {
            let mut body = div().flex().flex_col().gap(px(16.));
            if let Some(UpdateCheck::Available { candidate, .. }) = &self.check {
                body = body.child(build_facts(candidate, theme));
            }
            let body = body.child(self.preview_view(preview, cx, theme));
            let close = |this: &mut Self, cx: &mut Context<Self>| {
                if !this.busy {
                    this.preview = None;
                    this.reviewed = false;
                    cx.notify();
                }
            };
            page = page.child(modal(
                "Update server",
                body,
                div().flex().justify_end().child(
                    outline_button("update-not-now", "Not now", theme).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            if !this.busy {
                                this.preview = None;
                                this.reviewed = false;
                                cx.notify();
                            }
                        },
                    )),
                ),
                theme,
                window,
                cx,
                close,
            ));
        }
        if self.show_licences {
            let mut body = div().flex().flex_col().gap(px(16.));
            if self.licences.is_some() || self.licence_error.is_some() {
                body = body.child(self.licences_section(cx, theme));
            }
            body = body.child(self.bundled_section(cx, theme));
            let close = outline_button("licenses-close", "Done", theme).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.show_licences = false;
                    cx.notify();
                },
            ));
            page = page.child(modal(
                "Licenses",
                body,
                div().flex().justify_end().child(close),
                theme,
                window,
                cx,
                |this, cx| {
                    this.show_licences = false;
                    cx.notify();
                },
            ));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::update_metadata::RestartImpact;

    fn build() -> InstalledBuild {
        InstalledBuild {
            version: "0.2.0".into(),
            build_id: "artifact-sha".into(),
            source_revision: "source-sha".into(),
            target: "x86_64-unknown-linux-gnu".into(),
            installed_at: None,
        }
    }

    fn preview(can_apply: bool) -> UpdatePreview {
        UpdatePreview {
            expected_revision: 7,
            candidate_id: "candidate".into(),
            preview_id: "preview".into(),
            impact: RestartImpact {
                frontend_reconnect: true,
                daemon_restart: true,
                active_work_blocks_apply: false,
                retained_drafts_block_apply: false,
                explanation: "Kanto restarts once.".into(),
            },
            can_apply,
            blocked_reason: (!can_apply).then(|| "Finish running work first.".to_owned()),
        }
    }

    #[test]
    fn install_needs_a_confirmed_applicable_preview_and_no_pending_install() {
        let ready = preview(true);
        assert!(can_install(Some(&ready), true, true));
        assert!(!can_install(Some(&ready), false, true));
        assert!(!can_install(Some(&ready), true, false));
        assert!(!can_install(Some(&preview(false)), true, true));
        assert!(!can_install(None, true, true));
    }

    #[test]
    fn accepted_and_unknown_installs_stay_pending_until_reported_finished() {
        let accepted = UpdateOutcome::Accepted {
            operation_id: "op".into(),
        };
        let unknown = UpdateOutcome::Unknown {
            operation_id: "op".into(),
        };
        let blocked = UpdateOutcome::Blocked {
            operation_id: "op".into(),
            reason: "Busy.".into(),
        };
        let applied = UpdateOutcome::Applied {
            operation_id: "op".into(),
            installed: build(),
        };
        assert_eq!(pending_after(&accepted), Some("op".to_owned()));
        assert_eq!(pending_after(&unknown), Some("op".to_owned()));
        assert_eq!(pending_after(&blocked), None);
        assert_eq!(pending_after(&applied), None);
    }

    #[test]
    fn outcomes_say_what_the_installer_reported() {
        let accepted = UpdateOutcome::Accepted {
            operation_id: "op".into(),
        };
        let applied = UpdateOutcome::Applied {
            operation_id: "op".into(),
            installed: build(),
        };
        let blocked = UpdateOutcome::Blocked {
            operation_id: "op".into(),
            reason: "Finish running work first.".into(),
        };
        assert_eq!(outcome_text(&accepted), "Updating…");
        assert_eq!(outcome_text(&applied), "Updated to build artifact-sha.");
        assert_eq!(outcome_text(&blocked), "Finish running work first.");
    }
}
