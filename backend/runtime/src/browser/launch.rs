//! One browser launch: its deadline, its steps and why it failed. A failed launch is
//! logged once with the step, the cause and the end of the browser processes' stderr;
//! a person sees the usual quiet notice and an agent a short plain sentence.
use crate::execution::json_process::LOG_TAIL;
use kanto_contracts::browser::BrowserError;
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

/// Every launch line is logged here.
pub(crate) const LOG_TARGET: &str = "kanto_runtime::browser::launch";

/// The whole launch, on a slow machine, including a failed GPU display and its retry
/// in software.
pub(crate) const LAUNCH_DEADLINE: Duration = Duration::from_secs(180);

/// The time one launch has left. Made when the browser is asked for; every step waits
/// for the shorter of its own budget and the time left.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline {
    started: Instant,
    at: Instant,
}

impl Deadline {
    pub(crate) fn after(total: Duration) -> Self {
        let started = Instant::now();
        Self {
            started,
            at: started + total,
        }
    }

    pub(crate) fn left(&self) -> Duration {
        self.left_at(Instant::now())
    }

    fn left_at(&self, now: Instant) -> Duration {
        self.at.saturating_duration_since(now)
    }

    /// How long one step may wait: its own budget, cut to the time left.
    pub(crate) fn budget(&self, step: Duration) -> Duration {
        self.budget_at(step, Instant::now())
    }

    fn budget_at(&self, step: Duration, now: Instant) -> Duration {
        step.min(self.left_at(now))
    }

    pub(crate) fn expired(&self) -> bool {
        self.left().is_zero()
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

pub(crate) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The launch steps, in order, as the log names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Dirs,
    Toolchain,
    Audio,
    Display,
    Helper,
    Profile,
    Engine,
    Bidi,
    EmbedReady,
    Resize,
    Input,
    FirstPicture,
    Close,
}

impl Step {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Dirs => "dirs",
            Self::Toolchain => "toolchain",
            Self::Audio => "audio",
            Self::Display => "display",
            Self::Helper => "helper",
            Self::Profile => "profile",
            Self::Engine => "engine",
            Self::Bidi => "bidi",
            Self::EmbedReady => "embed_ready",
            Self::Resize => "resize",
            Self::Input => "input",
            Self::FirstPicture => "first_picture",
            Self::Close => "close",
        }
    }
}

/// Why a launch failed. The first group are the helper's own codes; the rest are the
/// daemon's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cause {
    EngineMissing,
    ProfilePathSymlink,
    ProfileMode,
    ProfileOwner,
    ProfileInUse,
    EngineSpawn,
    EngineExited,
    EngineProfileLocked,
    BidiTimeout,
    BidiError,
    EmbedReadyTimeout,
    AlreadyStarted,
    BadRequest,
    Other,
    /// A step ran past its budget or the launch deadline.
    Timeout,
    /// The helper did not say hello in time.
    NoHello,
    /// A process this step started exited.
    Exited,
    NoSpace,
    Permission,
    /// Part of the browser toolchain is not installed.
    Missing,
    /// A private socket path is longer than the system allows.
    PathTooLong,
    /// Anything else the daemon could not do.
    Failed,
}

/// The helper's codes (contract C1), each with the step it belongs to.
const HELPER_CAUSES: [(&str, Cause, Step); 14] = [
    ("engine_missing", Cause::EngineMissing, Step::Engine),
    (
        "profile_path_symlink",
        Cause::ProfilePathSymlink,
        Step::Profile,
    ),
    ("profile_mode", Cause::ProfileMode, Step::Profile),
    ("profile_owner", Cause::ProfileOwner, Step::Profile),
    ("profile_in_use", Cause::ProfileInUse, Step::Profile),
    ("engine_spawn", Cause::EngineSpawn, Step::Engine),
    ("engine_exited", Cause::EngineExited, Step::Engine),
    (
        "engine_profile_locked",
        Cause::EngineProfileLocked,
        Step::Profile,
    ),
    ("bidi_timeout", Cause::BidiTimeout, Step::Bidi),
    ("bidi_error", Cause::BidiError, Step::Bidi),
    (
        "embed_ready_timeout",
        Cause::EmbedReadyTimeout,
        Step::EmbedReady,
    ),
    ("already_started", Cause::AlreadyStarted, Step::Helper),
    ("bad_request", Cause::BadRequest, Step::Helper),
    ("other", Cause::Other, Step::Helper),
];

