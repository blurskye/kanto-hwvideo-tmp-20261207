//! Read-only manager observations and idempotent owned-scope cleanup. A failed
//! observation is unknown, not evidence that a process tree is empty.
use super::*;
const STATUS_LIMIT: usize = 4096;

struct ScopeObservation {
    group: Option<String>,
}
impl ScopeObservation {
    fn parse(bytes: &[u8], success: bool) -> Option<Self> {
        if !success || bytes.is_empty() || bytes.len() > STATUS_LIMIT || !bytes.ends_with(b"\n") {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let (mut load, mut active, mut group) = (None, None, None);
        for line in text.split_terminator('\n') {
            let (key, value) = line.split_once('=')?;
            if value.chars().any(char::is_control) {
                return None;
            }
            let slot = match key {
                "LoadState" => &mut load,
                "ActiveState" => &mut active,
                "ControlGroup" => &mut group,
                _ => return None,
            };
            if slot.replace(value).is_some() {
                return None;
            }
        }
        let load = load?;
        let active = active?;
        let group = group?;
        if !matches!(load, "loaded" | "not-found") || !matches!(active, "inactive" | "failed") {
            return None;
        }
        if load == "not-found" && (!group.is_empty() || active != "inactive") {
            return None;
        }
        if group.is_empty() {
            return Some(Self { group: None });
        }
        if !group.starts_with('/')
            || group == "/"
            || group[1..]
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
        {
            return None;
        }
        Some(Self {
            group: Some(group.to_owned()),
        })
    }
}
fn empty_cgroup(text: &str) -> bool {
    let mut observed = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("populated ") {
            if observed.replace(value).is_some() {
                return false;
            }
        }
    }
    observed == Some("0")
}

/// Each read-only subprocess is explicitly killed/reaped on read failure or
/// deadline, including the show probe. Timing out a future alone must not lose
/// its actual Child owner. No populated effect environment is used here.
pub(crate) async fn observe(
    command: &mut Command,
    deadline: tokio::time::Instant,
    byte_limit: Option<usize>,
) -> Result<(bool, Vec<u8>)> {
    command
        .stdout(if byte_limit.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .context("Scope observation could not start")?;
    let result = tokio::time::timeout_at(deadline, async {
        let mut bytes = Vec::new();
        if let Some(limit) = byte_limit {
            child
                .stdout
                .as_mut()
                .context("Scope observation pipe unavailable")?
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .await?;
            ensure!(
                bytes.len() <= limit,
                "Scope observation exceeded its byte bound"
            );
        }
        Ok::<_, anyhow::Error>((child.wait().await?.success(), bytes))
    })
    .await
    .context("Scope observation timed out")
    .and_then(|result| result);
    if result.is_err() {
        let _ = child.start_kill();
        child
            .wait()
            .await
            .context("Scope observation could not be reaped")?;
    }
    result
}

pub(crate) async fn settle_scope(systemctl: &Path, unit: &str) -> bool {
    let result = async {
        let deadline = tokio::time::Instant::now() + CLEANUP_TIMEOUT;
        for args in [
            vec!["--user", "kill", "--kill-whom=all", "--signal=KILL", unit],
            vec!["--user", "stop", unit],
        ] {
            // A collected unit may reject kill/stop; only the subsequent full
            // manager observation and cgroup population can confirm cleanup.
            observe(supervisor(systemctl).args(args), deadline, None).await?;
        }
        let (success, bytes) = observe(
            supervisor(systemctl).args([
                "--user",
                "show",
                "--all",
                "--property=LoadState",
                "--property=ActiveState",
                "--property=ControlGroup",
                unit,
            ]),
            deadline,
            Some(STATUS_LIMIT),
        )
        .await?;
        let Some(observation) = ScopeObservation::parse(&bytes, success) else {
            return Ok::<_, anyhow::Error>(false);
        };
        let Some(group) = observation.group else {
            return Ok(true);
        };
        let events = Path::new("/sys/fs/cgroup")
            .join(group.trim_start_matches('/'))
            .join("cgroup.events");
        match tokio::time::timeout_at(deadline, tokio::fs::read_to_string(events)).await? {
            Ok(text) => Ok(empty_cgroup(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
        }
    }
    .await;
    matches!(result, Ok(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_partial_conflicting_and_live_observations_never_confirm_cleanup() {
        let empty = b"LoadState=not-found\nActiveState=inactive\nControlGroup=\n";
        assert!(ScopeObservation::parse(empty, true).is_some());
        assert!(
            ScopeObservation::parse(empty, false).is_none(),
            "manager failure is unknown"
        );
        for text in [
            "",
            "ActiveState=inactive\n",
            "LoadState=loaded\nActiveState=active\nControlGroup=\n",
            "LoadState=not-found\nActiveState=active\nControlGroup=\n",
            "LoadState=loaded\nActiveState=inactive\nControlGroup=",
            "LoadState=loaded\nActiveState=inactive\nControlGroup=\nControlGroup=\n",
            "LoadState=error\nActiveState=failed\nControlGroup=\n",
            "LoadState=loaded\nActiveState=inactive\nControlGroup=/../outside\n",
            "LoadState=loaded\nActiveState=inactive\nControlGroup=/\n",
            "LoadState=loaded\nActiveState=inactive\nControlGroup=/a\r\n",
        ] {
            assert!(
                ScopeObservation::parse(text.as_bytes(), true).is_none(),
                "{text:?}"
            );
        }
        assert!(ScopeObservation::parse(&vec![b'x'; STATUS_LIMIT + 1], true).is_none());
    }
    #[test]
    fn inactive_group_still_requires_actual_unpopulated_observation() {
        let fact = ScopeObservation::parse(
            b"LoadState=loaded\nActiveState=inactive\nControlGroup=/user.slice/owned.scope\n",
            true,
        )
        .unwrap();
        assert_eq!(fact.group.as_deref(), Some("/user.slice/owned.scope"));
        assert!(empty_cgroup("populated 0\nfrozen 0\n"));
        for text in [
            "",
            "populated 1\n",
            "populated 0\npopulated 1\n",
            "populated 0\npopulated 0\n",
            "populated unknown\n",
        ] {
            assert!(!empty_cgroup(text), "{text:?}");
        }
    }
}
