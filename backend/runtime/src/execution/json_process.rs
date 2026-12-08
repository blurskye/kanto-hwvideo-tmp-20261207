//! One supervised JSON-lines child process. It gets its own process group (a job
//! object on Windows), a fixed inherited environment and JSON lines in both
//! directions. Separate tasks read stdout and write stdin, so the owner never waits on
//! a pipe the engine may stop reading. An interrupt or an exit is seen while the
//! engine is still busy.
use anyhow::{ensure, Context, Result};
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    collections::VecDeque,
    path::Path,
    process::{ExitStatus, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{mpsc, Notify, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};

/// Bounds one engine frame in memory. Large tool output still reaches the codec;
/// this only stops an unterminated line from exhausting the daemon.
pub(crate) const FRAME_LIMIT: usize = 16 * 1024 * 1024;

pub(crate) fn validate_frame(frame: &Value) -> Result<()> {
    encode_frame(frame).map(|_| ())
}

fn encode_frame(frame: &Value) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(frame).context("Engine frame could not be encoded.")?;
    ensure!(
        bytes.len() < FRAME_LIMIT,
        "Engine frame exceeds its bound; nothing was sent."
    );
    Ok(bytes)
}

const FRAME_QUEUE: usize = 64;
const QUEUE_BYTES: usize = 2 * FRAME_LIMIT;

#[derive(Debug)]
pub(crate) struct InputFull;

impl std::fmt::Display for InputFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Engine input is full; nothing was sent.")
    }
}

impl std::error::Error for InputFull {}

pub(crate) struct QueuedFrame {
    bytes: Box<[u8]>,
    _permit: OwnedSemaphorePermit,
}

impl QueuedFrame {
    pub(crate) fn decode(&self) -> Result<Value> {
        serde_json::from_slice(&self.bytes)
            .context("Engine output is not a JSON frame; outcome unknown.")
    }
}

/// How much of a child's stderr is kept: the newest bytes, older ones dropped.
pub(crate) const TAIL_LIMIT: usize = 16 * 1024;
/// How much of a tail a log line carries.
pub(crate) const LOG_TAIL: usize = 4 * 1024;

/// The last bytes children wrote to stderr, kept for the log when something fails.
/// A chatty child costs at most `TAIL_LIMIT` bytes. Clones share one buffer, so a
/// compositor, the helper inside it and the engine it starts can write to one tail.
#[derive(Clone, Default)]
pub(crate) struct StderrTail(Arc<TailState>);

#[derive(Default)]
struct TailState {
    bytes: Mutex<VecDeque<u8>>,
    /// Pipes still being read.
    open: AtomicUsize,
    closed: Notify,
}

impl StderrTail {
    pub(crate) fn push(&self, bytes: &[u8]) {
        let mut tail = self
            .0
            .bytes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bytes = &bytes[bytes.len().saturating_sub(TAIL_LIMIT)..];
        let over = (tail.len() + bytes.len()).saturating_sub(TAIL_LIMIT);
        tail.drain(..over);
        tail.extend(bytes);
    }

    /// The newest whole lines that fit in `limit` bytes, as text without control
    /// characters other than line ends. Empty when nothing was written.
    pub(crate) fn text(&self, limit: usize) -> String {
        let bytes: Vec<u8> = {
            let tail = self
                .0
                .bytes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tail.iter().copied().collect()
        };
        last_lines(&String::from_utf8_lossy(&bytes), limit)
    }

    /// Copies `stderr` into the tail until it closes.
    pub(crate) fn follow(&self, mut stderr: impl AsyncRead + Unpin + Send + 'static) {
        let tail = self.clone();
        tail.0.open.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(async move {
            let mut chunk = [0u8; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
                tail.push(&chunk[..read]);
            }
            tail.0.open.fetch_sub(1, Ordering::AcqRel);
            tail.0.closed.notify_waiters();
        });
    }

    /// Waits up to `wait` for every followed pipe to close, so a child that just
    /// exited has its last lines in the tail.
    pub(crate) async fn settled(&self, wait: Duration) {
        let _ = tokio::time::timeout(wait, async {
            loop {
                let closed = self.0.closed.notified();
                tokio::pin!(closed);
                closed.as_mut().enable();
                if self.0.open.load(Ordering::Acquire) == 0 {
                    return;
                }
                closed.await;
            }
        })
        .await;
    }
}

