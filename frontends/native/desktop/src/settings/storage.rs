//! Storage & data: the database and attachment files kept on this computer, the memory index, and
//! the usage snapshots this computer keeps. Cleanup previews before it removes anything.

use super::layout::{
    alert, card, fact_row, group, input_at, note, outline_button, row, row_icon, row_text, run,
    section,
};
use crate::composer::input::TextInput;
use crate::icons;
use crate::session::Session;
use crate::single_line::SingleLine;
use crate::theme::{px, Theme, MONO, TEXT_SMALL};
use gpui::{div, prelude::*, ClickEvent, Context, Div, Entity, Render, Window};
use kanto_client::connection::ClientError;
use kanto_contracts::data_maintenance::{
    ApplyCleanupRequest, ByteMeasurement, CleanupPreview, CleanupPreviewRequest, CleanupResult,
    RetentionPolicy, SaveRetentionRequest, StorageUsageView, MAX_CLEANUP_ROWS,
};
use kanto_contracts::infrastructure::InfrastructureSettings;

/// The retention the daemon accepts, in days.
const RETENTION_DAYS: std::ops::RangeInclusive<u16> = 1..=3650;

/// What a database kind is called on this page.
fn database_kind_label(kind: &str) -> &'static str {
    match kind {
        "sqlite" => "SQLite",
        "unsupported" => "Unsupported",
        _ => "Unknown",
    }
}

/// Whether the storage is somewhere this app does not support.
fn external_storage(infra: &InfrastructureSettings) -> bool {
    infra.storage_kind != "embedded" || infra.database_kind != "sqlite"
}

/// One byte measurement, worded the way the web app words it.
fn measured(value: &ByteMeasurement) -> String {
    match value.bytes {
        Some(bytes) => format!(
            "{bytes} bytes{} · observed {} · {}",
            if value.complete {
                ""
            } else {
                " (partial lower bound)"
            },
            value.observed_at,
            value.explanation
        ),
        None => format!("Not measured · {}", value.explanation),
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.)
    }
}

fn measured_database_size(usage: &StorageUsageView) -> Option<String> {
    let bytes = usage
        .sqlite
        .bytes?
        .checked_add(usage.wal.bytes?)?
        .checked_add(usage.shared_memory.bytes?)?;
    let complete = usage.sqlite.complete && usage.wal.complete && usage.shared_memory.complete;
    Some(format!(
        "{}{}",
        if complete { "" } else { "At least " },
        size(bytes)
    ))
}

/// One fact in the Storage card: an icon, its name, and its value at the end of the row.
fn storage_fact(
    title: &'static str,
    icon: &'static str,
    value: String,
    mono: bool,
    last: bool,
    theme: Theme,
) -> Div {
    row(theme, last)
        .child(row_icon(icon, theme))
        .child(row_text(title, "", theme))
        .child(
            div()
                .flex_none()
                .min_w_0()
                .max_w(px(320.))
                .single_line()
                .text_size(px(TEXT_SMALL))
                .text_color(theme.muted)
                .when(mono, |value| value.font_family(MONO))
                .child(value),
        )
}

/// Storage measurements, with maintenance controls under Details.
pub struct StoragePage {
    session: Session,
    infra: Option<InfrastructureSettings>,
    infra_busy: bool,
    infra_error: Option<String>,
    usage: Option<StorageUsageView>,
    database_size: Option<String>,
    usage_busy: bool,
    usage_error: Option<String>,
    /// The retention days as typed, until they are saved or discarded.
    days: Entity<TextInput>,
    /// The saved policy from which the current edit started.
    draft_base: Option<RetentionPolicy>,
    retention_saving: bool,
    retention_conflict: bool,
    /// A retention change, a preview or a cleanup is in flight.
    busy: bool,
    preview: Option<CleanupPreview>,
    preview_stale: bool,
    /// An Apply is in flight or may have committed without a reply.
    cleanup_apply_uncertain: bool,
    result: Option<CleanupResult>,
    message: Option<String>,
    details: bool,
}