impl Cause {
    /// The helper's code and the step it failed at. An unknown or missing code is
    /// `other`.
    pub(crate) fn from_helper(code: Option<&str>) -> (Self, Step) {
        HELPER_CAUSES
            .iter()
            .find(|(name, _, _)| Some(*name) == code)
            .map_or((Self::Other, Step::Helper), |(_, cause, step)| {
                (*cause, *step)
            })
    }

    pub(crate) fn as_str(self) -> &'static str {
        if let Some((name, _, _)) = HELPER_CAUSES.iter().find(|(_, cause, _)| *cause == self) {
            return *name;
        }
        match self {
            Self::Timeout => "timeout",
            Self::NoHello => "no_hello",
            Self::Exited => "exited",
            Self::NoSpace => "no_space",
            Self::Permission => "permission",
            Self::Missing => "missing",
            Self::PathTooLong => "path_too_long",
            _ => "failed",
        }
    }

    /// The plain sentence an agent sees. It names no paths.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::EngineMissing => "The browser engine is missing. Reinstall Kanto to add it.",
            Self::Missing => "Part of the browser is missing. Reinstall Kanto to add it.",
            Self::ProfilePathSymlink => {
                "The browser profile's folder is a link to another place, so the browser did not open it."
            }
            Self::ProfileMode => {
                "Other users can open the browser profile's folder, so the browser did not open it."
            }
            Self::ProfileOwner => {
                "The browser profile's folder belongs to another user, so the browser did not open it."
            }
            Self::ProfileInUse | Self::EngineProfileLocked => {
                "Another browser is using this profile. Close it and try again."
            }
            Self::EngineSpawn => "The browser engine could not be started.",
            Self::EngineExited | Self::Exited => "The browser closed while it was starting.",
            Self::BidiTimeout => "The browser engine did not answer in time.",
            Self::BidiError => "The browser engine refused to open a session.",
            Self::EmbedReadyTimeout | Self::Timeout | Self::NoHello => {
                "The browser did not start in time."
            }
            Self::NoSpace => "The disk is full, so the browser couldn't start.",
            Self::Permission => "Kanto may not write the browser's private files, so the browser couldn't start.",
            Self::PathTooLong => {
                "The browser's private folder path is too long, so the browser couldn't start."
            }
            Self::AlreadyStarted | Self::BadRequest | Self::Other | Self::Failed => {
                "The browser couldn't start."
            }
        }
    }

    /// A file system error's cause: a full disk and a refused write are told apart.
    pub(crate) fn of_io(error: &std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(code) if is_no_space(code) => Self::NoSpace,
            _ if error.kind() == std::io::ErrorKind::PermissionDenied => Self::Permission,
            _ if error.kind() == std::io::ErrorKind::ReadOnlyFilesystem => Self::Permission,
            _ if error.kind() == std::io::ErrorKind::StorageFull => Self::NoSpace,
            _ => Self::Failed,
        }
    }
}

#[cfg(unix)]
fn is_no_space(code: i32) -> bool {
    code == libc::ENOSPC || code == libc::EDQUOT
}

#[cfg(windows)]
fn is_no_space(code: i32) -> bool {
    // ERROR_HANDLE_DISK_FULL and ERROR_DISK_FULL.
    code == 39 || code == 112
}

/// A failed launch step, for the log.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) step: Step,
    pub(crate) cause: Cause,
    /// What went wrong. It may name paths, so it stays in the log.
    pub(crate) detail: String,
    /// The end of the browser processes' stderr.
    pub(crate) tail: String,
}

impl Failure {
    pub(crate) fn new(step: Step, cause: Cause, detail: impl std::fmt::Display) -> Self {
        Self {
            step,
            cause,
            detail: detail.to_string(),
            tail: String::new(),
        }
    }

