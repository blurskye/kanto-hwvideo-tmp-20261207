//! A background command's output, read on from where the phone last saw it. Reading
//! never consumes output and closing the stream never stops the command.
use crate::{
    api::{PhoneBackgroundJob, PhoneJobOutputUpdate, PhoneJobState},
    frb_generated::StreamSink,
    machines::{self, describe},
};
use kanto_client::{
    background_jobs::{BackgroundJobOutputConnection, BackgroundJobOutputEvents},
    connection::RuntimeConnection,
};
use kanto_contracts::tools::project::{BackgroundJob, JobOutput, JobOutputRequest};

pub(crate) async fn watch(
    machine_id: String,
    chat_id: i64,
    job_id: String,
    after_offset: Option<i64>,
    sink: StreamSink<PhoneJobOutputUpdate>,
) {
    let request = JobOutputRequest {
        chat_id,
        job_id,
        after_offset,
    };
    let result = async {
        if !request.is_valid() {
            return Err("This is not a background command of this chat.".to_owned());
        }
        let connection = machines::connection(&machine_id)?;
        let mut events = connection
            .stream_background_job_output(request)
            .await
            .map_err(describe)?;
        while let Some(output) = events.next().await.map_err(describe)? {
            if sink.add(update(output)).is_err() {
                return Ok(());
            }
        }
        Ok(())
    }
    .await;
    if let Err(message) = result {
        let _ = sink.add(PhoneJobOutputUpdate::Error { message });
    }
}

/// Stops a chat's background command, as Ctrl+C does in a terminal.
pub(crate) async fn stop(machine_id: String, chat_id: i64, job_id: String) -> Result<(), String> {
    machines::connection(&machine_id)?
        .stop_background_job(chat_id, &job_id)
        .await
        .map_err(describe)?;
    Ok(())
}

pub(crate) async fn jobs(
    machine_id: String,
    chat_id: i64,
) -> Result<Vec<PhoneBackgroundJob>, String> {
    let jobs = machines::connection(&machine_id)?
        .background_jobs(chat_id, None)
        .await
        .map_err(describe)?;
    Ok(jobs.into_iter().map(job).collect())
}

/// A clean exit is done; a stop or a runtime restart is stopped; any other
/// end failed.
fn job(job: BackgroundJob) -> PhoneBackgroundJob {
    let state = match (job.status.as_str(), job.exit_code) {
        ("running", _) => PhoneJobState::Running,
        ("exited", Some(0)) => PhoneJobState::Done,
        ("stopped" | "interrupted", _) => PhoneJobState::Stopped,
        _ => PhoneJobState::Failed,
    };
    PhoneBackgroundJob { id: job.id, state }
}

fn update(output: JobOutput) -> PhoneJobOutputUpdate {
    PhoneJobOutputUpdate::Output {
        next_offset: output.next_offset,
        running: output.status == "running",
        exit_code: output.exit_code,
        text: output.output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_reads_as_running_done_failed_or_stopped() {
        let state = |status: &str, exit_code| {
            job(BackgroundJob {
                id: "job-1".into(),
                chat_id: 4,
                started_by_run_id: "run-1".into(),
                command: "cargo test".into(),
                cwd: ".".into(),
                notify: Default::default(),
                status: status.into(),
                exit_code,
                started_at: 1,
                ended_at: None,
            })
            .state
        };
        assert_eq!(state("running", None), PhoneJobState::Running);
        assert_eq!(state("exited", Some(0)), PhoneJobState::Done);
        assert_eq!(state("exited", Some(2)), PhoneJobState::Failed);
        assert_eq!(state("stopped", None), PhoneJobState::Stopped);
        assert_eq!(state("interrupted", None), PhoneJobState::Stopped);
        assert_eq!(state("lost", None), PhoneJobState::Failed);
    }

    #[test]
    fn only_a_running_frame_says_more_is_coming() {
        let frame = |status: &str| JobOutput {
            next_offset: 12,
            job_id: format!("job-{:032x}", 9),
            status: status.into(),
            exit_code: (status != "running").then_some(1),
            output: "FAILED test_a\n".into(),
        };
        assert_eq!(
            update(frame("running")),
            PhoneJobOutputUpdate::Output {
                next_offset: 12,
                running: true,
                exit_code: None,
                text: "FAILED test_a\n".into(),
            }
        );
        assert!(matches!(
            update(frame("exited")),
            PhoneJobOutputUpdate::Output {
                running: false,
                exit_code: Some(1),
                ..
            }
        ));
    }
}
