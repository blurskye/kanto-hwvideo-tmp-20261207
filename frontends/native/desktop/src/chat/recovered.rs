//! Recovered drafts (mock RecoveredDrafts.svelte): drafts whose save lost, which the daemon kept.
//! One goes back into an empty New chat and nothing is sent. Eight a page, newest first; the
//! entry beside the composer's branch shows while any wait.

use super::ChatView;
use crate::net;
use crate::settings::layout::{danger_button, outline_button};
use crate::theme::{px, Theme};
use gpui::{div, prelude::*, AnyElement, ClickEvent, Context, FontWeight, Window};
use kanto_client::conversations::drafts::ComposerDraftConnection;
use kanto_contracts::conversations::drafts::{RecoveredDraft, RecoveredDraftPage};

const TITLE: &str = "Recovered drafts";
const DESCRIPTION: &str =
    "Put a draft back into an empty New chat. Pick its project and files again. Nothing is sent.";
const NOT_EMPTY: &str = "Open an empty New chat first.";
const RECOVERED: &str = "Draft recovered.";
const READ_FAILED: &str = "Couldn't load recovered drafts.";
const DISCARD_FAILED: &str = "Couldn't discard the draft.";
/// A draft a send may have taken already (RecoveredDraft.interrupted).
const MAYBE_SENT: &str =
    "This may have been sent already. Check the chat before you send it again.";
/// The daemon's page size.
const PAGE: usize = 8;

/// The open dialog: the page shown, the way back, and the confirmation over it.
#[derive(Default)]
pub(super) struct Recovery {
    /// The cursors of the pages before this one, for Previous.
    back: Vec<Option<i64>>,
    /// This page's cursor: None is the newest page.
    at: Option<i64>,
    page: Option<RecoveredDraftPage>,
    /// Recover text found the chat not empty.
    notice: bool,
    /// The draft Discard copy… asks about.
    confirming: Option<i64>,
    /// The draft whose text was just copied, and whether it was the sent text.
    copied: Option<(i64, bool)>,
    discarding: bool,
}

impl Recovery {
    /// Where this page starts in the whole list.
    fn start(&self) -> usize {
        self.back.len() * PAGE
    }
}

/// "9–16 of 20", as the mock's pagination says it.
fn range_words(start: usize, shown: usize, total: u64) -> String {
    format!("{}–{} of {total}", start + 1, start + shown)
}

