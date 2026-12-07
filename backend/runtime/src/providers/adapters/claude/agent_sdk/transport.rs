#[cfg(unix)]
use super::{super::codec::Codec, packaging};
#[cfg(unix)]
use crate::execution::json_process::Process;
use crate::providers::session::{OpenedSession, SessionOpen};
#[cfg(unix)]
use crate::providers::session::{Command, SessionControl, SessionEvent};
use anyhow::Result;
#[cfg(unix)]
use anyhow::{ensure, Context};
#[cfg(unix)]
use serde_json::{json, Value};
#[cfg(unix)]
use std::{sync::Arc, time::Duration};
#[cfg(unix)]
use tokio::sync::{mpsc, Semaphore};

#[cfg(unix)]
const EVENT_QUEUE_BYTES: usize = 32 * 1024 * 1024;

#[cfg(unix)]
fn event_bytes(event: &Result<SessionEvent>) -> u32 {
    // The codec copies at most one frame's text into a batch. Other events
    // and sanitized errors are bounded by the channel's slot count.
    match event {
        Ok(SessionEvent::Text(text) | SessionEvent::Reasoning(text)) => text.capacity() as u32,
        Ok(SessionEvent::Completed(result)) => result.code.capacity() as u32,
        Ok(
            SessionEvent::Initialized
            | SessionEvent::MessageCompleted
            | SessionEvent::MessageStarted
            | SessionEvent::Compaction { .. },
        )
        | Err(_) => 0,
    }
}

