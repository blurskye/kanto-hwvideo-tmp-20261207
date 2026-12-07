//! Consume run events and render human progress or JSON output.

use crate::{
    connection::{Session, Target},
    render::ToolDisplay,
};
use kanto_client::connection::ClientError;
use kanto_contracts::runs::{
    questions::{AnswerQuestion, AskUser, PendingQuestion, Question, QuestionKind, QuestionStatus},
    ActiveAgentRun, AgentEvent,
};
use kanto_frontend_shared::conversations::{
    ending::RunEnding,
    run_projection::{ChildStatus, RunProgress, RunProjection},
};
use std::{
    io::{IsTerminal, Read, Write},
    time::Duration,
};

/// `answers` is where a pending question is answered; None means there is no terminal,
/// so a pending question stops the command with instructions instead.
pub(super) async fn consume_run(
    session: &Session,
    target: &Target,
    run_id: &str,
    chat_id: i64,
    json: bool,
    mut answers: Option<Answers<'_>>,
    output: &mut impl Write,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    if json {
        serde_json::to_writer(
            &mut *output,
            &serde_json::json!({"version":1,"type":"run_attached","run_id":run_id,"chat_id":chat_id}),
        )?;
        writeln!(output)?;
    } else {
        writeln!(error, "kanto: run {run_id} · chat {chat_id}")?;
    }
    let mut stream = session
        .subscribe_run(run_id, 0)
        .await
        .into_current(session)?;
    let mut projection = RunProjection::new(chat_id);
    let mut cancellation_requested = false;
    let mut unconfirmed: Vec<(i64, PendingQuestion)> = Vec::new();
    let mut retry = None::<std::pin::Pin<Box<_>>>;
    loop {
        // Keep the next frame read alive while handling signals or a snapshot;
        // the transport may already have read part of it.
        let next = stream.next();
        tokio::pin!(next);
        let item = loop {
            tokio::select! {
                item = &mut next => break item,
                snapshot = async {
                    match &mut retry {
                        Some(read) => read.await,
                        None => std::future::pending().await,
                    }
                }, if retry.is_some() => {
                    retry = None;
                    let Ok(snapshot): Result<ActiveAgentRun, ClientError> = snapshot else {
                        return Err(unconfirmed_question(target, chat_id));
                    };
                    for (sequence, question) in unconfirmed.drain(..) {
                        if snapshot.status.is_active() && snapshot.snapshot_sequence < sequence {
                            // This question arrived while the snapshot was in flight.
                            return Err(unconfirmed_question(target, chat_id));
                        }
                        if has_pending_question(&snapshot, &question.id) {
                            answer_or_stop(
                                session,
                                target,
                                run_id,
                                chat_id,
                                &question,
                                answers.as_mut(),
                                error,
                                &mut cancellation_requested,
                            )
                            .await?;
                        }
                    }
                }
                signal = tokio::signal::ctrl_c(), if !cancellation_requested => {
                    signal?;
                    cancellation_requested = stop_run(session, run_id, error).await?;
                }
            }
        };
        let Some(envelope) = item.into_current(session)? else {
            break;
        };
        let update = projection.apply(&envelope.event);
        if json {
            serde_json::to_writer(
                &mut *output,
                &serde_json::json!({"version":1,"type":"run_event","run_id":run_id,"sequence":envelope.sequence,"event":envelope.event}),
            )?;
            writeln!(output)?;
            output.flush()?;
        } else {
            print_progress(error, &projection, update.progress.as_ref())?;
        }
        // The durable terminal fact is authoritative. A later transport EOF or
        // missing cosmetic Done cannot turn a completed run into a failure.
        if update.ending.is_some() {
            break;
        }
        if let AgentEvent::QuestionUpdated { question } = &envelope.event {
            unconfirmed.retain(|(_, pending)| pending.id != question.id);
            if question.status != QuestionStatus::Pending {
                if unconfirmed.is_empty() {
                    retry = None;
                }
            } else if retry.is_some() {
                unconfirmed.push((envelope.sequence, question.clone()));
            } else {
                match read_question_snapshot(session, run_id).await {
                    Ok(snapshot) if has_pending_question(&snapshot, &question.id) => {
                        answer_or_stop(
                            session,
                            target,
                            run_id,
                            chat_id,
                            question,
                            answers.as_mut(),
                            error,
                            &mut cancellation_requested,
                        )
                        .await?;
                    }
                    Ok(_) => {}
                    Err(_) => {
                        // A pending event may be replay. Keep reading for its resolution
                        // while retrying the snapshot once, without waiting indefinitely.
                        unconfirmed.push((envelope.sequence, question.clone()));
                        retry = Some(Box::pin(async {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            read_question_snapshot(session, run_id).await
                        }));
                    }
                }
            }
        }
    }
    finish_run(&projection)?;
    let answer = projection.latest_answer();
    if !json && !answer.trim().is_empty() {
        let answer = for_terminal_output(answer);
        write!(output, "{answer}")?;
        if !answer.ends_with('\n') {
            writeln!(output)?;
        }
    }
    Ok(())
}

