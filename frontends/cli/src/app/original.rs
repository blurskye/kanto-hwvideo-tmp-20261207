//! Original chat admission only. No retry, execution owner or persistence store.
use crate::connection::{Session, Target};
use kanto_client::{connection::ClientError, runs::submissions::receipt_matches};
use kanto_contracts::runs::submissions::*;
use std::time::Duration;

const READ_ATTEMPTS: usize = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) fn new_reference(session: &Session) -> std::io::Result<ComposerSubmissionReference> {
    reference_with(session, kanto_platform::request_identity::opaque_request_id)
}
fn reference_with(
    session: &Session,
    entropy: impl FnOnce() -> std::io::Result<String>,
) -> std::io::Result<ComposerSubmissionReference> {
    Ok(ComposerSubmissionReference {
        runtime_id: session.context().runtime_id.clone(),
        nonce: entropy()?,
    })
}

pub(crate) enum SubmitError {
    Refused(ClientError),
    Unconfirmed(ClientError),
}

/// Look up only the retained original reference. Only the initial input refusal
/// proves a send was refused; a matching receipt still takes precedence.
pub(crate) async fn submit_once(
    session: &Session,
    submitted: &SubmitComposerRun,
) -> Result<ComposerAdmission, SubmitError> {
    let dispatched = tokio::time::timeout(
        REQUEST_TIMEOUT,
        session.submit_original_composer(submitted.clone()),
    )
    .await;
    let original_error = match dispatched {
        Ok(reply) => match reply.into_current(session) {
            Ok(admission) => return Ok(admission),
            Err(error) => error,
        },
        Err(_) => ClientError::Offline,
    };
    // An authority failure may hide an acceptance. Only a definite input
    // refusal can resolve the send without a matching receipt.
    let refused = matches!(
        &original_error,
        ClientError::InvalidRequest
            | ClientError::ProviderSignInRequired(_)
            | ClientError::Rejected(400 | 410 | 422)
            | ClientError::Refused {
                status: 400 | 410 | 422,
                ..
            }
    );
    match observe_bounded(session, &submitted.reference).await {
        Ok(ComposerSubmissionStatus::Accepted(receipt)) if receipt_matches(submitted, &receipt) => {
            Ok(ComposerAdmission {
                receipt,
                startup: ComposerStartup::NotAttemptedForObservedAcceptance,
            })
        }
        _ if refused => Err(SubmitError::Refused(original_error)),
        Ok(ComposerSubmissionStatus::Accepted(_)) => {
            Err(SubmitError::Unconfirmed(ClientError::InvalidResponse))
        }
        // Absence alone cannot resolve an ambiguous dispatch.
        Ok(ComposerSubmissionStatus::NotObserved) | Err(_) => {
            Err(SubmitError::Unconfirmed(original_error))
        }
    }
}

pub(crate) async fn observe_bounded(
    session: &Session,
    reference: &ComposerSubmissionReference,
) -> Result<ComposerSubmissionStatus, ClientError> {
    let mut last = Err(ClientError::Offline);
    for attempt in 0..READ_ATTEMPTS {
        last = match tokio::time::timeout(
            REQUEST_TIMEOUT,
            session.original_composer_status(reference.clone()),
        )
        .await
        {
            Ok(reply) => reply.into_current(session),
            Err(_) => Err(ClientError::Offline),
        };
        if matches!(&last, Ok(ComposerSubmissionStatus::Accepted(_))) {
            return last;
        }
        if matches!(
            &last,
            Err(ClientError::Unauthorized
                | ClientError::Forbidden
                | ClientError::StaleContext
                | ClientError::Incompatible)
        ) {
            return last;
        }
        if attempt + 1 < READ_ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    last
}

/// Private in-process custody. Ordinary diagnostics cannot format prompt/token
/// values. No serialization or restoration of an authenticated Session.
pub(super) struct Unconfirmed {
    session: Session,
    submitted: SubmitComposerRun,
    json: bool,
    error: ClientError,
}
impl Unconfirmed {
    pub(super) fn new(
        session: Session,
        submitted: SubmitComposerRun,
        json: bool,
        error: ClientError,
    ) -> Self {
        Self {
            session,
            submitted,
            json,
            error,
        }
    }
}
impl std::fmt::Debug for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnconfirmedOriginalComposer { private custody retained }")
    }
}
impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Couldn't confirm the run started: {}", self.error)
    }
}
impl std::error::Error for Unconfirmed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Ordinary inspect interaction, not an ID/receipt form. EOF/q leaves Unknown.
/// The same process/private original owner retains all intent until observation;
/// process-exit recovery needs a protected owner seam, never a new frontend store.
pub(super) async fn inspect_unconfirmed(
    result: anyhow::Result<()>,
    current: &Session,
    target: &Target,
    input: &mut dyn std::io::Read,
    interactive: bool,
    output: &mut impl std::io::Write,
    error: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let failure = match result {
        Ok(()) => return Ok(()),
        Err(failure) => failure,
    };
    let Some(original) = failure.downcast_ref::<Unconfirmed>() else {
        return Err(failure);
    };
    original.session.reply(Ok(())).into_current(current)?;
    loop {
        writeln!(
            error,
            "Couldn't tell if the run started. Enter checks · q quits"
        )?;
        error.flush()?;
        let mut command = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            if input.read(&mut byte)? == 0 {
                return Err(failure);
            }
            if byte[0] == b'\n' {
                break;
            }
            if command.len() < 64 {
                command.push(byte[0]);
            }
        }
        if command == b"q" || command == b"q\r" {
            return Err(failure);
        }
        if !command.is_empty() && command != b"\r" {
            continue;
        }
        match observe_bounded(&original.session, &original.submitted.reference).await {
            Ok(ComposerSubmissionStatus::Accepted(receipt))
                if receipt_matches(&original.submitted, &receipt) =>
            {
                return super::consume_run(
                    &original.session,
                    target,
                    &receipt.run.run_id,
                    receipt.run.chat_id,
                    original.json,
                    interactive.then_some(super::run_output::Answers::Terminal),
                    output,
                    error,
                )
                .await;
            }
            Ok(ComposerSubmissionStatus::Accepted(_)) => {
                writeln!(error, "The reply didn't match your message; still checking")?
            }
            Ok(ComposerSubmissionStatus::NotObserved) => {
                writeln!(error, "Still can't tell if the run started")?
            }
            Err(read_error) => writeln!(
                error,
                "Couldn't check the run: {}",
                super::run_output::terminal_safe(&read_error.to_string())
            )?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::{connection::ResourceContext, http::HttpConnection};
    #[test]
    fn entropy_failure_has_no_fallback_identity_and_runtime_is_the_actual_capture() {
        let session = Session::new(
            HttpConnection::new("http://127.0.0.1:1", "fixture-only")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: "1234567890abcdef1234567890abcdef".into(),
                principal_id: "owner".into(),
                project_directory_id: None,
            },
        );
        assert!(reference_with(&session, || Err(std::io::Error::other(
            "fixture entropy unavailable"
        )))
        .is_err());
        let reference = reference_with(&session, || Ok("opaque-test-nonce".into())).unwrap();
        assert_eq!(reference.runtime_id, session.context().runtime_id);
        assert_eq!(reference.nonce, "opaque-test-nonce");
    }
}