#[cfg(unix)]
pub(super) fn launch_environment(
    config_dir: &std::path::Path,
    token: &str,
) -> [(&'static str, String); 8] {
    let folder = config_dir.to_string_lossy().into_owned();
    [
        ("PATH", "/usr/bin:/bin".into()),
        // The private session folder only; the runtime's own home and login are never inherited.
        ("HOME", folder.clone()),
        ("CLAUDE_CONFIG_DIR", folder),
        // The account's own sign-in, in the child environment only.
        ("CLAUDE_CODE_OAUTH_TOKEN", token.to_owned()),
        ("PYTHONNOUSERSITE", "1".into()),
        ("PYTHONDONTWRITEBYTECODE", "1".into()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
        ("DISABLE_AUTOUPDATER", "1".into()),
    ]
}

#[cfg(unix)]
pub(super) async fn open(request: SessionOpen) -> Result<OpenedSession> {
    let python = packaging::interpreter(&request.helper_root)?;
    ensure!(!request.credential.is_empty(), "Sign in to use this connection method.");
    let mut environment = request.environment.clone();
    environment.extend(launch_environment(&request.config_dir, &request.credential));
    let mut process = Process::start(&python,
        &[request.helper_root.join("bridge.py").to_string_lossy().into_owned()], &request.cwd, &environment)?;
    // No credentials survive in a diagnostic struct or command-line argument.
    drop(environment);
    let frame = tokio::time::timeout(Duration::from_secs(15), process.next_frame()).await
        .context("SDK helper startup timed out.")?.context("SDK helper exited before readiness.")??;
    ensure!(packaging::is_ready_frame(&frame),
        "SDK helper/runtime version mismatch; reinstall the matching official wheel.");
    process.send(&json!({"type":"open", "model":request.model,
        "cwd":request.cwd, "config_dir":request.config_dir, "system_prompt":request.system_prompt,
        "resume":request.resume.then_some(&request.session_id),
        "session_id":request.session_id, "max_turns":request.max_turns,
        "tools":request.tools,
        "mcp":{"url":request.endpoint,"token":request.token},
    }))?;
    let frame = tokio::time::timeout(Duration::from_secs(75), process.next_frame()).await
        .context("SDK official runtime initialization timed out.")?.context("SDK helper exited during open.")??;
    ensure!(frame["type"] == "opened", "SDK could not open the admitted session. Check retained session files, Claude sign-in and helper readiness.");
    serve(request, process, None)
}

#[cfg(unix)]
pub(in crate::providers::adapters::claude) fn serve(
    request: SessionOpen,
    mut process: Process,
    prompt_file: Option<tempfile::NamedTempFile>,
) -> Result<OpenedSession> {
    let (commands, mut controls) = mpsc::channel(8);
    let (events, received) = mpsc::channel(64);
    let event_budget = Arc::new(Semaphore::new(EVENT_QUEUE_BYTES));
    let mut codec = Codec::new(request.session_id, request.model, request.tools);
    let physical_owner = request.physical_owner;
    let _actor = request.lifecycle.spawn(crate::resources::OwnedWork::ProviderStream, Some(request.run_id), async move {
        let _physical_owner = physical_owner;
        let cli = prompt_file.is_some();
        // Keep the system prompt readable by the CLI until the process is shut down.
        let _prompt_file = prompt_file;
        let mut pending = std::collections::VecDeque::new();
        let mut close_reply = None;
        let mut deadline = None;
        let mut ended = false;
        let mut clean_close = false;
        let mut timed_out = false;
        loop {
            if ended && pending.is_empty() { break; }
            let bytes = pending.front().map_or(0, event_bytes);
            // Controls remain responsive even when event delivery is backpressured.
            tokio::select! {
                biased;
                command = controls.recv(), if deadline.is_none() => match command {
                    Some(Command::Send(content, reply)) => {
                        let _ = reply.send(process.send(&if cli { json!({"type":"user","client_composed":true,"session_id":codec.session_id(),"message":{"role":"user","content":content},"parent_tool_use_id":null}) } else { json!({"type":"send","content":content}) }));
                    },
                    Some(Command::Interrupt(reply)) => {
                        let _ = reply.send(process.send(&if cli { json!({"type":"control_request","request_id":"interrupt","request":{"subtype":"interrupt"}}) } else { json!({"type":"interrupt"}) }));
                    },
                    Some(Command::Close(reply)) => {
                        if cli { process.close_input(); } else { let _ = process.send(&json!({"type":"close"})); }
                        close_reply = Some(reply);
                        deadline = Some(tokio::time::Instant::now() + Duration::from_secs(5));
                    },
                    None => {
                        if cli { process.close_input(); } else { let _ = process.send(&json!({"type":"close"})); }
                        deadline = Some(tokio::time::Instant::now() + Duration::from_secs(5));
                    },
                },
                _ = tokio::time::sleep_until(deadline.unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600))), if deadline.is_some() && !ended && !timed_out => {
                    // Kill once, then drain through normal event backpressure.
                    let _ = process.shutdown(Duration::ZERO).await;
                    timed_out = true;
                },
                capacity = async {
                    let slot = events.reserve().await.ok()?;
                    let bytes = event_budget.clone().acquire_many_owned(bytes).await.ok()?;
                    Some((slot, bytes))
                }, if !pending.is_empty() => match capacity {
                    Some((slot, bytes)) => slot.send((pending.pop_front().expect("pending event"), bytes)),
                    None => break,
                },
                frame = process.next_frame(), if pending.is_empty() && !ended => {
                    match frame {
                        Some(Ok(frame)) if frame["type"] == "closed" && timed_out => {}
                        Some(Ok(frame)) if !cli && frame["type"] == "closed" && deadline.is_some() => {
                            clean_close = true;
                            ended = true;
                        },
                        Some(Ok(frame)) => {
                            let decoded = if cli && deadline.is_none() {
                                super::super::claude_code::incoming(&mut process, &mut codec, frame)
                            } else {
                                decode(&mut codec, frame, cli)
                            };
                            match decoded {
                                Ok(decoded) => pending.extend(decoded.into_iter().map(Ok)),
                                Err(error) => { pending.push_back(Err(error)); ended = !timed_out; },
                            }
                        },
                        Some(Err(_)) => {
                            pending.push_back(Err(invalid_transport()));
                            ended = !timed_out;
                        },
                        None => {
                            if cli && deadline.is_some() && !timed_out { clean_close = true; }
                            if deadline.is_none() {
                                pending.push_back(Err(anyhow::anyhow!("SDK exited without an explicit terminal result; EOF is not success.")));
                            }
                            ended = true;
                        },
                    }
                },

                _ = events.closed() => break,
            }
        }
        if !cli && deadline.is_none() {
            let _ = process.send(&json!({"type":"close"}));
        }
        let grace = if cli && clean_close {
            deadline
                .map(|at| at.saturating_duration_since(tokio::time::Instant::now()))
                .unwrap_or_default()
        } else {
            Duration::from_secs(1)
        };
        let exit = process.shutdown(grace).await;
        if cli {
            clean_close &= exit.is_some_and(|status| status.success());
        }
        if let Some(reply) = close_reply {
            let _ = reply.send(if clean_close { Ok(()) } else {
                Err(anyhow::anyhow!("SDK helper did not confirm a clean close. Its protected session is interrupted; no automatic resume or fresh-session substitution is allowed."))
            });
        }
    }).context("Runtime stopped before SDK process actor ownership registered.")?;
    Ok(OpenedSession {
        control: SessionControl(commands),
        events: received,
    })
}

#[cfg(unix)]
fn decode(codec: &mut Codec, frame: Value, cli: bool) -> Result<Vec<SessionEvent>> {
    if !cli {
        codec.receive(frame)
    } else if matches!(
        frame["type"].as_str(),
        Some("control_request" | "control_response")
    ) {
        Ok(Vec::new())
    } else {
        codec.receive_cli(frame)
    }
}

#[cfg(unix)]
fn invalid_transport() -> anyhow::Error {
    anyhow::anyhow!("SDK private transport is invalid; outcome may be unknown.")
}

#[cfg(not(unix))]
pub(super) async fn open(_request: SessionOpen) -> Result<OpenedSession> {
    anyhow::bail!("Claude Agent SDK requires supported Linux process supervision.")
}