async fn stop_run(session: &Session, run_id: &str, error: &mut impl Write) -> anyhow::Result<bool> {
    match session.cancel_run(run_id).await.into_current(session) {
        Ok(()) => {
            writeln!(error, "kanto: stopping…")?;
            Ok(true)
        }
        Err(failure) => {
            writeln!(error, "kanto: could not stop yet: {failure}")?;
            Ok(false)
        }
    }
}

fn print_question(error: &mut impl Write, pending: &PendingQuestion) -> anyhow::Result<()> {
    writeln!(error, "kanto: waiting for your answer")?;
    for question in &pending.questions {
        writeln!(error, "{}", one_line(&question.question, usize::MAX))?;
        for (index, option) in question.options.iter().enumerate() {
            let label = one_line(&option.label, usize::MAX);
            match option
                .description
                .as_deref()
                .map(|text| one_line(text, usize::MAX))
            {
                Some(description) if !description.is_empty() => {
                    writeln!(error, "  {}) {label} · {description}", index + 1)?
                }
                _ => writeln!(error, "  {}) {label}", index + 1)?,
            }
        }
        if question.kind == QuestionKind::Choice && question.allow_other {
            writeln!(error, "  or type your own answer")?;
        }
    }
    error.flush()?;
    Ok(())
}

/// Check the originating run, not the chat's latest active run.
async fn read_question_snapshot(
    session: &Session,
    run_id: &str,
) -> Result<ActiveAgentRun, ClientError> {
    tokio::time::timeout(Duration::from_secs(5), session.run_snapshot(run_id))
        .await
        .map_err(|_| ClientError::Offline)?
        .into_current(session)
}

fn has_pending_question(run: &ActiveAgentRun, question_id: &str) -> bool {
    run.status.is_active()
        && run
            .pending_questions
            .iter()
            .any(|pending| pending.id == question_id)
}

/// Where a question's answers come from. The person's terminal is read on a thread of its
/// own, so Ctrl-C still reaches the run while a question waits for a line.
pub(super) enum Answers<'a> {
    Terminal,
    /// Typed answers from a reader the caller holds, such as scripted input and tests.
    #[allow(dead_code)]
    Reader(&'a mut dyn Read),
}

/// The next line for a question.
enum Next {
    Line(TypedLine),
    End,
    Interrupted,
}

impl Answers<'_> {
    async fn next_line(&mut self) -> anyhow::Result<Next> {
        match self {
            Answers::Reader(input) => Ok(read_line(&mut **input)?.map_or(Next::End, Next::Line)),
            Answers::Terminal => {
                let (sender, receiver) = tokio::sync::oneshot::channel();
                // A thread of its own: a read that waits for the person must not hold the
                // runtime, and Ctrl-C must still be heard while it waits.
                std::thread::spawn(move || {
                    let _ = sender.send(read_line(&mut std::io::stdin()));
                });
                tokio::select! {
                    line = receiver => match line {
                        Ok(read) => Ok(read?.map_or(Next::End, Next::Line)),
                        Err(_) => Ok(Next::End),
                    },
                    signal = tokio::signal::ctrl_c() => {
                        signal?;
                        Ok(Next::Interrupted)
                    }
                }
            }
        }
    }
}

/// The typed answers to one question, or how the wait for them ended.
enum Typed {
    Answer(AnswerQuestion),
    Ended,
    Interrupted,
}

fn unconfirmed_question(target: &Target, chat_id: i64) -> anyhow::Error {
    let resume = target.command(&format!("resume --chat {chat_id}"));
    anyhow::anyhow!(
        "Couldn't check whether the run needs your answer. Run `{resume}` to check the run."
    )
}

fn waiting_message(target: &Target, run_id: &str, chat_id: i64) -> String {
    let tui = target.command("tui");
    let resume = target.command(&format!("resume --chat {chat_id}"));
    format!(
        "Run {run_id} is waiting for your answer, not stopped. Open `{tui}`, select chat {chat_id}, and answer there, or run `{resume}` in a terminal to answer here."
    )
}