impl ChatView {
    /// How many recovered drafts wait, for the entry beside the branch. Quiet on failure.
    pub(super) fn read_recovered(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move { connection.recovered_drafts(None).await });
        self.recovery_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.recovery_read = None;
                if let Ok(page) = result {
                    chat.set_recovered(page.total, cx);
                }
            })
            .ok();
        }));
    }

    fn set_recovered(&mut self, total: u64, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.set_recovered(total, cx));
    }

    pub(super) fn open_recovery(&mut self, cx: &mut Context<Self>) {
        self.recovery = Some(Recovery::default());
        // A draft names its chat's model as the picker does.
        if self.model_catalog == super::ModelCatalogStatus::Idle {
            self.load_models(cx);
        }
        self.read_recovery_page(None, cx);
        cx.notify();
    }

    fn read_recovery_page(&mut self, cursor: Option<i64>, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            net::retry_read(|| connection.recovered_drafts(cursor)).await
        });
        self.recovery_read = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                chat.recovery_read = None;
                let Some(recovery) = chat.recovery.as_mut() else {
                    return;
                };
                match result {
                    Ok(page) => {
                        let total = page.total;
                        // A discard emptied the last page: the one before it shows.
                        if page.drafts.is_empty() && !recovery.back.is_empty() {
                            let previous = recovery.back.pop().flatten();
                            recovery.at = previous;
                            chat.read_recovery_page(previous, cx);
                        } else {
                            recovery.at = cursor;
                            recovery.page = Some(page);
                        }
                        chat.set_recovered(total, cx);
                    }
                    Err(_) => {
                        // Nothing to show yet: the dialog goes, with one toast.
                        if recovery.page.is_none() {
                            chat.recovery = None;
                        }
                        crate::toast::show(READ_FAILED, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn recovery_next(&mut self, cx: &mut Context<Self>) {
        let Some(recovery) = self.recovery.as_mut() else {
            return;
        };
        let Some(next) = recovery.page.as_ref().and_then(|page| page.next) else {
            return;
        };
        recovery.back.push(recovery.at);
        recovery.notice = false;
        self.read_recovery_page(Some(next), cx);
    }

    fn recovery_previous(&mut self, cx: &mut Context<Self>) {
        let Some(recovery) = self.recovery.as_mut() else {
            return;
        };
        let Some(previous) = recovery.back.pop() else {
            return;
        };
        recovery.notice = false;
        self.read_recovery_page(previous, cx);
    }

    /// Escape, the backdrop and the close button: the confirmation first, then the dialog.
    fn close_recovery(chat: &mut Self, cx: &mut Context<Self>) {
        match chat.recovery.as_mut() {
            Some(recovery) if recovery.confirming.is_some() => recovery.confirming = None,
            _ => {
                chat.recovery = None;
                chat.recovery_read = None;
            }
        }
        cx.notify();
    }

    /// Recover text: only into an empty New chat. The draft's copy goes once it is back.
    fn recover_draft(&mut self, draft: &RecoveredDraft, cx: &mut Context<Self>) {
        let empty = self.chat_id.is_none()
            && self.rows.is_empty()
            && self.chips().is_empty()
            && self.composer.read(cx).text(cx).is_empty();
        if !empty {
            if let Some(recovery) = self.recovery.as_mut() {
                recovery.notice = true;
            }
            cx.notify();
            return;
        }
        let text = draft.text.clone();
        self.composer
            .update(cx, |composer, cx| composer.set_text(&text, cx));
        self.set_draft_text(0, text, cx);
        self.recovery = None;
        crate::toast::show(RECOVERED, cx);
        self.discard_recovered(draft.id, false, cx);
        self.sync_composer(cx);
        cx.notify();
    }

    /// Drops a draft's copy. From the confirmation a failure says so; after Recover text it is
    /// quiet, since the text is back either way.
    fn discard_recovered(&mut self, id: i64, confirmed: bool, cx: &mut Context<Self>) {
        if let Some(recovery) = self.recovery.as_mut() {
            recovery.discarding = true;
        }
        let connection = self.session.connection.clone();
        let request = net::spawn(
            cx,
            async move { connection.discard_recovered_draft(id).await },
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if let Some(recovery) = chat.recovery.as_mut() {
                    recovery.discarding = false;
                    recovery.confirming = None;
                    let at = recovery.at;
                    if result.is_ok() {
                        chat.read_recovery_page(at, cx);
                    }
                }
                match result {
                    Ok(()) => chat.read_recovered(cx),
                    Err(_) if confirmed => crate::toast::show(DISCARD_FAILED, cx),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Copies the draft's text, or with `sent` what a send took when it differs.
    fn copy_recovered(&mut self, draft: &RecoveredDraft, sent: bool, cx: &mut Context<Self>) {
        let text = match (sent, &draft.unconfirmed_text) {
            (true, Some(text)) => text.clone(),
            _ => draft.text.clone(),
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        if let Some(recovery) = self.recovery.as_mut() {
            recovery.copied = Some((draft.id, sent));
        }
        cx.notify();
    }

    /// The draft's model by the name the picker lists it under, else its id.
    fn recovered_model(&self, draft: &RecoveredDraft) -> Option<String> {
        let id = draft.model_id.as_deref().filter(|id| !id.is_empty())?;
        let listed = self
            .model_sources
            .values()
            .flat_map(|source| source.models.values().flatten())
            .find(|choice| choice.id == id && !choice.label.trim().is_empty())
            .map(|choice| choice.label.clone());
        Some(listed.unwrap_or_else(|| self.model_name(id)))
    }

    /// The draft's project, by the name the picker lists it under.
    fn recovered_project(&self, draft: &RecoveredDraft) -> Option<String> {
        let id = draft.project_id?;
        self.projects
            .as_ref()?
            .iter()
            .find(|project| project.record_id == Some(id))
            .map(|project| project.label.clone())
    }

    fn recovered_row(
        &self,
        index: usize,
        draft: &RecoveredDraft,
        copied: Option<bool>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = draft
            .chat_title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "New chat".to_owned());
        let has_text = !draft.text.is_empty();
        let recover = {
            let draft = draft.clone();
            outline_button(("recovered-recover", index), "Recover text", theme)
                .when(!has_text, |button| button.opacity(0.5).cursor_default())
                .when(has_text, |button| {
                    button.on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                        chat.recover_draft(&draft, cx)
                    }))
                })
        };
        // The mock's labelled copy buttons: the draft, and what a send took when it differs.
        let copy_button =
            |sent: bool, label: &'static str| {
                let draft = draft.clone();
                let done = copied == Some(sent);
                crate::settings::layout::icon_button(
                    ("recovered-copy", index * 2 + usize::from(sent)),
                    if done {
                        crate::icons::KIT_CHECK
                    } else {
                        crate::icons::KIT_COPY
                    },
                    if done { "Text copied" } else { label },
                    theme,
                )
                .on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                    chat.copy_recovered(&draft, sent, cx)
                }))
            };
        let copy = copy_button(false, "Copy recovery text");
        let copy_sent = draft
            .unconfirmed_text
            .is_some()
            .then(|| copy_button(true, "Copy the sent text"));
        // "Project · model", as the mock's context line.
        let context = [self.recovered_project(draft), self.recovered_model(draft)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let id = draft.id;
        let discard = danger_button(("recovered-discard", index), "Discard copy…", theme).on_click(
            cx.listener(move |chat, _: &ClickEvent, _, cx| {
                if let Some(recovery) = chat.recovery.as_mut() {
                    recovery.confirming = Some(id);
                }
                cx.notify();
            }),
        );
        div()
            .border_t_1()
            .border_color(theme.line)
            .py(px(12.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(title),
            )
            .when(!context.is_empty(), |row| {
                row.child(
                    div()
                        .my(px(4.))
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(context),
                )
            })
            .when(draft.interrupted, |row| {
                row.child(
                    div()
                        .mt(px(4.))
                        .text_size(px(12.))
                        .text_color(theme.secondary)
                        .child(MAYBE_SENT),
                )
            })
            .child(
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(recover)
                    .child(copy)
                    .children(copy_sent)
                    .child(discard),
            )
            .into_any_element()
    }

    /// The mock's alertdialog over the list: Discard recovered draft?
    fn recovery_confirm(&self, id: i64, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let busy = self
            .recovery
            .as_ref()
            .is_some_and(|recovery| recovery.discarding);
        let card = div()
            .id("recovered-confirm")
            .w(px(360.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Discard recovered draft?"),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.secondary)
                    .child("Only this copy is removed. Your chats stay as they are."),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        outline_button("recovered-confirm-cancel", "Cancel", theme).on_click(
                            cx.listener(|chat, _: &ClickEvent, _, cx| {
                                if let Some(recovery) = chat.recovery.as_mut() {
                                    recovery.confirming = None;
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        danger_button("recovered-confirm-discard", "Discard copy", theme)
                            .when(busy, |button| button.opacity(0.5).cursor_default())
                            .when(!busy, |button| {
                                button.on_click(cx.listener(move |chat, _: &ClickEvent, _, cx| {
                                    chat.discard_recovered(id, true, cx)
                                }))
                            }),
                    ),
            );
        div()
            .id("recovered-confirm-layer")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_click(cx.listener(|chat, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(recovery) = chat.recovery.as_mut() {
                    recovery.confirming = None;
                }
                cx.notify();
            }))
            .child(crate::motion::pop(
                "recovered-confirm-enter",
                crate::motion::POP_RISE,
                card,
            ))
            .into_any_element()
    }

    pub(super) fn recovery_dialog(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let recovery = self.recovery.as_ref()?;
        let line = |text: &'static str| {
            div()
                .my(px(12.))
                .text_size(px(12.))
                .line_height(px(19.))
                .text_color(theme.secondary)
                .child(text)
        };
        let mut body = div().flex().flex_col().child(line(DESCRIPTION).mt(px(0.)));
        if recovery.notice {
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(line(NOT_EMPTY))
                    .child(
                        outline_button("recovered-notice-retry", "Retry", theme).on_click(
                            cx.listener(|chat, _: &ClickEvent, _, cx| {
                                if let Some(recovery) = chat.recovery.as_mut() {
                                    recovery.notice = false;
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        if let Some(page) = &recovery.page {
            if page.drafts.is_empty() {
                body = body.child(line("No recovered drafts."));
            }
            for (index, draft) in page.drafts.iter().enumerate() {
                let copied = recovery
                    .copied
                    .and_then(|(id, sent)| (id == draft.id).then_some(sent));
                body = body.child(self.recovered_row(index, draft, copied, theme, cx));
            }
            if page.total > PAGE as u64 {
                let start = recovery.start();
                let first = recovery.back.is_empty();
                let last = page.next.is_none();
                let step = |id: &'static str, label: &'static str, off: bool| {
                    outline_button(id, label, theme)
                        .when(off, |button| button.opacity(0.5).cursor_default())
                };
                body = body.child(
                    div()
                        .pt(px(12.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .text_color(theme.secondary)
                        .child(
                            step("recovered-previous", "Previous", first).when(!first, |b| {
                                b.on_click(cx.listener(|chat, _: &ClickEvent, _, cx| {
                                    chat.recovery_previous(cx)
                                }))
                            }),
                        )
                        .child(range_words(start, page.drafts.len(), page.total))
                        .child(step("recovered-next", "Next", last).when(!last, |b| {
                            b.on_click(
                                cx.listener(|chat, _: &ClickEvent, _, cx| chat.recovery_next(cx)),
                            )
                        })),
                );
            }
        }
        let overlay = recovery
            .confirming
            .map(|id| self.recovery_confirm(id, theme, cx));
        Some(crate::settings::modal::with_overlay(
            TITLE,
            body,
            overlay,
            theme,
            window,
            cx,
            Self::close_recovery,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_say_which_drafts_show_of_how_many() {
        assert_eq!(range_words(0, 8, 20), "1–8 of 20");
        assert_eq!(range_words(16, 4, 20), "17–20 of 20");
        let recovery = Recovery {
            back: vec![None, Some(40)],
            ..Recovery::default()
        };
        assert_eq!(recovery.start(), 16);
    }
}
