//! Installation paths and real readiness, independent of account credentials.
#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, ensure};
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;

const RELEASE: &str = include_str!("release.txt");
const BRIDGE: &str = include_str!("bridge.py");

pub(in crate::providers::adapters::claude) fn versions() -> (&'static str, &'static str) {
    let mut lines = RELEASE.lines();
    let sdk = lines
        .next()
        .expect("SDK version is missing from release.txt");
    let cli = lines
        .next()
        .expect("CLI version is missing from release.txt");
    (sdk, cli)
}

pub fn helper_root(data_dir: &Path) -> PathBuf {
    data_dir
        .join("providers/claude-agent-sdk")
        .join(versions().0)
}

fn matches_file(path: &Path, expected: &str) -> Result<bool> {
    let mut bytes = Vec::with_capacity(expected.len() + 1);
    std::fs::File::open(path)?
        .take((expected.len() + 1) as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes == expected.as_bytes())
}

pub(crate) fn interpreter(root: &Path) -> Result<PathBuf> {
    ensure!(root.is_absolute(), "SDK helper location must be absolute.");
    let python = root.join("venv/bin/python");
    let bridge = root.join("bridge.py");
    let release = root.join("release.txt");
    ensure!(
        python.is_file() && bridge.is_file() && release.is_file(),
        "Claude Agent SDK helper is not installed. Run this release's SDK installer."
    );
    ensure!(
        matches_file(&bridge, BRIDGE)? && matches_file(&release, RELEASE)?,
        "Installed SDK helper belongs to a different Kanto release. Reinstall the matching helper; no provider process was started."
    );
    Ok(python)
}

pub(super) fn is_ready_frame(frame: &serde_json::Value) -> bool {
    let (sdk, cli) = versions();
    frame["type"] == "ready"
        && frame["sdk_version"] == sdk
        && frame["cli_version"] == cli
        && frame["protocol"] == 1
}

/// Runs the pinned helper's offline probe, including bundled runtime version.
/// A setup script or a discovered account is never proof of installation.
#[cfg(unix)]
pub async fn readiness(data_dir: &Path) -> Result<()> {
    let root = helper_root(data_dir);
    let python = interpreter(&root)?;
    let mut process = crate::execution::json_process::Process::start(
        &python,
        &[
            root.join("bridge.py").to_string_lossy().into_owned(),
            "--probe".into(),
        ],
        &root,
        &[
            ("PATH", "/usr/bin:/bin".into()),
            ("PYTHONNOUSERSITE", "1".into()),
            ("PYTHONDONTWRITEBYTECODE", "1".into()),
        ],
    )?;
    let result = tokio::time::timeout(Duration::from_secs(15), process.next_frame()).await;
    let _ = process.shutdown(Duration::from_secs(1)).await;
    let frame = result
        .context("SDK readiness probe timed out; reinstall the matching helper.")?
        .context("SDK readiness probe exited without a result.")??;
    let (sdk, cli) = versions();
    ensure!(
        is_ready_frame(&frame),
        "SDK readiness failed. Install official SDK {sdk} with its bundled CLI {cli}; host Claude executables are not used."
    );
    Ok(())
}

#[cfg(not(unix))]
pub async fn readiness(_data_dir: &Path) -> Result<()> {
    anyhow::bail!("Claude Agent SDK supervision requires the supported Linux runtime.")
}

#[cfg(unix)]
pub(super) async fn catalog(
    client: &crate::providers::data::AdapterClient,
    token: &str,
) -> Result<serde_json::Value> {
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let root = helper_root(client.runtime_data_dir()?);
    let python = interpreter(&root)?;
    let mut environment = super::input::sdk_environment(
        client
            .capture()
            .context("SDK discovery requires an account transport.")?,
    )?;
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "kanto-sdk-catalog-{}",
        uuid::Uuid::new_v4().simple()
    )));
    super::input::private_directory(&scratch.0)?;
    environment.extend(super::transport::launch_environment(&scratch.0, token));
    client.authorize_dispatch().await?;
    let mut process = crate::execution::json_process::Process::start(
        &python,
        &[
            root.join("bridge.py").to_string_lossy().into_owned(),
            "--catalog".into(),
        ],
        &scratch.0,
        &environment,
    )?;
    drop(environment);
    let result = tokio::time::timeout(Duration::from_secs(20), process.next_frame()).await;
    process.shutdown(Duration::from_secs(1)).await;
    let frame = result
        .context("SDK model discovery timed out.")?
        .context("SDK helper exited before reporting its model list.")??;
    ensure!(
        frame["type"] == "catalog",
        "SDK model discovery failed. Check helper readiness and Claude sign-in."
    );
    Ok(frame)
}

#[cfg(not(unix))]
pub(super) async fn catalog(
    _client: &crate::providers::data::AdapterClient,
    _token: &str,
) -> Result<serde_json::Value> {
    anyhow::bail!("Claude Agent SDK supervision requires the supported Linux runtime.")
}
