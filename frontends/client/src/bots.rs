use crate::connection::ClientError;
use kanto_contracts::bots::{
    Bot, BotBelongings, BotChange, BotChangeTarget, BotContext, BotMerge, NewBot, UpdateBot,
};
use std::future::Future;
pub trait BotConnection {
    fn answer_bot_ask(
        &self,
        id: String,
        allow: bool,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn bots(&self) -> impl Future<Output = Result<Vec<Bot>, ClientError>>;
    /// When the owner last wrote to each bot, newest first. Bots never written to are absent.
    fn bot_activity(
        &self,
    ) -> impl Future<Output = Result<Vec<kanto_contracts::bots::BotActivity>, ClientError>>;
    fn create_bot(&self, draft: NewBot) -> impl Future<Output = Result<Bot, ClientError>>;
    fn update_bot(&self, request: UpdateBot) -> impl Future<Output = Result<Bot, ClientError>>;
    /// Read the saved bot's effective context without running it.
    fn bot_context(&self, id: String) -> impl Future<Output = Result<BotContext, ClientError>>;
    fn bot_made_projects(
        &self,
        id: String,
    ) -> impl Future<Output = Result<Vec<String>, ClientError>>;
    fn bot_belongings(
        &self,
        id: String,
    ) -> impl Future<Output = Result<BotBelongings, ClientError>>;
    fn delete_bot(&self, id: String) -> impl Future<Output = Result<(), ClientError>>;
    fn delete_bot_with_projects(
        &self,
        id: String,
        projects: kanto_contracts::bots::BotProjectDeletion,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn bot_started_chats(
        &self,
        id: String,
        before: Option<i64>,
    ) -> impl Future<Output = Result<kanto_contracts::bots::BotStartedChats, ClientError>>;
    fn bot_thread(&self, id: String) -> impl Future<Output = Result<Option<i64>, ClientError>>;
    /// What the bot did lately, newest first. Pass the previous page's `next` as `before`.
    fn bot_events(
        &self,
        id: String,
        before: Option<kanto_contracts::bots::BotEventCursor>,
    ) -> impl Future<Output = Result<kanto_contracts::bots::BotEvents, ClientError>>;
    /// What one bot left in its copies: one row per project copy that differs.
    fn bot_copy_changes(
        &self,
        id: String,
    ) -> impl Future<Output = Result<Vec<BotChange>, ClientError>>;
    /// Bot copies that differ from their project.
    fn bot_hook_count(&self, id: String) -> impl Future<Output = Result<u64, ClientError>>;
    fn bot_changes(&self) -> impl Future<Output = Result<Vec<BotChange>, ClientError>>;
    fn review_bot_changes(
        &self,
        target: BotChangeTarget,
    ) -> impl Future<Output = Result<kanto_contracts::bots::BotChangeReview, ClientError>>;
    fn bot_change_file(
        &self,
        request: kanto_contracts::bots::BotChangeFileRequest,
    ) -> impl Future<Output = Result<kanto_contracts::bots::BotChangeFile, ClientError>>;
    fn discard_bot_changes(
        &self,
        target: BotChangeTarget,
        expected_revision: Option<String>,
    ) -> impl Future<Output = Result<(), ClientError>>;
    /// Merges the copy and reports whether cleanup failed.
    fn merge_bot_changes(
        &self,
        target: BotChangeTarget,
    ) -> impl Future<Output = Result<BotMerge, ClientError>>;

    /// Put another bot in a chat. Returns the chat's bot ids, lead first.
    fn add_chat_bot(
        &self,
        chat_id: i64,
        bot_id: String,
    ) -> impl Future<Output = Result<Vec<String>, ClientError>>;
    /// Take a bot out of a chat. Returns the chat's bot ids afterwards.
    fn remove_chat_bot(
        &self,
        chat_id: i64,
        bot_id: String,
    ) -> impl Future<Output = Result<Vec<String>, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use kanto_contracts::bots::{BotCursor, BotPage};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> BotConnection for ServiceConnection<T> {
    async fn answer_bot_ask(&self, id: String, allow: bool) -> Result<(), ClientError> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(ClientError::InvalidRequest);
        }
        self.json(&format!("/api/bots/asks/{id}"), json!({ "allow": allow }))
            .await
    }
    async fn bots(&self) -> Result<Vec<Bot>, ClientError> {
        let mut bots = Vec::new();
        let mut after: Option<BotCursor> = None;
        loop {
            let page: BotPage = self
                .json("/api/bots/list", json!({ "after": after }))
                .await?;
            if let Some(next) = &page.next {
                let cursor = (next.created_at, &next.id);
                if page
                    .bots
                    .last()
                    .is_none_or(|bot| (bot.created_at, &bot.id) != cursor)
                    || after
                        .as_ref()
                        .is_some_and(|prev| (prev.created_at, &prev.id) <= cursor)
                {
                    return Err(ClientError::InvalidResponse);
                }
            }
            bots.extend(page.bots);
            after = page.next;
            if after.is_none() {
                return Ok(bots);
            }
        }
    }
    async fn bot_activity(&self) -> Result<Vec<kanto_contracts::bots::BotActivity>, ClientError> {
        let activity: Vec<kanto_contracts::bots::BotActivity> =
            self.json("/api/bots/activity", json!({})).await?;
        let mut seen = std::collections::HashSet::new();
        if activity
            .iter()
            .any(|row| row.bot_id.is_empty() || !seen.insert(row.bot_id.as_str()))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(activity)
    }
    async fn create_bot(&self, draft: NewBot) -> Result<Bot, ClientError> {
        let mut bot: Bot = self
            .json("/api/bots/create", json!({ "draft": draft }))
            .await?;
        if bot.id.is_empty() || bot.revision != 1 || bot.model_selection != draft.model_selection {
            return Err(ClientError::InvalidResponse);
        }
        kanto_platform::avatar::clear_invalid(&mut bot.icon);
        Ok(bot)
    }
    async fn update_bot(&self, request: UpdateBot) -> Result<Bot, ClientError> {
        let revision = request
            .expected_revision
            .checked_add(1)
            .filter(|_| request.expected_revision > 0)
            .ok_or(ClientError::InvalidRequest)?;
        let mut bot: Bot = self
            .json("/api/bots/update", json!({ "request": request }))
            .await?;
        if bot.id != request.id
            || bot.revision != revision
            || bot.model_selection != request.draft.model_selection
        {
            return Err(ClientError::InvalidResponse);
        }
        kanto_platform::avatar::clear_invalid(&mut bot.icon);
        Ok(bot)
    }
    async fn bot_context(&self, id: String) -> Result<BotContext, ClientError> {
        let context: BotContext = self
            .json("/api/bots/context", serde_json::json!({"id": id}))
            .await?;
        if context.id != id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(context)
    }

    async fn bot_made_projects(&self, id: String) -> Result<Vec<String>, ClientError> {
        self.json("/api/bots/projects/made", json!({"id":id})).await
    }
    async fn bot_belongings(&self, id: String) -> Result<BotBelongings, ClientError> {
        self.json("/api/bots/belongings", json!({ "id": id })).await
    }

    async fn delete_bot(&self, id: String) -> Result<(), ClientError> {
        self.json("/api/bots/delete", json!({ "id": id })).await
    }
    async fn delete_bot_with_projects(
        &self,
        id: String,
        projects: kanto_contracts::bots::BotProjectDeletion,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/bots/delete",
            json!({ "id": id, "projects": projects }),
        )
        .await
    }
    async fn bot_started_chats(
        &self,
        id: String,
        before: Option<i64>,
    ) -> Result<kanto_contracts::bots::BotStartedChats, ClientError> {
        self.json("/api/bots/chats", json!({ "id": id, "before": before }))
            .await
    }
    async fn bot_thread(&self, id: String) -> Result<Option<i64>, ClientError> {
        self.json("/api/bots/thread", json!({ "id": id })).await
    }
    async fn bot_hook_count(&self, id: String) -> Result<u64, ClientError> {
        self.json("/api/bots/hooks/count", serde_json::json!({"id":id}))
            .await
    }
    async fn bot_events(
        &self,
        id: String,
        before: Option<kanto_contracts::bots::BotEventCursor>,
    ) -> Result<kanto_contracts::bots::BotEvents, ClientError> {
        let page: kanto_contracts::bots::BotEvents = self
            .json("/api/bots/events", json!({ "id": id, "before": before }))
            .await?;
        let newest_first = page
            .events
            .windows(2)
            .all(|pair| (pair[0].at, pair[0].id.as_str()) > (pair[1].at, pair[1].id.as_str()));
        let cursor_is_last = page.next.as_ref().is_none_or(|next| {
            page.events
                .last()
                .is_some_and(|last| last.at == next.at && last.id == next.id)
        });
        if !newest_first || !cursor_is_last {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn bot_copy_changes(&self, id: String) -> Result<Vec<BotChange>, ClientError> {
        let changes: Vec<BotChange> = self
            .json("/api/bots/changes/of", json!({ "id": id }))
            .await?;
        if changes.iter().any(|change| change.bot_id != id) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(changes)
    }
    async fn bot_changes(&self) -> Result<Vec<BotChange>, ClientError> {
        self.json("/api/bots/changes/list", json!({})).await
    }
    async fn review_bot_changes(
        &self,
        target: BotChangeTarget,
    ) -> Result<kanto_contracts::bots::BotChangeReview, ClientError> {
        self.json(
            "/api/bots/changes/review",
            serde_json::json!({"target":target}),
        )
        .await
    }
    async fn bot_change_file(
        &self,
        request: kanto_contracts::bots::BotChangeFileRequest,
    ) -> Result<kanto_contracts::bots::BotChangeFile, ClientError> {
        let response: kanto_contracts::bots::BotChangeFile = self
            .json(
                "/api/bots/changes/file",
                serde_json::json!({"request":request}),
            )
            .await?;
        if response.path != request.path {
            return Err(ClientError::InvalidResponse);
        }
        Ok(response)
    }
    async fn discard_bot_changes(
        &self,
        target: BotChangeTarget,
        expected_revision: Option<String>,
    ) -> Result<(), ClientError> {
        if let Some(expected_revision) = expected_revision {
            self.json(
                "/api/bots/changes/discard-reviewed",
                json!({ "target": target, "expected_revision": expected_revision }),
            )
            .await
        } else {
            self.json("/api/bots/changes/discard", json!({ "target": target }))
                .await
        }
    }
    async fn merge_bot_changes(&self, target: BotChangeTarget) -> Result<BotMerge, ClientError> {
        self.json("/api/bots/changes/merge", json!({ "target": target }))
            .await
    }

    async fn add_chat_bot(&self, chat_id: i64, bot_id: String) -> Result<Vec<String>, ClientError> {
        self.json(
            "/api/chats/bots/add",
            json!({ "chat_id": chat_id, "bot_id": bot_id }),
        )
        .await
    }
    async fn remove_chat_bot(
        &self,
        chat_id: i64,
        bot_id: String,
    ) -> Result<Vec<String>, ClientError> {
        self.json(
            "/api/chats/bots/remove",
            json!({ "chat_id": chat_id, "bot_id": bot_id }),
        )
        .await
    }
}

#[cfg(all(
    test,
    any(
        feature = "native-client",
        feature = "browser-client",
        feature = "iroh-client",
        feature = "in-process-client"
    )
))]
mod tests;
