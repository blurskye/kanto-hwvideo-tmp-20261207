use super::*;
use crate::storage::db::test_support;

const JOB_ID: &str = "job-00000000000000000000000000000001";

fn log_path(root: &Path) -> std::path::PathBuf {
    root.join("background-jobs").join(format!("{JOB_ID}.log"))
}

async fn fixture() -> (test_support::Fixture, Arc<Output>) {
    let fixture = test_support::Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        &fixture.database,
        "run",
        1,
        "{}",
    )
    .await
    .unwrap();
    let job = BackgroundJob {
        id: JOB_ID.into(),
        chat_id: 1,
        started_by_run_id: "run".into(),
        command: "test".into(),
        cwd: ".".into(),
        notify: JobNotify::Lines,
        status: "running".into(),
        exit_code: None,
        started_at: 1,
        ended_at: None,
    };
    let directory = LogDirectory::create(&fixture.root).unwrap();
    let output = Output::create(fixture.database.clone(), job.clone(), directory).unwrap();
    queries::insert(&fixture.database, &job, "owner")
        .await
        .unwrap();
    (fixture, output)
}

#[tokio::test]
async fn unread_tail_and_rotation_gaps_are_explicit() {
    let (fixture, output) = fixture().await;
    output.append(&vec![b'x'; READ * 2], vec![]).await.unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (bytes, end) = read_file(&output.directory, &stored, None).await.unwrap();
    assert!(bytes.starts_with(format!("[Skipped {READ} bytes").as_bytes()));
    assert_eq!(end, (READ * 2) as i64);
    output.append(&vec![b'y'; LIMIT], vec![]).await.unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (bytes, _) = read_file(&output.directory, &stored, None).await.unwrap();
    assert!(bytes.starts_with(b"[Skipped "));
    assert!(stored.output_start > 0);
}

#[tokio::test]
async fn newline_heavy_capture_preserves_bytes_and_monitor_limits() {
    let (fixture, output) = fixture().await;
    let bytes = b"x\n".repeat(100_000);
    let mut pending = super::super::super::JobPipe::new(&Default::default());
    let captured = tokio::time::timeout(
        Duration::from_secs(10),
        super::super::super::capture_job_pipe(Some(bytes.as_slice()), &output, &mut pending),
    )
    .await
    .unwrap();
    assert!(captured.is_ok());
    assert!(pending.line.is_empty());
    assert_eq!(
        tokio::fs::read(log_path(&fixture.root)).await.unwrap(),
        bytes
    );
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (first, end) = read_file(&output.directory, &stored, Some(0))
        .await
        .unwrap();
    assert_eq!(
        read_file(&output.directory, &stored, Some(0))
            .await
            .unwrap(),
        (first, end)
    );
    assert!(read_file(&output.directory, &stored, Some(end))
        .await
        .unwrap()
        .0
        .is_empty());
    let lines = output.lines.lock().unwrap();
    assert_eq!(lines.pending.len(), 200);
    assert_eq!(lines.skipped, 99_800);
}

#[tokio::test]
async fn captured_job_output_masks_the_invocations_resolved_values() {
    use crate::credentials::{named::NamedSecrets, CredentialCustody};
    use crate::identity::Principal;
    use kanto_contracts::secrets::{
        SaveSecretRequest, SecretConsumer, SecretDefinition, SecretInput,
    };

    let (fixture, output) = fixture().await;
    let custody = CredentialCustody::open(&fixture.root, Default::default()).unwrap();
    let secrets = NamedSecrets::new(fixture.database.clone(), custody);
    let principal = Principal::verified("owner".into(), "admin".into());
    let saved = secrets
        .save(
            &principal,
            SaveSecretRequest {
                id: "test-token".into(),
                expected_revision: None,
                definition: SecretDefinition {
                    owner: kanto_contracts::secrets::SecretOwner::You,
                    metadata: None,
                    name: "TEST_TOKEN".into(),
                    consumers: vec![SecretConsumer::shell()],
                    expires_at: None,
                },
                replacement: Some(SecretInput::new("a1b2c3d4".into())),
            },
            1,
        )
        .await
        .unwrap();
    let environment = secrets
        .command_environment("owner", None, &["TEST_TOKEN".into()], None)
        .await
        .unwrap();
    secrets
        .revoke(&principal, &saved.reference, 2)
        .await
        .unwrap();

    let mut pipe = super::super::super::JobPipe::new(&environment.scrubber());
    super::super::super::capture_job_pipe(Some(&b"token=a1b2c3d4\n"[..]), &output, &mut pipe)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(log_path(&fixture.root)).unwrap(),
        b"token=[REDACTED]\n"
    );
    assert_eq!(output.lines.lock().unwrap().pending, ["token=[REDACTED]"]);
}