    /// A failed step from an error chain, with its cause read from a file system error
    /// inside it.
    pub(crate) fn from_error(step: Step, error: &anyhow::Error) -> Self {
        let cause = error
            .chain()
            .find_map(|source| source.downcast_ref::<std::io::Error>())
            .map_or(Cause::Failed, Cause::of_io);
        Self::new(step, cause, format!("{error:#}"))
    }

    pub(crate) fn with_tail(mut self, tail: String) -> Self {
        self.tail = tail;
        self
    }

    /// What the caller sees: a plain sentence for this cause.
    pub(crate) fn error(&self) -> BrowserError {
        BrowserError::Unavailable {
            detail: self.cause.message().into(),
        }
    }
}

/// How long each finished step took, in the order they ran.
#[derive(Debug, Default)]
pub(crate) struct Timings {
    steps: Vec<(Step, u64)>,
}

impl Timings {
    pub(crate) fn record(&mut self, step: Step, took: Duration) {
        self.steps.push((step, millis(took)));
    }

    /// The time spent in `step`, over every attempt.
    pub(crate) fn of(&self, step: Step) -> u64 {
        self.steps
            .iter()
            .filter(|(done, _)| *done == step)
            .map(|(_, took)| took)
            .sum()
    }

    /// The steps as `audio=120 helper=2300`.
    pub(crate) fn summary(&self) -> String {
        let mut summary = String::new();
        for (step, took) in &self.steps {
            if !summary.is_empty() {
                summary.push(' ');
            }
            let _ = write!(summary, "{}={took}", step.as_str());
        }
        summary
    }
}

/// Logs one failed launch, or one failed attempt that is tried again.
pub(crate) fn log_failure(
    failure: &Failure,
    attempt: u32,
    renderer: &str,
    deadline: &Deadline,
    step_took: Duration,
    timings: &Timings,
    retrying: bool,
) {
    let tail = crate::execution::json_process::last_lines(&failure.tail, LOG_TAIL);
    let what = if retrying {
        "browser launch attempt failed; trying again"
    } else {
        "browser launch failed"
    };
    tracing::warn!(
        target: LOG_TARGET,
        step = failure.step.as_str(),
        attempt,
        elapsed_ms = millis(deadline.elapsed()),
        renderer,
        cause = failure.cause.as_str(),
        step_ms = millis(step_took),
        steps = %timings.summary(),
        detail = %failure.detail,
        tail = %tail,
        "{what}"
    );
}

/// Logs a browser that served but did not close within its grace and was killed, so
/// it may not have saved its session.
pub(crate) fn log_close_killed(attempt: u32, renderer: &str, took: Duration, tail: &str) {
    tracing::warn!(
        target: LOG_TARGET,
        step = Step::Close.as_str(),
        attempt,
        elapsed_ms = millis(took),
        renderer,
        cause = Cause::Timeout.as_str(),
        tail = %crate::execution::json_process::last_lines(tail, LOG_TAIL),
        "browser did not close in time and was stopped"
    );
}

/// The embed's own step times from its start reply (contract C1).
#[derive(Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub(crate) struct HelperSteps {
    pub(crate) profile_ms: u64,
    pub(crate) engine_ms: u64,
    pub(crate) bidi_ms: u64,
    pub(crate) ready_ms: u64,
}

impl HelperSteps {
    pub(crate) fn of(started: &serde_json::Value) -> Self {
        started
            .get("steps")
            .and_then(|steps| serde_json::from_value(steps.clone()).ok())
            .unwrap_or_default()
    }
}

