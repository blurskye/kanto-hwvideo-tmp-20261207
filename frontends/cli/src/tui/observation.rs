//! Read-only exact-run snapshot handoff into the existing retained owner.
//! There is no execution/retry owner or second transcript projection here.
use super::events::RunTicket;
use kanto_contracts::{
    conversations::transcript::{TranscriptPage, TranscriptRequest, PAGE_SIZE},
    runs::ActiveAgentRun,
};

#[derive(Debug)]
pub(crate) struct RunSnapshot {
    pub ticket: RunTicket,
    /// Captured retained projection cursor, not a newly observed event count.
    applied_cursor: i64,
    pub run: ActiveAgentRun,
    pub history: TranscriptPage,
}
impl RunSnapshot {
    pub(super) fn transcript_request(
        ticket: &RunTicket,
        applied_cursor: i64,
        run: &ActiveAgentRun,
    ) -> anyhow::Result<TranscriptRequest> {
        anyhow::ensure!(
            !ticket.run_id.is_empty()
                && ticket.chat_id > 0
                && ticket.accepted_sequence >= 0
                && applied_cursor >= ticket.accepted_sequence
                && run.run_id == ticket.run_id
                && run.chat_id == ticket.chat_id
                && run.snapshot_sequence >= applied_cursor
                && run.transcript_message_id >= 0
                && (0..=run.snapshot_sequence).contains(&run.replay_after),
            "Couldn't load the run. Nothing was sent again."
        );
        Ok(TranscriptRequest {
            chat_id: ticket.chat_id,
            before: None,
            through: run.transcript_message_id,
            limit: PAGE_SIZE,
        })
    }

    pub(super) fn validate(&self) -> anyhow::Result<()> {
        let request = Self::transcript_request(&self.ticket, self.applied_cursor, &self.run)?;
        anyhow::ensure!(
            super::sessions::valid_transcript_page(&request, &self.history),
            "Couldn't load the run. Nothing was sent again."
        );
        Ok(())
    }

    pub(super) fn new(
        ticket: RunTicket,
        applied_cursor: i64,
        run: ActiveAgentRun,
        history: TranscriptPage,
    ) -> anyhow::Result<Self> {
        let snapshot = Self {
            ticket,
            applied_cursor,
            run,
            history,
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub(super) fn applied_cursor(&self) -> i64 {
        self.applied_cursor
    }
}

#[derive(Debug)]
pub(crate) struct RunResume {
    pub ticket: RunTicket,
    pub after_sequence: i64,
    pub replay_through: i64,
}
impl RunResume {
    pub(crate) fn valid_for(&self, run: &ActiveAgentRun) -> bool {
        self.ticket.run_id == run.run_id
            && self.ticket.chat_id == run.chat_id
            && self.ticket.accepted_sequence == run.snapshot_sequence
            && self.after_sequence == run.replay_after
            && self.replay_through == run.snapshot_sequence
    }
}

impl super::TuiApp {
    pub(super) fn install_run_observation(
        &mut self,
        owner: &super::events::RequestOwner,
        snapshot: RunSnapshot,
    ) -> anyhow::Result<RunResume> {
        snapshot.validate()?;
        let resume = self.sessions.install_run_observation(
            owner,
            &snapshot.ticket,
            snapshot.applied_cursor,
            |chat| {
                let (resume, limit) = chat.transcript.transcript.install_observation(&snapshot)?;
                chat.transcript.through = snapshot.run.transcript_message_id;
                // Re-traverse from the new tail to cover any intervening pages;
                // known canonical IDs upsert in place. Keeping the older cursor
                // could silently skip a newly committed middle page. No retained
                // row/reading anchor is discarded by this keyset read frontier.
                chat.transcript.next_before = snapshot.history.next_before;
                for entry in &snapshot.history.entries {
                    let id = chat.transcript.transcript.upsert_entry(entry.clone())?;
                    chat.transcript.content.insert(entry.message.id, id);
                }
                if let Some((message, notice)) = limit {
                    if let Some(&id) = chat.transcript.content.get(&message) {
                        chat.transcript.transcript.usage_limits.insert(id, notice);
                    }
                }
                chat.chat_project = snapshot.history.project.clone();
                super::refresh_inspector(&mut chat.transcript);
                if chat
                    .run()
                    .is_none_or(|run| run.ending.is_none_or(|ending| !ending.is_durable()))
                {
                    chat.transcript.running = snapshot.run.status.is_active();
                    chat.transcript.status = if snapshot.run.status.is_active() {
                        if chat.transcript.cancel_requested {
                            "Stopping…".into()
                        } else {
                            "Following the run".into()
                        }
                    } else {
                        "Finishing…".into()
                    };
                }
                Ok(resume)
            },
        )?;
        self.refresh_run_todos(owner, &resume.ticket, resume.ticket.accepted_sequence);
        Ok(resume)
    }

    pub(super) fn refresh_run_todos(
        &self,
        owner: &super::events::RequestOwner,
        ticket: &RunTicket,
        through: i64,
    ) {
        if let Some(runtime) = &self.state.runtime {
            use kanto_client::conversations::ConversationConnection;
            let owner = owner.clone();
            let ticket = ticket.clone();
            let sender = self.sender.clone();
            runtime.spawn(async move {
                match owner.session.connection().load_todos(ticket.chat_id).await {
                    Ok(todos) => {
                        let _ = sender.send(super::Completion::RunTodos {
                            owner,
                            ticket,
                            through,
                            todos,
                        });
                    }
                    Err(error) => log::debug!("{error} (reading the run's todos)"),
                }
            });
        }
    }

    pub(super) fn run_todos_reply(
        &mut self,
        owner: &super::events::RequestOwner,
        ticket: &RunTicket,
        through: i64,
        todos: Vec<kanto_contracts::todos::Todo>,
    ) {
        self.sessions.with_request(owner, |chat| {
            // A later live update may already have changed the list.
            if chat.run().is_some_and(|run| &run.ticket == ticket) {
                chat.transcript.transcript.load_run_todos(through, todos);
            }
        });
    }
}