/// Asks at the terminal and sends the answer. When input ends before an answer, the
/// command stops and says how to answer; the run keeps waiting.
async fn answer_or_stop(
    session: &Session,
    target: &Target,
    run_id: &str,
    chat_id: i64,
    question: &PendingQuestion,
    source: Option<&mut Answers<'_>>,
    error: &mut impl Write,
    cancellation_requested: &mut bool,
) -> anyhow::Result<()> {
    print_question(error, question)?;
    let Some(source) = source else {
        anyhow::bail!("{}", waiting_message(target, run_id, chat_id));
    };
    let answer = match read_answer(source, error, question).await? {
        Typed::Answer(answer) => answer,
        Typed::Ended => anyhow::bail!("{}", waiting_message(target, run_id, chat_id)),
        Typed::Interrupted => {
            if !*cancellation_requested {
                *cancellation_requested = stop_run(session, run_id, error).await?;
            }
            return Ok(());
        }
    };
    match session.connection().answer_question(answer).await {
        Ok(_) => writeln!(error, "kanto: answer sent")?,
        Err(failure) => {
            if !session
                .run_snapshot(run_id)
                .await
                .into_current(session)
                .is_ok_and(|snapshot| !has_pending_question(&snapshot, &question.id))
            {
                let resume = target.command(&format!("resume --chat {chat_id}"));
                let reason = one_line(&failure.to_string(), usize::MAX);
                anyhow::bail!(
                    "Couldn't confirm your answer ({reason}). Run `{resume}` to check the run."
                );
            }
        }
    }
    Ok(())
}

/// One typed answer per question, asked again until each one is valid.
async fn read_answer(
    source: &mut Answers<'_>,
    error: &mut impl Write,
    pending: &PendingQuestion,
) -> anyhow::Result<Typed> {
    let mut answers = Vec::new();
    for question in &pending.questions {
        let single = AskUser {
            questions: vec![question.clone()],
        };
        let separate_custom =
            question.kind == QuestionKind::Choice && question.multi_select && question.allow_other;
        let mut choices: Option<Vec<String>> = None;
        loop {
            let hint = if choices.is_some() {
                "Type your own answer, or press Enter to skip."
            } else {
                answer_hint(question)
            };
            writeln!(error, "{hint}")?;
            write!(error, "> ")?;
            error.flush()?;
            let line = match source.next_line().await? {
                Next::Line(TypedLine::Text(line)) => line,
                Next::Line(TypedLine::Overlong) => {
                    writeln!(error, "That answer is too long.")?;
                    continue;
                }
                Next::Line(TypedLine::InvalidUtf8) => {
                    writeln!(error, "That answer isn't valid UTF-8.")?;
                    continue;
                }
                Next::End => return Ok(Typed::Ended),
                Next::Interrupted => return Ok(Typed::Interrupted),
            };
            let line = line.trim();
            let answer = if let Some(selected) = &choices {
                if selected.is_empty() && line.is_empty() {
                    choices = None;
                    continue;
                }
                let mut answer = selected.clone();
                if !line.is_empty() {
                    answer.push(line.to_owned());
                }
                Some(answer)
            } else if separate_custom {
                let selected = parse_answer(question, line)
                    .filter(|selected| selected.len() <= question.options.len())
                    .or_else(|| line.is_empty().then(Vec::new));
                if let Some(selected) = selected {
                    choices = Some(selected);
                    continue;
                }
                None
            } else {
                parse_answer(question, line)
            };
            if let Some(answer) = answer.filter(|answer| {
                single
                    .validate_answers(std::slice::from_ref(answer))
                    .is_ok()
            }) {
                answers.push(answer);
                break;
            }
            let correction = match question.kind {
                QuestionKind::Choice if choices.is_some() => "That answer is too long.",
                QuestionKind::Choice => "That answer doesn't match the choices.",
                QuestionKind::Checkbox => "Enter yes or no.",
                QuestionKind::Text if line.is_empty() => "Enter an answer.",
                QuestionKind::Text => "That answer is too long.",
                QuestionKind::Number => "Enter a short, finite number.",
            };
            writeln!(error, "{correction}")?;
        }
    }
    Ok(Typed::Answer(AnswerQuestion {
        question_id: pending.id.clone(),
        answers,
    }))
}

fn answer_hint(question: &Question) -> &'static str {
    match question.kind {
        QuestionKind::Choice if question.multi_select && question.allow_other => {
            "Enter choice numbers separated by commas, or press Enter for no choices."
        }
        QuestionKind::Choice if question.multi_select => {
            "Enter the numbers of your choices, separated by commas."
        }
        QuestionKind::Choice if question.allow_other => "Enter a number, or type your own answer.",
        QuestionKind::Choice => "Enter a number.",
        QuestionKind::Text => "Type your answer.",
        QuestionKind::Number => "Type a number.",
        QuestionKind::Checkbox => "Answer yes or no.",
    }
}