pub(crate) fn log_started(
    attempt: u32,
    renderer: &str,
    deadline: &Deadline,
    timings: &Timings,
    helper: &HelperSteps,
) {
    tracing::info!(
        target: LOG_TARGET,
        attempt,
        renderer,
        audio_ms = timings.of(Step::Audio),
        helper_ms = timings.of(Step::Helper),
        profile_ms = helper.profile_ms,
        engine_ms = helper.engine_ms,
        bidi_ms = helper.bidi_ms,
        ready_ms = helper.ready_ms,
        fit_ms = timings.of(Step::Resize),
        input_ms = timings.of(Step::Input),
        total_ms = millis(deadline.elapsed()),
        "browser started"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_waits_for_its_budget_or_the_time_left() {
        let deadline = Deadline::after(Duration::from_secs(10));
        let start = deadline.started;
        assert_eq!(deadline.left_at(start), Duration::from_secs(10));
        assert_eq!(
            deadline.budget_at(Duration::from_secs(3), start),
            Duration::from_secs(3)
        );
        let late = start + Duration::from_secs(8);
        assert_eq!(deadline.left_at(late), Duration::from_secs(2));
        assert_eq!(
            deadline.budget_at(Duration::from_secs(3), late),
            Duration::from_secs(2)
        );
        // Past the deadline every step has nothing left rather than wrapping around.
        let past = start + Duration::from_secs(11);
        assert_eq!(deadline.left_at(past), Duration::ZERO);
        assert_eq!(
            deadline.budget_at(Duration::from_secs(3), past),
            Duration::ZERO
        );
        assert!(millis(Duration::MAX) == u64::MAX);
    }

    #[test]
    fn helper_codes_map_to_their_cause_and_step() {
        for (name, cause, step) in HELPER_CAUSES {
            assert_eq!(Cause::from_helper(Some(name)), (cause, step));
            assert_eq!(cause.as_str(), name);
        }
        assert_eq!(
            Cause::from_helper(Some("profile_in_use")),
            (Cause::ProfileInUse, Step::Profile)
        );
        assert_eq!(
            Cause::from_helper(Some("bidi_timeout")),
            (Cause::BidiTimeout, Step::Bidi)
        );
        // An unknown or missing code is "other", at the helper step.
        assert_eq!(
            Cause::from_helper(Some("a_new_code")),
            (Cause::Other, Step::Helper)
        );
        assert_eq!(Cause::from_helper(None), (Cause::Other, Step::Helper));
        assert_eq!(Cause::NoHello.as_str(), "no_hello");
        assert_eq!(Cause::Failed.as_str(), "failed");
    }

    #[test]
    fn an_agent_sees_a_plain_sentence_without_paths() {
        let failure = Failure::new(
            Step::Profile,
            Cause::ProfileInUse,
            "pid 42 holds /home/someone/profile",
        );
        assert_eq!(
            failure.error(),
            BrowserError::Unavailable {
                detail: "Another browser is using this profile. Close it and try again.".into()
            }
        );
        let full = std::io::Error::from_raw_os_error(libc_no_space());
        assert_eq!(Cause::of_io(&full), Cause::NoSpace);
        let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(Cause::of_io(&refused), Cause::Permission);
        let error = anyhow::Error::from(refused).context("The display folder could not be made.");
        assert_eq!(
            Failure::from_error(Step::Dirs, &error).cause,
            Cause::Permission
        );
    }

    #[cfg(unix)]
    fn libc_no_space() -> i32 {
        libc::ENOSPC
    }

    #[cfg(windows)]
    fn libc_no_space() -> i32 {
        112
    }

    #[test]
    fn step_times_add_up_over_attempts() {
        let mut timings = Timings::default();
        timings.record(Step::Audio, Duration::from_millis(120));
        timings.record(Step::Helper, Duration::from_millis(900));
        timings.record(Step::Helper, Duration::from_millis(1100));
        assert_eq!(timings.of(Step::Helper), 2000);
        assert_eq!(timings.of(Step::Input), 0);
        assert_eq!(timings.summary(), "audio=120 helper=900 helper=1100");
        assert_eq!(
            HelperSteps::of(&serde_json::json!({"steps": {"bidi_ms": 7}})),
            HelperSteps {
                bidi_ms: 7,
                ..HelperSteps::default()
            }
        );
        assert_eq!(
            HelperSteps::of(&serde_json::json!({})),
            HelperSteps::default()
        );
    }
}