/// The newest whole lines of `text` that fit in `limit` bytes. A single line longer
/// than the limit keeps its end.
pub(crate) fn last_lines(text: &str, limit: usize) -> String {
    let clean: String = text
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let clean = clean.trim_end_matches('\n');
    if clean.len() <= limit {
        return clean.to_owned();
    }
    let mut start = clean.len() - limit;
    while !clean.is_char_boundary(start) {
        start += 1;
    }
    let cut = &clean[start..];
    // The first line is whole when the cut starts right after a line end.
    if clean.as_bytes()[start - 1] == b'\n' {
        return cut.to_owned();
    }
    // Drop the partial first line unless it is the only one.
    match cut.find('\n') {
        Some(newline) if newline + 1 < cut.len() => cut[newline + 1..].to_owned(),
        _ => cut.to_owned(),
    }
}

/// Starts `command` so that, on Linux, the kernel kills the child when the daemon dies,
/// even by SIGKILL. The parent-death signal follows the thread that forked the child,
/// so every such child is forked by one thread that lives as long as the daemon, never
/// by a pooled thread that may exit while the child runs.
pub(crate) async fn start_tied(mut command: Command) -> std::io::Result<Child> {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id();
        // SAFETY: prctl and getppid are async-signal-safe and use no memory of the parent.
        unsafe {
            command.as_std_mut().pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                // The daemon died before the signal was set, so nothing would send it.
                if libc::getppid() as u32 != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        starter::start(command).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        command.spawn()
    }
}

#[cfg(target_os = "linux")]
mod starter {
    use std::sync::{mpsc, OnceLock};
    use tokio::process::{Child, Command};

    type Job = Box<dyn FnOnce() + Send>;

    /// The one thread that forks children tied to the daemon. It never exits.
    static STARTER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();

    pub(super) async fn start(mut command: Command) -> std::io::Result<Child> {
        let stopped = || std::io::Error::other("The process starter is not running.");
        let starter = STARTER.get_or_init(|| {
            let (jobs, inbox) = mpsc::channel::<Job>();
            // Without the thread the inbox is dropped, and every start fails plainly.
            let _ = std::thread::Builder::new()
                .name("kanto-starter".into())
                .spawn(move || {
                    for job in inbox {
                        job();
                    }
                });
            jobs
        });
        let runtime = tokio::runtime::Handle::current();
        let (reply, started) = tokio::sync::oneshot::channel();
        starter
            .send(Box::new(move || {
                // The child is watched by this runtime's process driver. A caller
                // that left drops it here, and kill_on_drop ends it.
                let _entered = runtime.enter();
                let _ = reply.send(command.spawn());
            }))
            .map_err(|_| stopped())?;
        started.await.map_err(|_| stopped())?
    }
}

/// Kills any descendants still in the child's process group when dropped.
#[cfg(unix)]
pub(crate) struct ProcessGroup(Option<rustix::process::Pid>);

#[cfg(unix)]
impl ProcessGroup {
    /// Starts a child in a new process group and returns its cleanup guard.
    pub(crate) fn spawn(command: &mut Command) -> Result<(Child, Self)> {
        command.kill_on_drop(true).as_std_mut().process_group(0);
        let child = command.spawn().context("The engine could not start.")?;
        Self::adopt(child)
    }

    /// Like `spawn`, with the child tied to the daemon (see `start_tied`).
    pub(crate) async fn spawn_tied(mut command: Command) -> Result<(Child, Self)> {
        command.kill_on_drop(true).as_std_mut().process_group(0);
        let child = start_tied(command)
            .await
            .context("The engine could not start.")?;
        Self::adopt(child)
    }

