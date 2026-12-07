//! Durable bot roster and create/edit draft state owned by the bots feature.

#[derive(Clone, PartialEq)]
pub(crate) struct BotDraft {
    pub(crate) name: String,
    pub(crate) icon: String,
    /// Stored with the bot so an edit keeps it; nothing draws it.
    pub(crate) avatar_seed: String,
    pub(crate) instructions: String,
    pub(crate) agent_id: String,
    pub(crate) model_selection: Option<kanto_contracts::providers::pools::ModelSelection>,
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) thinking_variant: String,
    /// Where the bot runs. The phone page has no engine picker, so its edits keep the saved one.
    pub(crate) engine: kanto_contracts::bots::EngineConfig,
    pub(crate) ask_first: Vec<kanto_contracts::bots::BotScope>,
    pub(crate) tag: Option<String>,
    pub(crate) browser: bool,
    /// Which projects the bot may use. Only the wide page edits them.
    pub(crate) projects: kanto_contracts::bots::BotProjects,
    /// Captured when this editor opens, never taken from a refreshed roster.
    pub(crate) revision: Option<i64>,
    /// Saved secret names the bot may use; never values. Only the wide page edits them.
    pub(crate) secrets: Vec<kanto_contracts::bots::SecretGrant>,
    pub(crate) memory: Option<kanto_contracts::memory::MemoryLayers>,
}

impl Default for BotDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            icon: String::new(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: String::new(),
            model_selection: None,
            provider: String::new(),
            model: String::new(),
            thinking_variant: String::new(),
            engine: Default::default(),
            ask_first: Vec::new(),
            tag: None,
            browser: false,
            projects: Default::default(),
            revision: None,
            secrets: Vec::new(),
            memory: None,
        }
    }
}

impl BotDraft {
    pub(crate) fn from_bot(bot: &kanto_contracts::bots::Bot) -> Self {
        Self {
            name: bot.name.clone(),
            icon: bot.icon.clone(),
            avatar_seed: bot.avatar_seed.clone(),
            instructions: bot.instructions.clone(),
            agent_id: bot.agent_id.clone(),
            model_selection: bot.model_selection.clone(),
            provider: bot.provider.clone(),
            model: bot.model.clone(),
            thinking_variant: bot.thinking_variant.clone(),
            engine: bot.engine.clone(),
            ask_first: bot.ask_first.clone(),
            tag: bot.tag.clone(),
            browser: bot.browser,
            projects: bot.projects.clone(),
            revision: Some(bot.revision),
            secrets: bot.secrets.clone(),
            memory: Some(bot.memory),
        }
    }
    pub(crate) fn set_command_ask(&mut self, ask: bool) {
        use kanto_contracts::bots::BotScope;
        if ask {
            if !self.ask_first.contains(&BotScope::Commands) {
                self.ask_first.push(BotScope::Commands);
            }
        } else {
            self.ask_first.retain(|scope| *scope != BotScope::Commands);
        }
    }

    pub(crate) fn update_request(&self, id: String) -> Option<kanto_contracts::bots::UpdateBot> {
        Some(kanto_contracts::bots::UpdateBot {
            id,
            expected_revision: self.revision?,
            draft: self.request(),
        })
    }
    pub(crate) fn request(&self) -> kanto_contracts::bots::NewBot {
        kanto_contracts::bots::NewBot {
            id: None,
            name: self.name.clone(),
            icon: self.icon.clone(),
            avatar_seed: self.avatar_seed.clone(),
            instructions: self.instructions.clone(),
            agent_id: self.agent_id.clone(),
            model_selection: self.model_selection.clone(),
            provider: self.provider.clone(),
            model: self.model.clone(),
            thinking_variant: self.thinking_variant.clone(),
            engine: self.engine.clone(),
            ask_first: self.ask_first.clone(),
            secrets: self.secrets.clone(),
            memory: self.memory,
            tag: self.tag.clone(),
            browser: self.browser,
            projects: self.projects.clone(),
        }
    }
}

/// Durable teammates: who works, independent of any single thread.
#[derive(Clone, PartialEq, Default)]
pub(crate) struct BotStore {
    pub(crate) items: Vec<kanto_contracts::bots::Bot>,
    pub(crate) loading: bool,
    pub(crate) loaded: bool,
    /// A new bot is being added.
    pub(crate) saving: bool,
    /// An open bot is saving as you go; edits keep coming meanwhile.
    pub(crate) autosaving: bool,
    /// Something changed while that save was out: save again when it lands.
    pub(crate) resave: bool,
    pub(crate) reloading: bool,
    pub(crate) deleting: Vec<String>,
    pub(crate) read_failed: bool,
    /// The sidebar revision (`Live::sidebar`) the list was last read at.
    pub(crate) read_revision: u64,
    pub(crate) save_conflict: bool,
    pub(crate) draft: BotDraft,
    /// A new editing intent disposes old native photo-picker callbacks.
    pub(crate) draft_epoch: u64,
    /// The bot being edited; `None` while creating.
    pub(crate) editing: Option<String>,
    /// The wide layout's Settings page holds the draft (`settings/bots/<id>`).
    /// The phone's page uses the CreateBot modal instead.
    pub(crate) page_open: bool,
    /// The latest sidebar lookup, separate from the draft's bot binding.
    pub(crate) open_thread_task: Option<dioxus::core::Task>,
    /// The bot a not-yet-created chat will belong to.
    pub(crate) pending_chat_bot: Option<String>,
}

impl BotStore {
    pub(crate) fn by_id(&self, id: &str) -> Option<&kanto_contracts::bots::Bot> {
        self.items.iter().find(|bot| bot.id == id)
    }
    pub(crate) fn pending(&self) -> Option<&kanto_contracts::bots::Bot> {
        self.pending_chat_bot
            .as_deref()
            .and_then(|id| self.by_id(id))
    }
}
