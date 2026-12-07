//! Ordered transport facts, shared snapshot-tail projection, durable settlement.
//! Losing this reader never stops or settles backend work.
use super::events::RunTicket;
use super::observation::RunSnapshot;
use super::RuntimeEvent;
use crate::connection::Session;
use kanto_client::connection::{RunEvents, Subscription};
use kanto_client::conversations::ConversationConnection;
use kanto_contracts::runs::questions::QuestionStatus;
use kanto_contracts::runs::{AgentEvent, SequencedAgentEvent};
use kanto_frontend_shared::conversations::ending::{ending_from_event, RunEnding};
use kanto_frontend_shared::conversations::replay::{
    unsettled_replay_frames, ReplayLimit, ReplayWindow,
};
use std::collections::HashMap;
use std::sync::mpsc::{SyncSender, TrySendError};

pub(super) async fn forward_stream(
    session: &Session,
    sender: &SyncSender<RuntimeEvent>,
    generation: u64,
    ticket: RunTicket,
    applied_cursor: i64,
) -> anyhow::Result<()> {
    // DISTINCT exact v3 read API, including terminal runs. 404 is Incompatible
    // in the client owner; never fall back to inspect/active/latest/start.
    let run = session
        .run_snapshot(&ticket.run_id)
        .await
        .into_current(session)?;
    let request = RunSnapshot::transcript_request(&ticket, applied_cursor, &run)?;
    let history = session.connection().transcript_page(request).await?;
    let snapshot = RunSnapshot::new(ticket, applied_cursor, run, history)?;
    let expected = snapshot.run.clone();
    let (installed, ready) = tokio::sync::oneshot::channel();
    publish(
        sender,
        RuntimeEvent::RunSnapshot {
            generation,
            snapshot,
            installed,
        },
    )
    .await?;
    // SAME reducer must install canonical history and the coherent projection
    // floor before subscribing. Replaced/stale reader rejection cannot race
    // ahead and project a tail onto a different owner's snapshot.
    let resume = ready
        .await
        .map_err(|_| anyhow::anyhow!("Stopped following the run. Nothing was sent again."))?
        .map_err(anyhow::Error::msg)?;
    anyhow::ensure!(
        resume.valid_for(&expected),
        "The run's updates were out of order. Reconnect to continue."
    );
    let events = session
        .subscribe_run(&resume.ticket.run_id, resume.after_sequence)
        .await
        .into_current(session)?;
    let ending = forward_events(
        SessionRunStream { session, events },
        sender,
        generation,
        resume.ticket,
        resume.after_sequence,
    )
    .await?;
    anyhow::ensure!(
        ending.is_some(),
        "Lost the run's updates before it finished. Reconnect to check on it."
    );
    Ok(())
}

trait RunStream {
    async fn next_event(&mut self) -> anyhow::Result<Option<SequencedAgentEvent>>;
}
struct SessionRunStream<'a, E: RunEvents> {
    session: &'a Session,
    events: Subscription<E>,
}
impl<E: RunEvents> RunStream for SessionRunStream<'_, E> {
    async fn next_event(&mut self) -> anyhow::Result<Option<SequencedAgentEvent>> {
        Ok(self.events.next().await.into_current(self.session)?)
    }
}