impl StoragePage {
    pub fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let days = cx.new(|cx| TextInput::new(cx, "Days", false, false).faint_placeholder());
        Self {
            session,
            infra: None,
            infra_busy: false,
            infra_error: None,
            usage: None,
            database_size: None,
            usage_busy: false,
            usage_error: None,
            days,
            draft_base: None,
            retention_saving: false,
            retention_conflict: false,
            busy: false,
            preview: None,
            preview_stale: false,
            cleanup_apply_uncertain: false,
            result: None,
            message: None,
            details: false,
        }
    }

    /// Reads the storage settings each time the page opens.
    pub fn on_open(&mut self, cx: &mut Context<Self>) {
        self.clear_stale_cleanup();
        self.load_infrastructure(cx);
        self.measure_usage(cx);
    }

    fn load_infrastructure(&mut self, cx: &mut Context<Self>) {
        if self.infra_busy {
            return;
        }
        self.infra_busy = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .load_infrastructure_settings()
                    .await
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                page.infra_busy = false;
                match result {
                    Ok(settings) => {
                        page.infra = Some(settings);
                        page.infra_error = None;
                    }
                    Err(error) => {
                        page.infra_error =
                            Some(format!("Couldn't read the storage settings: {error}"))
                    }
                }
                cx.notify();
            },
        );
    }

    /// Reads usage, retention and the cleanup status of this computer's data.
    fn measure_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_busy {
            return;
        }
        self.usage_busy = true;
        self.usage_error = None;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .storage_usage()
                    .await
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                page.usage_busy = false;
                match result {
                    Ok(mut usage) => {
                        page.database_size = measured_database_size(&usage);
                        if let Some(current) = &page.usage {
                            if usage.retention.revision < current.retention.revision {
                                usage.retention = current.retention.clone();
                            }
                        }
                        page.usage = Some(usage);
                        if !page.retention_saving
                            && !page.retention_conflict
                            && !page.retention_edited(cx)
                        {
                            page.load_saved_retention(cx);
                        }
                        page.clear_stale_cleanup();
                    }
                    Err(error) => {
                        page.usage_error = Some(format!("Couldn't measure usage: {error}"))
                    }
                }
                cx.notify();
            },
        );
    }

    fn save_retention(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(base) = &self.draft_base else {
            return;
        };
        let typed = self.days.read(cx).text().to_owned();
        let days = match typed.trim().parse::<u16>() {
            Ok(days) if RETENTION_DAYS.contains(&days) => days,
            _ => {
                self.message = Some("Enter 1–3650 days; your input was kept.".to_owned());
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.retention_saving = true;
        self.message = None;
        let request = SaveRetentionRequest {
            expected_revision: base.revision,
            usage_cache_days: days,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                match connection.save_retention(request).await {
                    Ok(policy) => Ok(Some(policy)),
                    Err(ClientError::Conflict) => Ok(None),
                    Err(error) => Err(error.to_string()),
                }
            },
            move |page, result, cx| {
                page.busy = false;
                page.retention_saving = false;
                match result {
                    Ok(Some(policy)) => {
                        page.update_saved_retention(&policy);
                        page.retention_conflict = false;
                        if page.days.read(cx).text() == typed.as_str() {
                            page.load_saved_retention(cx);
                        } else {
                            // Edits made while saving are based on the policy just saved.
                            page.draft_base = Some(policy);
                        }
                        page.message = Some("Retention saved.".to_owned());
                    }
                    Ok(None) => page.refresh_retention_after_conflict(cx),
                    Err(error) => {
                        crate::toast::show(format!("Couldn't save retention: {error}"), cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn update_saved_retention(&mut self, policy: &RetentionPolicy) {
        if let Some(usage) = self.usage.as_mut() {
            if policy.revision >= usage.retention.revision {
                usage.retention = policy.clone();
            }
        }
        self.clear_stale_cleanup();
    }

    fn refresh_retention_after_conflict(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.retention_conflict = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection
                    .storage_usage()
                    .await
                    .map(|usage| usage.retention)
                    .map_err(|error| error.to_string())
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(policy) => {
                        page.update_saved_retention(&policy);
                        page.message = Some(
                            "Retention changed elsewhere. Discard your edit to load the saved value."
                                .to_owned(),
                        );
                    }
                    Err(error) => crate::toast::show(
                        format!("Couldn't reload retention: {error} Your edit was kept."),
                        cx,
                    ),
                }
                cx.notify();
            },
        );
    }

    fn retention_edited(&self, cx: &Context<Self>) -> bool {
        self.draft_base.as_ref().is_some_and(|base| {
            self.days.read(cx).text() != base.usage_cache_days.to_string().as_str()
        })
    }

    fn load_saved_retention(&mut self, cx: &mut Context<Self>) {
        if let Some(usage) = &self.usage {
            let days = usage.retention.usage_cache_days.to_string();
            if self.days.read(cx).text() != days.as_str() {
                self.days.update(cx, |input, cx| input.set_text(&days, cx));
            }
            self.draft_base = Some(usage.retention.clone());
            self.retention_conflict = false;
        }
    }

    /// Puts the saved retention back into the field, dropping the typed value.
    fn discard_retention(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.retention_conflict
            && !self
                .usage
                .as_ref()
                .zip(self.draft_base.as_ref())
                .is_some_and(|(usage, base)| usage.retention.revision > base.revision)
        {
            self.refresh_retention_after_conflict(cx);
            return;
        }
        self.load_saved_retention(cx);
        self.message = None;
        cx.notify();
    }

    fn finish_cleanup(&mut self, outcome: CleanupResult) {
        self.preview = None;
        self.preview_stale = false;
        self.cleanup_apply_uncertain = false;
        self.result = Some(outcome);
    }

    fn invalidate_cleanup(&mut self) {
        self.preview = None;
        self.preview_stale = true;
        self.cleanup_apply_uncertain = false;
    }

    fn clear_stale_cleanup(&mut self) {
        // Only the daemon can judge expiry. It checks for a saved result before
        // checking the preview, so an uncertain Apply must remain retryable.
        if !self.cleanup_apply_uncertain
            && self.preview.as_ref().is_some_and(|preview| {
                self.usage
                    .as_ref()
                    .is_none_or(|usage| preview.retention_revision != usage.retention.revision)
            })
        {
            self.invalidate_cleanup();
        }
    }

    /// Previews the cache rows a cleanup would remove. Nothing is removed yet.
    fn preview_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(revision) = self.usage.as_ref().map(|usage| usage.retention.revision) else {
            return;
        };
        self.busy = true;
        self.message = None;
        self.result = None;
        let request = CleanupPreviewRequest {
            expected_retention_revision: revision,
            max_rows: MAX_CLEANUP_ROWS,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                connection.preview_cleanup(request).await.map_err(|error| {
                    if error == ClientError::Rejected(423) {
                        "Wait for active work to finish.".to_owned()
                    } else {
                        error.to_string()
                    }
                })
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(preview) => {
                        page.preview = Some(preview);
                        page.preview_stale = false;
                        page.cleanup_apply_uncertain = false;
                        page.clear_stale_cleanup();
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't preview the cleanup: {error}"), cx)
                    }
                }
                cx.notify();
            },
        );
    }

    /// Removes the rows of the previewed cleanup.
    fn apply_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.clear_stale_cleanup();
        let Some(preview) = self.preview.as_ref() else {
            cx.notify();
            return;
        };
        if preview.candidate_rows == 0 {
            return;
        }
        self.busy = true;
        self.message = None;
        let request = ApplyCleanupRequest {
            preview_id: preview.id.clone(),
            expected_revision: preview.revision,
        };
        let was_uncertain = self.cleanup_apply_uncertain;
        self.cleanup_apply_uncertain = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move { Ok(connection.apply_cleanup(request).await) },
            move |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(Ok(outcome)) => page.finish_cleanup(outcome),
                    Ok(Err(ClientError::Conflict | ClientError::Rejected(410))) => {
                        page.invalidate_cleanup();
                        crate::toast::show("Couldn't apply the cleanup. Preview it again.", cx);
                        page.measure_usage(cx);
                    }
                    Ok(Err(ClientError::Rejected(423))) => {
                        page.cleanup_apply_uncertain = false;
                        page.clear_stale_cleanup();
                        crate::toast::show(
                            "Wait for active work to finish before cleaning up.",
                            cx,
                        );
                    }
                    Ok(Err(error)) => {
                        if error.definitely_rejected() {
                            page.cleanup_apply_uncertain = was_uncertain;
                            page.clear_stale_cleanup();
                        }
                        crate::toast::show(format!("Couldn't apply the cleanup: {error}"), cx);
                    }
                    Err(error) => {
                        crate::toast::show(format!("Couldn't apply the cleanup: {error}"), cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// Drops the previewed cleanup without removing anything.
    fn cancel_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(preview) = self.preview.as_ref() else {
            return;
        };
        self.busy = true;
        self.message = None;
        let request = ApplyCleanupRequest {
            preview_id: preview.id.clone(),
            expected_revision: preview.revision,
        };
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                match connection.cancel_cleanup(request).await {
                    Ok(outcome) => Ok(Some(outcome)),
                    Err(ClientError::Conflict | ClientError::Rejected(410)) => Ok(None),
                    Err(error) => Err(error.to_string()),
                }
            },
            |page, result, cx| {
                page.busy = false;
                match result {
                    Ok(Some(outcome)) => page.finish_cleanup(outcome),
                    Ok(None) => page.invalidate_cleanup(),
                    Err(error) => {
                        crate::toast::show(format!("Couldn't cancel the preview: {error}"), cx)
                    }
                }
                cx.notify();
            },
        );
    }

    fn storage_view(&self, infra: &InfrastructureSettings, theme: Theme) -> Div {
        let external = external_storage(infra);
        let memory = if infra.vector_kind == "edge" {
            "On this computer"
        } else {
            "Unsupported"
        };
        let hint = if infra.vector_source == "environment" {
            "Set outside Kanto."
        } else {
            "Memory is turned on in Memory."
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(fact_row(
                "Database",
                "Sizes are under Usage & retention.",
                note(
                    format!(
                        "{} · {}",
                        database_kind_label(&infra.database_kind),
                        infra.database_source
                    ),
                    theme,
                ),
                theme,
            ))
            .child(fact_row(
                "Cache",
                "Review old usage snapshots and stored provider response events before removing them.",
                note("Cleanup preview below", theme),
                theme,
            ))
            .child(fact_row("Memory index", hint, note(memory, theme), theme));
        if external {
            body = body.child(note(
                "This machine uses external storage, which Kanto doesn't support. Export your data before changing it.",
                theme,
            ));
        }
        body
    }

    fn usage_view(&self, cx: &mut Context<Self>, theme: Theme) -> impl IntoElement {
        let measure = cx.listener(|this, _: &ClickEvent, _, cx| this.measure_usage(cx));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(note("Measuring needs administrator access.", theme))
            .child(div().flex().flex_row().child(
                outline_button("storage-measure", "Measure usage", theme).on_click(measure),
            ));
        if let Some(error) = &self.usage_error {
            body = body.child(note(error.clone(), theme));
        }
        if let Some(usage) = &self.usage {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(note(
                        format!("Database · {}", measured(&usage.sqlite)),
                        theme,
                    ))
                    .child(note(
                        format!("Write-ahead log · {}", measured(&usage.wal)),
                        theme,
                    ))
                    .child(note(
                        format!("Shared memory · {}", measured(&usage.shared_memory)),
                        theme,
                    ))
                    .child(note(
                        format!("Local files · {}", measured(&usage.local_files)),
                        theme,
                    ))
                    .child(note(
                        format!(
                            "Attachments · {} attachments · {} bytes stored · {} saved items",
                            usage.attachment_count,
                            usage.attachment_stored_bytes,
                            usage.saved_count
                        ),
                        theme,
                    )),
            );
            let save_retention = cx.listener(|this, _: &ClickEvent, _, cx| this.save_retention(cx));
            let discard_retention =
                cx.listener(|this, _: &ClickEvent, _, cx| this.discard_retention(cx));
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme.secondary)
                            .child(
                                "Cleanup age for usage snapshots and provider response events (days)",
                            ),
                    )
                    .child(input_at(self.days.clone(), theme, 160.))
                    .child(note(
                        "Cleanup removes old usage snapshots and stored provider response events, not chats or files.",
                        theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.))
                            .child(
                                outline_button("storage-retention-save", "Save retention", theme)
                                    .on_click(save_retention),
                            )
                            .child(
                                outline_button(
                                    "storage-retention-discard",
                                    "Discard retention edit",
                                    theme,
                                )
                                .on_click(discard_retention),
                            ),
                    ),
            );
            for item in &usage.preservation {
                body = body.child(note(format!("• {item}"), theme));
            }
            let preview = cx.listener(|this, _: &ClickEvent, _, cx| this.preview_cleanup(cx));
            let label = if self.preview_stale {
                "Preview cleanup again"
            } else {
                "Preview cleanup"
            };
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .child(outline_button("storage-preview", label, theme).on_click(preview)),
            );
        }
        if let Some(preview) = &self.preview {
            body = body.child(self.preview_view(preview, cx, theme));
        }
        if let Some(outcome) = &self.result {
            body = body.child(note(
                format!(
                    "{:?} · {} snapshots removed · {} payload bytes deleted",
                    outcome.outcome, outcome.deleted_rows, outcome.deleted_payload_bytes
                ),
                theme,
            ));
        }
        section("Usage & retention", body)
    }

    fn preview_view(&self, preview: &CleanupPreview, cx: &mut Context<Self>, theme: Theme) -> Div {
        let apply = cx.listener(|this, _: &ClickEvent, _, cx| this.apply_cleanup(cx));
        let cancel = cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_cleanup(cx));
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(theme.text)
                    .child("Cleanup preview"),
            )
            .child(note(
                format!(
                    "{} usage snapshots · {} provider response events · {} bytes · expires {}",
                    preview.usage_snapshot_rows,
                    preview.response_event_rows,
                    preview.candidate_bytes,
                    preview.expires_at
                ),
                theme,
            ));
        if preview.more_available {
            block = block.child(note("More items remain outside this preview.", theme));
        }
        block
            .child(note("The database file may not get smaller.", theme))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(6.))
                    .child(
                        outline_button("storage-cleanup-cancel", "Cancel preview", theme)
                            .on_click(cancel),
                    )
                    .child(
                        outline_button("storage-cleanup-apply", "Apply this cleanup", theme)
                            .when(preview.candidate_rows == 0, |button| button.opacity(0.5))
                            .on_click(apply),
                    ),
            )
    }
}