    fn adopt(child: Child) -> Result<(Child, Self)> {
        let group = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32))
            .context("The engine process id is unavailable.")?;
        Ok((child, Self(Some(group))))
    }

    /// Waits for the leader to exit, then kills remaining group members before
    /// reaping the leader releases its PID for reuse.
    pub(crate) async fn wait_for_exit(&mut self, child: &mut Child) -> Result<ExitStatus> {
        use rustix::{
            io::Errno,
            process::{waitid, WaitId, WaitIdOptions},
        };

        let pid = self.0.context("The engine process id is unavailable.")?;
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        loop {
            match waitid(WaitId::Pid(pid), options) {
                Ok(Some(_)) => break,
                Ok(None) => tokio::time::sleep(Duration::from_millis(10)).await,
                Err(Errno::INTR) => continue,
                Err(error @ Errno::CHILD) => {
                    // The leader is no longer ours to reap or signal.
                    self.0 = None;
                    return Err(error.into());
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.kill();
        Ok(child.wait().await?)
    }

    fn kill(&mut self) {
        if let Some(group) = self.0.take() {
            // ESRCH means the group already ended; there is nothing left to kill.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Windows has no process groups: the child and everything it starts go into a job
/// object that kills them all when it closes, which also happens when the daemon dies.
#[cfg(windows)]
pub(crate) struct ProcessGroup(Option<job_object::Job>);

#[cfg(windows)]
impl ProcessGroup {
    /// Starts a child in its own job and returns the job's cleanup guard.
    pub(crate) fn spawn(command: &mut Command) -> Result<(Child, Self)> {
        // No console window, and the daemon's own Ctrl+C does not reach the child.
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command
            .kill_on_drop(true)
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        let job = job_object::Job::new().context("The engine's job could not be made.")?;
        let child = command.spawn().context("The engine could not start.")?;
        let handle = child
            .raw_handle()
            .context("The engine process handle is unavailable.")?;
        // The child starts nothing before its first request, so nothing it starts
        // escapes the job.
        job.assign(handle)
            .context("The engine could not join its job.")?;
        Ok((child, Self(Some(job))))
    }

    /// The job already ends the child when the daemon dies.
    pub(crate) async fn spawn_tied(mut command: Command) -> Result<(Child, Self)> {
        Self::spawn(&mut command)
    }

    /// Waits for the leader to exit, then ends whatever it left running.
    pub(crate) async fn wait_for_exit(&mut self, child: &mut Child) -> Result<ExitStatus> {
        let status = child.wait().await?;
        self.kill();
        Ok(status)
    }

    fn kill(&mut self) {
        // Dropping the job terminates it and closes it.
        self.0.take();
    }
}

#[cfg(windows)]
mod job_object {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
    };

    /// A job object that kills its processes when it is closed.
    pub(super) struct Job(HANDLE);

    // The handle is only used through these calls, which Windows allows from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub(super) fn new() -> std::io::Result<Self> {
            // SAFETY: no attributes and no name; the handle is owned by `Job` and closed once.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Self(handle);
            // SAFETY: the structure is plain data, for which all zeroes is a valid value.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: `limits` is the structure this information class names, with its size.
            let set = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if set == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }

        pub(super) fn assign(
            &self,
            process: std::os::windows::io::RawHandle,
        ) -> std::io::Result<()> {
            // SAFETY: `process` is the live child's handle, borrowed for this call.
            if unsafe { AssignProcessToJobObject(self.0, process as HANDLE) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is open and owned; nothing uses it after this.
            unsafe {
                TerminateJobObject(self.0, 1);
                CloseHandle(self.0);
            }
        }
    }
}

pub(crate) struct Process {
    child: Child,
    group: ProcessGroup,
    /// Frames waiting for the input task. Dropping the sender ends the input.
    input: Option<mpsc::Sender<QueuedFrame>>,
    input_bytes: Arc<Semaphore>,
    frames: Option<mpsc::Receiver<Result<QueuedFrame>>>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
}

impl Process {
    /// Starts the engine in its own process group with exactly `environment`.
    pub(crate) fn start(
        executable: &Path,
        arguments: &[String],
        cwd: &Path,
        environment: &[(&str, String)],
    ) -> Result<Self> {
        let mut command = Self::command(executable, arguments, cwd, environment, false);
        let (child, group) = ProcessGroup::spawn(&mut command)?;
        Self::adopt(child, group, None)
    }

    /// Like `start`, keeping the end of the child's stderr (and that of everything it
    /// starts) in `tail` for the log. The child is tied to the daemon: it does not
    /// outlive it (see `start_tied`).
    pub(crate) async fn start_with_tail(
        executable: &Path,
        arguments: &[String],
        cwd: &Path,
        environment: &[(&str, String)],
        tail: StderrTail,
    ) -> Result<Self> {
        let command = Self::command(executable, arguments, cwd, environment, true);
        let (child, group) = ProcessGroup::spawn_tied(command).await?;
        Self::adopt(child, group, Some(tail))
    }

    fn command(
        executable: &Path,
        arguments: &[String],
        cwd: &Path,
        environment: &[(&str, String)],
        stderr: bool,
    ) -> Command {
        let mut command = Command::new(executable);
        command
            .args(arguments)
            .current_dir(cwd)
            .env_clear()
            .envs(
                environment
                    .iter()
                    .map(|(name, value)| (*name, value.as_str())),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if stderr {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        command
    }

    fn adopt(mut child: Child, group: ProcessGroup, tail: Option<StderrTail>) -> Result<Self> {
        // The tail is read until the last writer of the pipe exits.
        if let (Some(tail), Some(stderr)) = (tail, child.stderr.take()) {
            tail.follow(stderr);
        }
        let input = child.stdin.take().context("Engine input is unavailable.")?;
        let output = child
            .stdout
            .take()
            .context("Engine output is unavailable.")?;
        let (sender, frames) = mpsc::channel(FRAME_QUEUE);
        let (queue, queued) = mpsc::channel(FRAME_QUEUE);
        Ok(Self {
            child,
            group,
            input: Some(queue),
            input_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            frames: Some(frames),
            reader: tokio::spawn(read_frames(output, sender)),
            writer: tokio::spawn(write_frames(input, queued)),
        })
    }

    /// Queues one JSON frame for the engine's input. The write happens on the
    /// input task, so an engine that stops reading cannot hold up its owner: Stop
    /// and the kill deadline are still observed. A frame lost to a broken input
    /// leaves its outcome unknown, so the caller must not replay it.
    pub(crate) fn send(&self, frame: &Value) -> Result<()> {
        let input = self.input.as_ref().context("Engine input is closed.")?;
        let slot = input.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Full(()) => InputFull.into(),
            mpsc::error::TrySendError::Closed(()) => {
                anyhow::anyhow!("Engine input is closed; outcome unknown.")
            }
        })?;
        let mut bytes = encode_frame(frame)?;
        bytes.push(b'\n');
        let permit = self
            .input_bytes
            .clone()
            .try_acquire_many_owned(bytes.len() as u32)
            .map_err(|_| InputFull)?;
        slot.send(QueuedFrame {
            bytes: bytes.into_boxed_slice(),
            _permit: permit,
        });
        Ok(())
    }

    /// The byte charge follows the frame if the owner forwards it to another queue.
    pub(crate) async fn next_raw_frame(&mut self) -> Option<Result<QueuedFrame>> {
        self.frames.as_mut()?.recv().await
    }

    /// The next engine frame, or `None` once the engine closed its output.
    pub(crate) async fn next_frame(&mut self) -> Option<Result<Value>> {
        let frame = self
            .next_raw_frame()
            .await?
            .and_then(|frame| frame.decode());
        if frame.is_err() {
            self.frames = None;
        }
        Some(frame)
    }

    /// Ends the engine's input once queued frames are written. An engine that
    /// reads until EOF exits then.
    pub(crate) fn close_input(&mut self) {
        self.input.take();
    }

    /// Closes the input, gives the engine `grace` to exit, then kills its
    /// process group. The group also holds tool processes the engine left
    /// running, so a leader that already exited is still cleaned up. A forced
    /// shutdown is not a clean close, even if the leader exited successfully.
    pub(crate) async fn shutdown(&mut self, grace: Duration) -> Option<ExitStatus> {
        self.close_input();
        let status =
            match tokio::time::timeout(grace, self.group.wait_for_exit(&mut self.child)).await {
                Ok(Ok(status)) => Some(status),
                Ok(Err(_)) | Err(_) => {
                    self.group.kill();
                    let _ = self.child.wait().await;
                    None
                }
            };
        // Keep stdout drainable when the reader is waiting for channel capacity.
        self.writer.abort();
        status
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // An owner that is dropped on cancellation or shutdown must not leave
        // its tool processes running.
        self.group.kill();
        let _ = self.child.start_kill();
        self.reader.abort();
        self.writer.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stderr_tail_keeps_the_newest_bytes_and_whole_lines() {
        let tail = StderrTail::default();
        assert_eq!(tail.text(LOG_TAIL), "");
        tail.push(b"first line\nsecond line\n");
        assert_eq!(tail.text(LOG_TAIL), "first line\nsecond line");
        let line = format!("{}\n", "x".repeat(99));
        for _ in 0..TAIL_LIMIT / 100 + 10 {
            tail.push(line.as_bytes());
        }
        tail.push(b"last\n");
        // Only the newest bytes are kept, however much was written.
        assert_eq!(tail.0.bytes.lock().unwrap().len(), TAIL_LIMIT);
        let text = tail.text(LOG_TAIL);
        assert!(text.len() <= LOG_TAIL);
        assert!(text.ends_with("\nlast"));
        assert!(!text.contains("first"));
        assert!(text.lines().all(|line| line == "last" || line.len() == 99));
        // One write larger than the ring keeps its end.
        let big = StderrTail::default();
        let mut bytes = vec![b'a'; TAIL_LIMIT * 2];
        bytes.extend(b"\nend");
        big.push(&bytes);
        assert_eq!(big.0.bytes.lock().unwrap().len(), TAIL_LIMIT);
        assert_eq!(big.text(16), "end");
    }

    #[test]
    fn log_lines_keep_whole_lines_without_control_characters() {
        assert_eq!(
            last_lines("one\ntwo\x1b[31m\r\nthree\n\n", 100),
            "one\ntwo[31m\nthree"
        );
        // A cut right after a line end keeps that whole line.
        assert_eq!(last_lines("alpha\nbeta\ngamma", 10), "beta\ngamma");
        assert_eq!(last_lines("alpha\nbeta\ngamma", 8), "gamma");
        // One long line keeps its end, cut on a character boundary.
        assert_eq!(last_lines("abcdefghij", 4), "ghij");
        assert_eq!(last_lines("ééé", 3), "é");
        assert_eq!(last_lines("", 10), "");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_preserves_frames_waiting_for_channel_capacity() {
        let root = std::env::temp_dir().join(format!("kanto-frames-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let mut process = Process::start(Path::new("/bin/sh"), &["-c".into(),
            "i=0; while [ $i -lt 128 ]; do printf '{\"index\":%s}\\n' \"$i\"; i=$((i+1)); done; : > ready; read line".into()], &root, &[]).unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !root.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let _ = process.shutdown(Duration::ZERO).await;
        let mut count = 0;
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = process.next_frame().await {
                assert_eq!(frame.unwrap()["index"], count);
                count += 1;
            }
        })
        .await
        .unwrap();
        assert_eq!(count, 128);
        drop(process);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// Writes queued frames in order. Dropping the owner's queue ends the input,
/// which lets an engine that reads until EOF exit. A failed write ends the task,
/// and later sends then fail.
async fn write_frames(mut input: ChildStdin, mut queued: mpsc::Receiver<QueuedFrame>) {
    while let Some(frame) = queued.recv().await {
        if input.write_all(&frame.bytes).await.is_err() || input.flush().await.is_err() {
            return;
        }
    }
}

/// Queue wire bytes, never decoded JSON values. In addition to the byte budget,
/// the reader holds at most one line while waiting for capacity.
async fn read_frames(output: ChildStdout, sender: mpsc::Sender<Result<QueuedFrame>>) {
    let mut reader = BufReader::new(output);
    let budget = Arc::new(Semaphore::new(QUEUE_BYTES));
    loop {
        let mut line = Vec::new();
        match read_line(&mut reader, &mut line, FRAME_LIMIT).await {
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => {
                let _ = sender.send(Err(error)).await;
                return;
            }
        }
        let permit = tokio::select! {
            _ = sender.closed() => return,
            permit = budget.clone().acquire_many_owned(line.len() as u32) => {
                let Ok(permit) = permit else { return };
                permit
            }
        };
        if sender
            .send(Ok(QueuedFrame {
                bytes: line.into_boxed_slice(),
                _permit: permit,
            }))
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Appends one newline-terminated line to `line`, without the newline. Returns
/// false at a clean end of stream; an unterminated tail is a truncated frame.
async fn read_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    line: &mut Vec<u8>,
    limit: usize,
) -> Result<bool> {
    loop {
        let available = reader
            .fill_buf()
            .await
            .context("Engine output read failed; outcome unknown.")?;
        if available.is_empty() {
            ensure!(
                line.is_empty(),
                "Engine output ended inside a frame; outcome unknown."
            );
            return Ok(false);
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let content = newline.unwrap_or(available.len());
        ensure!(
            line.len() + content <= limit,
            "Engine output frame exceeds its bound; outcome unknown."
        );
        line.extend_from_slice(&available[..content]);
        let consumed = newline.map_or(available.len(), |at| at + 1);
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(true);
        }
    }
}