/// Keep sequence from the original envelope, including sparse retained replay
/// frames. Shared replay owns the boundary/call semantics, not a second reducer.
pub(super) async fn publish(
    sender: &SyncSender<RuntimeEvent>,
    mut event: RuntimeEvent,
) -> anyhow::Result<()> {
    loop {
        match sender.try_send(event) {
            Ok(()) => return Ok(()),
            // Bounded backpressure retains this exact observation, not a paid
            // retry or a dropped prefix. No thread/lock blocks the executor.
            Err(TrySendError::Full(retained)) => {
                event = retained;
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
            Err(TrySendError::Disconnected(_)) => {
                anyhow::bail!("Stopped following the run. It keeps running.")
            }
        }
    }
}

// Only outstanding prompts need to survive losing the bulk replay window.
#[derive(Default)]
struct ReplayPrompts {
    questions: HashMap<String, SequencedAgentEvent>,
    approvals: HashMap<String, SequencedAgentEvent>,
}

impl ReplayPrompts {
    fn observe(&mut self, frame: &SequencedAgentEvent) {
        match &frame.event {
            AgentEvent::QuestionUpdated { question } => {
                if question.status == QuestionStatus::Pending {
                    self.questions.insert(question.id.clone(), frame.clone());
                } else {
                    self.questions.remove(&question.id);
                }
            }
            AgentEvent::BotAskUpdated { ask, .. } => {
                if ask.answer.is_none() {
                    self.approvals.insert(ask.id.clone(), frame.clone());
                } else {
                    self.approvals.remove(&ask.id);
                }
            }
            AgentEvent::ToolResult { call_id, .. } => {
                self.questions.retain(|_, frame| {
                    !matches!(&frame.event, AgentEvent::QuestionUpdated { question }
                        if &question.tool_call_id == call_id)
                });
                self.approvals.retain(|_, frame| {
                    !matches!(&frame.event, AgentEvent::BotAskUpdated { ask, .. }
                        if ask.call_id.as_ref() == Some(call_id))
                });
            }
            _ => {}
        }
    }
}

async fn forward_replay(
    replay: Option<ReplayWindow>,
    prompts: ReplayPrompts,
    sender: &SyncSender<RuntimeEvent>,
    generation: u64,
    ticket: &RunTicket,
) -> anyhow::Result<()> {
    let mut frames = replay.map_or_else(Vec::new, ReplayWindow::into_frames);
    frames.extend(prompts.questions.into_values());
    frames.extend(prompts.approvals.into_values());
    frames.sort_unstable_by_key(|frame| frame.sequence);
    frames.dedup_by_key(|frame| frame.sequence);
    for frame in unsettled_replay_frames(&frames) {
        publish(
            sender,
            RuntimeEvent::SequencedAgent(generation, ticket.clone(), frame),
        )
        .await?;
    }
    Ok(())
}

async fn forward_events(
    mut stream: impl RunStream,
    sender: &SyncSender<RuntimeEvent>,
    generation: u64,
    ticket: RunTicket,
    after_sequence: i64,
) -> anyhow::Result<Option<RunEnding>> {
    anyhow::ensure!(
        after_sequence >= 0 && after_sequence <= ticket.accepted_sequence,
        "Couldn't replay the run. Reconnect to continue."
    );
    let mut replay = Some(ReplayWindow::default());
    let mut prompts = ReplayPrompts::default();
    let mut in_reasoning = false;
    let mut skipped_reasoning = false;
    let mut cursor = after_sequence;
    let mut replaying = ticket.accepted_sequence > after_sequence;
    while let Some(mut envelope) = stream.next_event().await? {
        // The wire already rejects gaps. Keep this projection check for
        // other RunStream implementations before projecting a replay.
        anyhow::ensure!(
            cursor.checked_add(1) == Some(envelope.sequence),
            "Missed updates after {} (got {}). Reconnect to continue.",
            cursor,
            envelope.sequence
        );
        cursor = envelope.sequence;
        let ending = ending_from_event(&envelope.event);
        let skip = match &mut envelope.event {
            AgentEvent::AssistantMessageCompleted
            | AgentEvent::ThinkingCompleted
            | AgentEvent::ThinkingPromotedToAnswer => {
                in_reasoning = false;
                skipped_reasoning = false;
                false
            }
            AgentEvent::ThinkingDelta { text } => {
                in_reasoning = true;
                skipped_reasoning |= replaying && replay.is_none();
                if skipped_reasoning {
                    // Preserve live sequence and thinking activity, not a partial thought.
                    text.clear();
                }
                skipped_reasoning
            }
            _ => false,
        };
        if replaying && ending.is_none() {
            prompts.observe(&envelope);
            if replay.is_none() && matches!(&envelope.event, AgentEvent::AssistantMessageCompleted)
            {
                replay = Some(ReplayWindow::default());
            }
            if let (false, Some(window)) = (skip, &mut replay) {
                if let Err(error) = window.push(envelope) {
                    log::debug!("{error} (replaying the run)");
                    match error {
                        ReplayLimit::Reasoning => skipped_reasoning = true,
                        ReplayLimit::Window => {
                            replay = None;
                            skipped_reasoning |= in_reasoning;
                        }
                    }
                }
            }
            if cursor >= ticket.accepted_sequence {
                forward_replay(
                    replay.take(),
                    std::mem::take(&mut prompts),
                    sender,
                    generation,
                    &ticket,
                )
                .await?;
                replaying = false;
            }
            continue;
        }
        // Saved history was already installed. An over-budget replay must not
        // prevent the separately observed durable ending from reaching it.
        if replaying {
            forward_replay(
                replay.take(),
                std::mem::take(&mut prompts),
                sender,
                generation,
                &ticket,
            )
            .await?;
        }
        publish(
            sender,
            RuntimeEvent::SequencedAgent(generation, ticket.clone(), envelope),
        )
        .await?;
        // Terminal is already durable. Do not await EOF/Done or let a later read
        // error downgrade it to RuntimeEvent::Failed/Disconnected.
        if ending.is_some() {
            return Ok(ending);
        }
    }
    anyhow::ensure!(
        !replaying,
        "Couldn't replay the run. Reconnect to continue."
    );
    Ok(None)
}

#[cfg(test)]
mod tests;