#[tokio::test]
async fn split_overlapping_secrets_are_masked_before_log_and_report() {
    let (fixture, output) = fixture().await;
    let secrets = crate::credentials::named::SecretEnvironment::for_tests(&[
        ("FIRST", "abcdefgh"),
        ("SECOND", "efghijkl"),
    ]);
    let mut pipe = super::super::super::JobPipe::new(&secrets.scrubber());
    pipe.push(b"before abcdefghij", false);
    pipe.flush(&output, false).await.unwrap();
    pipe.push(b"kl after\n", true);
    pipe.flush(&output, true).await.unwrap();
    drop(pipe);
    drop(secrets);

    assert_eq!(
        tokio::fs::read(log_path(&fixture.root)).await.unwrap(),
        b"before [REDACTED] after\n"
    );
    output.report_lines(true).await.unwrap();
    let report: String = sqlx::query_scalar("select content from root_reports where job_id=$1")
        .bind(&output.job.id)
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert!(report.ends_with("\nbefore [REDACTED] after"));
}

#[tokio::test]
async fn failed_publication_retains_pending_lines_for_retry() {
    let (fixture, output) = fixture().await;
    let mut pipe = super::super::super::JobPipe::new(&Default::default());
    assert!(super::super::super::capture_job_pipe(
        Some(b"one\ntwo\n".as_slice()),
        &output,
        &mut pipe,
    )
    .await
    .is_ok());
    sqlx::query("create trigger fail_report before insert on root_reports begin select raise(abort, 'temporary failure'); end")
        .execute(fixture.database.sqlite_pool().unwrap()).await.unwrap();
    assert!(output.report_lines(false).await.is_err());
    assert_eq!(output.lines.lock().unwrap().pending, ["one", "two"]);
    assert_eq!(output.lines.lock().unwrap().sent, 0);
    sqlx::query("drop trigger fail_report")
        .execute(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    output.report_lines(false).await.unwrap();
    output.report_lines(false).await.unwrap();
    assert!(output.lines.lock().unwrap().pending.is_empty());
    let count: i64 = sqlx::query_scalar("select count(*) from root_reports where job_id=$1")
        .bind(&output.job.id)
        .fetch_one(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn failed_rotation_keeps_new_output_readable() {
    let (fixture, output) = fixture().await;
    output.append(&vec![b'x'; LIMIT], vec![]).await.unwrap();
    sqlx::query("create trigger fail_rotation before update of output_start on background_jobs begin select raise(abort, 'temporary failure'); end")
        .execute(fixture.database.sqlite_pool().unwrap()).await.unwrap();
    assert!(output.append(b"new output\n", vec![]).await.is_err());
    sqlx::query("drop trigger fail_rotation")
        .execute(fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (bytes, end) = read_file(&output.directory, &stored, Some(LIMIT as i64))
        .await
        .unwrap();
    assert_eq!(bytes, b"new output\n");
    assert_eq!(end, LIMIT as i64 + 11);
    output.append(b"more\n", vec![]).await.unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (bytes, _) = read_file(&output.directory, &stored, Some(LIMIT as i64))
        .await
        .unwrap();
    assert_eq!(bytes, b"new output\nmore\n");
}

#[tokio::test]
async fn split_unicode_waits_for_completion_in_reads_and_capture() {
    use tokio::io::AsyncWriteExt;
    let (fixture, output) = fixture().await;
    // A read during a partial UTF-8 write must not consume the leading byte.
    output.append(b"a\xe7", vec![]).await.unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    let (bytes, end) = read_file(&output.directory, &stored, None).await.unwrap();
    assert_eq!(bytes, b"a");
    // A discarded result can be read again with the same cursor.
    assert_eq!(
        read_file(&output.directory, &stored, None).await.unwrap().0,
        b"a"
    );
    output.append(b"\x95\x8c\n", vec![]).await.unwrap();
    let stored = queries::get(&fixture.database, 1, &output.job.id)
        .await
        .unwrap();
    assert_eq!(
        read_file(&output.directory, &stored, Some(end))
            .await
            .unwrap()
            .0,
        "界\n".as_bytes()
    );

    let path = fixture
        .root
        .join("background-jobs")
        .join(log_name(&output.job.id).unwrap());
    output.lines.lock().unwrap().pending.clear();
    let (mut writer, reader) = tokio::io::duplex(16384);
    let captured = output.clone();
    let capture = tokio::spawn(async move {
        super::super::super::capture_job_pipe(
            Some(reader),
            &captured,
            &mut super::super::super::JobPipe::new(&Default::default()),
        )
        .await
        .is_ok()
    });
    let mut first = vec![b'x'; 8191];
    first.push(0xe7);
    writer.write_all(&first).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while std::fs::metadata(log_path(&fixture.root)).unwrap().len() < 8196 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // A different stream may publish between chunks without splitting the character.
    output
        .append(b"stderr\n", vec!["stderr".into()])
        .await
        .unwrap();
    writer.write_all(b"\x95\x8c\n").await.unwrap();
    drop(writer);
    assert!(capture.await.unwrap());
    let bytes = std::fs::read(log_path(&fixture.root)).unwrap();
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .ends_with("stderr\n界\n"));
    let lines = output.lines.lock().unwrap();
    assert_eq!(lines.pending, ["stderr".to_owned(), "x".repeat(1024)]);
    assert!(lines.pending.iter().all(|line| !line.contains('\u{fffd}')));
}