/// What one typed line answers, or None when it does not answer this question.
fn parse_answer(question: &Question, line: &str) -> Option<Vec<String>> {
    if line.is_empty() {
        return None;
    }
    match question.kind {
        QuestionKind::Choice => {
            let labels: Option<Vec<String>> = line
                .split(',')
                .map(|part| {
                    let number: usize = part.trim().parse().ok()?;
                    let option = question.options.get(number.checked_sub(1)?)?;
                    Some(option.label.clone())
                })
                .collect();
            match labels {
                Some(labels) if question.multi_select || labels.len() == 1 => Some(labels),
                None if !question.multi_select && question.allow_other => {
                    Some(vec![line.to_owned()])
                }
                _ => None,
            }
        }
        QuestionKind::Checkbox => match line.to_ascii_lowercase().as_str() {
            "y" | "yes" => Some(vec!["yes".to_owned()]),
            "n" | "no" => Some(vec!["no".to_owned()]),
            _ => None,
        },
        QuestionKind::Text | QuestionKind::Number => Some(vec![line.to_owned()]),
    }
}

/// A decoded answer line or a reason it cannot be used.
enum TypedLine {
    Text(String),
    Overlong,
    InvalidUtf8,
}

/// One line without its line ending; None once the input has ended. A line past the
/// limit is read to its end and reported as overlong. It is never cut down to a prefix,
/// because a prefix can be a different, valid-looking answer.
fn read_line<R: Read + ?Sized>(input: &mut R) -> anyhow::Result<Option<TypedLine>> {
    const LIMIT: usize = 4096;
    let mut line = Vec::new();
    let mut overlong = false;
    let mut byte = [0u8; 1];
    loop {
        if input.read(&mut byte)? == 0 {
            if line.is_empty() && !overlong {
                return Ok(None);
            }
            break;
        }
        if byte[0] == b'\n' {
            break;
        }
        if line.len() < LIMIT {
            line.push(byte[0]);
        } else {
            overlong = true;
        }
    }
    if overlong {
        return Ok(Some(TypedLine::Overlong));
    }
    while line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(Some(match String::from_utf8(line) {
        Ok(line) => TypedLine::Text(line),
        Err(_) => TypedLine::InvalidUtf8,
    }))
}
fn finish_run(projection: &RunProjection) -> anyhow::Result<()> {
    if let Some(message) = &projection.error {
        anyhow::bail!("{}", terminal_safe(message));
    }
    if let Some(message) = &projection.terminal_message {
        anyhow::bail!("{}", terminal_safe(message));
    }
    anyhow::ensure!(
        projection.ending == Some(RunEnding::Completed),
        "Lost the run's updates before it finished. Check the run before retrying."
    );
    Ok(())
}
fn print_progress(
    error: &mut impl Write,
    run: &RunProjection,
    progress: Option<&RunProgress>,
) -> anyhow::Result<()> {
    match progress {
        Some(RunProgress::ToolStarted(index) | RunProgress::ToolResult(index)) => {
            let tool = ToolDisplay::projected(run.messages[*index].tool.as_ref().unwrap());
            writeln!(
                error,
                "{} {}",
                tool.state.symbol(),
                one_line(&tool.title(), usize::MAX)
            )?;
        }
        Some(RunProgress::Retry(activity)) => writeln!(error, "{activity}")?,
        Some(RunProgress::Child(index)) => {
            let child = &run.children[*index];
            let name = terminal_safe(&child.agent_name);
            match child.status {
                ChildStatus::Working => {
                    let label = run.activity.as_deref().unwrap_or(&name);
                    writeln!(error, "↗ {}", terminal_safe(label))?
                }
                ChildStatus::Progress(_) => {
                    writeln!(error, "  {name} · {}", one_line(&child.detail, 160))?
                }
                ChildStatus::Completed { ok } => writeln!(
                    error,
                    "{} {name} · {}",
                    if ok { "✓" } else { "×" },
                    one_line(&child.detail, 160)
                )?,
            }
        }
        None => {}
    }
    Ok(())
}
/// Text written to stdout. Redirected output keeps its exact bytes; a terminal gets
/// no escape sequences that could rewrite the screen or set the clipboard.
pub(super) fn for_terminal_output(text: String) -> String {
    if std::io::stdout().is_terminal() {
        terminal_safe(&text)
    } else {
        text
    }
}
/// Model and tool text can carry escape sequences that rewrite the terminal or
/// set the clipboard. Only line breaks and tabs survive.
pub(super) fn terminal_safe(value: &str) -> String {
    value
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect()
}
pub(crate) fn one_line(value: &str, max_chars: usize) -> String {
    let value = terminal_safe(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = value.chars();
    let result = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{result}…")
    } else {
        result
    }
}

#[cfg(test)]
mod tests;