impl Render for StoragePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.clear_stale_cleanup();
        let theme = Theme::for_appearance(window.appearance());
        let mut page = div().flex().flex_col().gap(px(28.));
        if let Some(error) = &self.infra_error {
            page = page.child(note(error.clone(), theme));
        }
        match &self.infra {
            Some(infra) => {
                let database = if external_storage(infra) {
                    "External".to_owned()
                } else {
                    self.database_size.clone().unwrap_or_else(|| {
                        if self.usage_busy && self.usage.is_none() {
                            "Measuring…"
                        } else {
                            "Not measured"
                        }
                        .to_owned()
                    })
                };
                let files = self
                    .usage
                    .as_ref()
                    .and_then(|usage| {
                        let bytes = usage.local_files.bytes?;
                        Some(format!(
                            "{}{}",
                            if usage.local_files.complete {
                                ""
                            } else {
                                "At least "
                            },
                            size(bytes)
                        ))
                    })
                    .unwrap_or_else(|| "Not measured".to_owned());
                let saved = self
                    .usage
                    .as_ref()
                    .map(|usage| match usage.saved_bytes.bytes {
                        Some(bytes) => format!("{} · {}", usage.saved_count, size(bytes)),
                        None => usage.saved_count.to_string(),
                    })
                    .unwrap_or_else(|| "Not measured".to_owned());
                let memory = if infra.vector_kind == "edge" {
                    "On this machine"
                } else {
                    "Unsupported"
                };
                let mut rows = card(theme)
                    .child(storage_fact(
                        "Database",
                        icons::KIT_DATABASE,
                        database,
                        false,
                        false,
                        theme,
                    ))
                    .child(storage_fact(
                        "Files",
                        icons::LU_FILE_CODE,
                        files,
                        false,
                        false,
                        theme,
                    ))
                    .child(storage_fact(
                        "Saved items",
                        icons::KIT_IMAGE,
                        saved,
                        false,
                        false,
                        theme,
                    ))
                    .child(storage_fact(
                        "Attachments",
                        icons::KIT_FOLDER,
                        infra.storage_path.clone(),
                        true,
                        false,
                        theme,
                    ));
                let history = self
                    .usage
                    .as_ref()
                    .map(|usage| usage.retention.usage_cache_days);
                rows = rows.child(storage_fact(
                    "Memory index",
                    icons::KIT_BRAIN,
                    memory.to_owned(),
                    false,
                    false,
                    theme,
                ));
                // Usage history opens the measuring, retention and cleanup controls.
                rows = rows.child(
                    div()
                        .id("storage-details")
                        .cursor_pointer()
                        .hover(move |row| row.bg(theme.hover))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.details = !this.details;
                            cx.notify();
                        }))
                        .child(storage_fact(
                            "Usage history",
                            icons::KIT_ACTIVITY,
                            history.map_or_else(
                                || "Not measured".to_owned(),
                                |days| format!("{days} days"),
                            ),
                            false,
                            true,
                            theme,
                        )),
                );
                if external_storage(infra) {
                    page = page.child(alert(
                        "This machine uses an external database. It can't be managed here."
                            .to_owned(),
                        theme,
                    ));
                }
                page = page.child(group("Storage", rows));
            }
            None if self.infra_busy => page = page.child(crate::motion::loading("Loading", theme)),
            None => {}
        }
        if !self.details {
            if let Some(error) = &self.usage_error {
                page = page.child(note(error.clone(), theme));
            }
        }
        if self.details {
            if let Some(infra) = &self.infra {
                page = page.child(self.storage_view(infra, theme));
            }
            page = page.child(self.usage_view(cx, theme));
        }
        if let Some(message) = &self.message {
            page = page.child(note(message.clone(), theme));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn storage_sizes_use_readable_units_without_losing_small_values() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1 KB");
        assert_eq!(size(1536), "2 KB");
        assert_eq!(size(1_114_112), "1.1 MB");
    }
}
