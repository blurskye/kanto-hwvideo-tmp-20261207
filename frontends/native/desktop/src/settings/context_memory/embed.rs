//! Turning embeddings on while it knows something asks first: embed what it knows, or start
//! over with nothing learned. A local model shows how far its download is, and a ready local
//! model picked here embeds what it knows, with how far that is.
use super::known::YOURS;
use super::*;
use gpui::AnyElement;
use kanto_contracts::memory::{EmbeddingDownloadProgress, MemoryIndexState, ReembedMemory};

const FORGET_ALL_FAILED: &str = "Couldn't forget what it knows.";

/// "Downloading 42%" once the size of the file on its way is known, else "Downloading".
pub(super) fn download_words(download: Option<&EmbeddingDownloadProgress>) -> String {
    match download.and_then(|download| Some((download.bytes_received, download.bytes_total?))) {
        Some((received, total)) if total > 0 => {
            format!(
                "Downloading {}%",
                (received.saturating_mul(100) / total).min(100)
            )
        }
        _ => "Downloading".to_owned(),
    }
}

/// How much of what it knows is embedded, while some is still waiting; `None` when done.
pub(super) fn embedded_percent(index: &MemoryIndexState) -> Option<u64> {
    let waiting = index.pending + index.leased;
    if waiting == 0 {
        return None;
    }
    let total = waiting + index.committed;
    Some(index.committed.saturating_mul(100) / total)
}

/// The ask's line: how many memories, and the two ways on.
pub(super) fn ask_words(count: u64) -> String {
    let memories = if count == 1 { "memory" } else { "memories" };
    format!(
        "{count} {memories}. Embed them to search by meaning, or start over with nothing learned."
    )
}

impl ContextMemoryPage {
    /// On asks what to do with what it knows, when it knows something; off, or nothing known,
    /// changes at once.
    pub(super) fn toggle_embeddings(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let known = self.known.read(cx);
        if on && known.count.is_some_and(|count| count > 0) {
            self.asking = true;
            return cx.notify();
        }
        self.set_embeddings(on, cx);
    }

    fn close_ask(&mut self, cx: &mut Context<Self>) {
        if !self.forgetting_all {
            self.asking = false;
            cx.notify();
        }
    }

    fn embed_them(&mut self, cx: &mut Context<Self>) {
        self.asking = false;
        self.set_embeddings(true, cx);
    }

    /// Forgets every memory of yours, then turns embeddings on. Bots' and projects' stay.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        if self.forgetting_all {
            return;
        }
        self.forgetting_all = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let mut ids = Vec::new();
                let mut after = None;
                loop {
                    let page = connection
                        .search_memory_facts(Some(YOURS.to_owned()), String::new(), after.clone())
                        .await
                        .map_err(|error| error.to_string())?;
                    ids.extend(
                        page.facts
                            .into_iter()
                            .filter(|fact| fact.scope == YOURS)
                            .map(|fact| fact.id),
                    );
                    if page.next_after.is_none() || page.next_after == after {
                        break;
                    }
                    after = page.next_after;
                }
                for id in ids {
                    connection
                        .forget_scoped_memory(YOURS.to_owned(), id)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            },
            |page, result, cx| {
                page.forgetting_all = false;
                page.asking = false;
                page.known.update(cx, |known, cx| known.reload(cx));
                match result {
                    Ok(()) => page.set_embeddings(true, cx),
                    Err(_) => crate::toast::show(FORGET_ALL_FAILED, cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn ask_dialog(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.asking {
            return None;
        }
        let count = self.known.read(cx).count.unwrap_or(0);
        let footer = super::super::layout::footer()
            .child(
                super::super::layout::danger_button("memory-start-over", "Start over", theme)
                    .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.start_over(cx))),
            )
            .child(
                super::super::layout::primary_action(
                    "memory-embed-them",
                    "Embed them",
                    self.forgetting_all,
                    theme,
                )
                .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                    if !page.forgetting_all {
                        page.embed_them(cx)
                    }
                })),
            );
        Some(super::super::modal::render(
            "Embed what it knows?",
            note(ask_words(count), theme),
            footer,
            theme,
            window,
            cx,
            Self::close_ask,
        ))
    }

    /// Closes the ask, as Escape does.
    pub(super) fn dismiss_ask(&mut self, cx: &mut Context<Self>) -> bool {
        if self.asking && !self.forgetting_all {
            self.asking = false;
            cx.notify();
            return true;
        }
        false
    }

    /// Embeds what it knows with the ready local model just saved, then follows how far it is.
    /// Opened from a chat, that chat's memory; otherwise what it knows everywhere.
    pub(super) fn reembed(&mut self, revision: i64, cx: &mut Context<Self>) {
        let chat_id = self.chat_id;
        let connection = self.session.connection.clone();
        let request = ReembedMemory {
            operation_id: operation_id(),
            revision,
            chat_id,
        };
        run(
            cx,
            async move {
                connection
                    .reembed_context_memory(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| {
                // Quiet on failure: search keeps using what was embedded before.
                if result.is_ok_and(|done| done.queued > 0) {
                    page.check_index(chat_id, cx);
                }
            },
        );
    }

    fn check_index(&mut self, chat_id: Option<i64>, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                retry_read(|| connection.context_memory_index(chat_id))
                    .await
                    .map_err(|error| error.to_string())
            },
            move |page, result, cx| {
                page.embedding = result.ok().as_ref().and_then(embedded_percent);
                if page.embedding.is_some() {
                    page.index_timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SETUP_CHECK).await;
                        let _ = this.update(cx, |page, cx| page.check_index(chat_id, cx));
                    }));
                } else {
                    page.index_timer = None;
                }
                cx.notify();
            },
        );
    }
}

#[cfg(test)]
mod embed_tests {
    use super::*;

    #[test]
    fn a_download_shows_its_percent_only_once_the_size_is_known() {
        let progress = |received, total| EmbeddingDownloadProgress {
            files_completed: 0,
            files_total: 2,
            bytes_received: received,
            bytes_total: total,
        };
        assert_eq!(download_words(None), "Downloading");
        assert_eq!(download_words(Some(&progress(10, None))), "Downloading");
        assert_eq!(download_words(Some(&progress(10, Some(0)))), "Downloading");
        assert_eq!(
            download_words(Some(&progress(42, Some(100)))),
            "Downloading 42%"
        );
        assert_eq!(
            download_words(Some(&progress(150, Some(100)))),
            "Downloading 100%"
        );
    }

    #[test]
    fn embedding_what_it_knows_counts_until_nothing_waits() {
        let index = |pending, leased, committed| MemoryIndexState {
            unknown: 0,
            pending,
            leased,
            failed: 0,
            committed,
        };
        assert_eq!(embedded_percent(&index(3, 1, 4)), Some(50));
        assert_eq!(embedded_percent(&index(0, 0, 8)), None);
    }

    #[test]
    fn the_ask_says_how_many_memories_it_knows() {
        assert_eq!(
            ask_words(12),
            "12 memories. Embed them to search by meaning, or start over with nothing learned."
        );
        assert!(ask_words(1).starts_with("1 memory."));
    }
}
