//! Starting the engine and owning its process until it exits.
//!
//! The engine reads WebDriver BiDi commands on its fd 3 and writes events on
//! fd 4; on Windows it uses the pipe handles named by AGENTFOX_PIPE_READ and
//! AGENTFOX_PIPE_WRITE. It must never outlive this process. Linux asks the
//! kernel (PR_SET_PDEATHSIG, from a thread that lives as long as the process),
//! macOS runs a small watcher process, and Windows puts the engine in a job
//! that kills it when this process's handle to the job closes. When the pipe
//! closes the engine quits on its own as well.

use super::*;

use std::process::ExitStatus;

/// How much of the engine's stderr is kept for failure reports.
const STDERR_TAIL: usize = 16 * 1024;

/// The last lines the engine wrote to stderr.
#[derive(Clone, Default)]
pub(super) struct StderrTail(Arc<StdMutex<String>>);

impl StderrTail {
    pub(super) fn push_line(&self, line: &str) {
        let mut text = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        text.push_str(line);
        text.push('\n');
        keep_tail(&mut text, STDERR_TAIL);
    }

    pub(super) fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }
}

/// Drops the front of `text` once it is twice `limit`, keeping the last
/// `limit` bytes (cut on a character boundary).
fn keep_tail(text: &mut String, limit: usize) {
    if text.len() > limit * 2 {
        let cut = text.ceil_char_boundary(text.len() - limit);
        text.drain(..cut);
    }
}

/// The started engine: its process, its stderr and, for the pipe transport,
/// the BiDi pipe (events from the engine, commands to it).
pub(super) struct SpawnedEngine {
    pub(super) process: EngineProcess,
    pub(super) stderr: PipeReader,
    pub(super) pipe: Option<(PipeReader, PipeWriter)>,
}

pub(super) struct EngineProcess {
    #[cfg(unix)]
    child: Child,
    /// Kills the engine when this process dies (macOS has no PR_SET_PDEATHSIG).
    #[cfg(target_os = "macos")]
    watcher: Option<std::process::Child>,
    #[cfg(windows)]
    engine: windows::Engine,
}

impl EngineProcess {
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn from_child(child: Child) -> Self {
        Self {
            child,
            #[cfg(target_os = "macos")]
            watcher: None,
        }
    }

    /// The process id while it runs.
    pub(super) fn id(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            self.child.id()
        }
        #[cfg(windows)]
        {
            self.engine.id()
        }
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(unix)]
        {
            self.child.try_wait()
        }
        #[cfg(windows)]
        {
            self.engine.try_wait()
        }
    }

    pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
        #[cfg(unix)]
        {
            self.child.wait().await
        }
        #[cfg(windows)]
        {
            loop {
                if let Some(status) = self.engine.try_wait()? {
                    return Ok(status);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    /// Kills the engine (on Windows its whole process tree) and reaps it.
    pub(super) async fn kill(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.child.kill().await
        }
        #[cfg(windows)]
        {
            self.engine.start_kill()?;
            self.wait().await.map(|_| ())
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for EngineProcess {
    fn drop(&mut self) {
        // The engine goes with this handle (kill on drop); its watcher has nothing left to do.
        if let Some(mut watcher) = self.watcher.take() {
            let _ = watcher.kill();
            let _ = watcher.wait();
        }
    }
}

/// Starts the engine `command` (program, arguments and environment already
/// set). With `pipe` the engine gets the BiDi pipe. `cgroup_fd` (Linux only)
/// moves the engine into its resource scope before it runs.
pub(super) async fn spawn(
    command: Command,
    pipe: bool,
    cgroup_fd: Option<i32>,
) -> io::Result<SpawnedEngine> {
    #[cfg(unix)]
    {
        spawn_unix(command, pipe, cgroup_fd).await
    }
    #[cfg(windows)]
    {
        let _ = cgroup_fd;
        windows::spawn(command.as_std(), pipe)
    }
}

/// A close-on-exec copy of `fd` numbered 5 or above, so dup2 to 3 and 4 in the
/// child can never clobber it.
#[cfg(unix)]
pub(super) fn exec_fd(fd: RawFd) -> Result<OwnedFd, String> {
    let duplicated = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 5) };
    if duplicated == -1 {
        return Err(format!(
            "duplicate child pipe descriptor: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(duplicated) })
}

#[cfg(unix)]
fn async_stream(stream: StdUnixStream) -> io::Result<UnixStream> {
    stream.set_nonblocking(true)?;
    UnixStream::from_std(stream)
}

#[cfg(unix)]
async fn spawn_unix(
    mut command: Command,
    pipe: bool,
    cgroup_fd: Option<i32>,
) -> io::Result<SpawnedEngine> {
    let pipes = if pipe {
        let (command_parent, command_child) = StdUnixStream::pair()?;
        let (event_child, event_parent) = StdUnixStream::pair()?;
        let command_exec = exec_fd(command_child.as_raw_fd()).map_err(io::Error::other)?;
        let event_exec = exec_fd(event_child.as_raw_fd()).map_err(io::Error::other)?;
        drop(command_child);
        drop(event_child);
        Some((command_parent, event_parent, command_exec, event_exec))
    } else {
        None
    };
    let child_fds = pipes
        .as_ref()
        .map(|(_, _, command_exec, event_exec)| (command_exec.as_raw_fd(), event_exec.as_raw_fd()));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(not(target_os = "linux"))]
    let _ = cgroup_fd;
    let broker_pid = unsafe { libc::getpid() };
    unsafe {
        command.pre_exec(move || {
            libc::umask(0o077);
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != broker_pid {
                return Err(io::Error::from(io::ErrorKind::BrokenPipe));
            }
            #[cfg(target_os = "linux")]
            if let Some(fd) = cgroup_fd {
                let moved = libc::write(fd, b"0\n".as_ptr().cast(), 2);
                if moved != 2 {
                    return Err(if moved == -1 {
                        io::Error::last_os_error()
                    } else {
                        io::Error::from(io::ErrorKind::WriteZero)
                    });
                }
            }
            if let Some((command_fd, event_fd)) = child_fds {
                if libc::dup2(command_fd, 3) == -1 || libc::dup2(event_fd, 4) == -1 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = spawn_steady(command).await?;
    // The child has its copies now.
    let pipe = match pipes {
        Some((command_parent, event_parent, command_exec, event_exec)) => {
            drop(command_exec);
            drop(event_exec);
            let events: PipeReader = Box::new(async_stream(event_parent)?);
            let commands: PipeWriter = Box::new(async_stream(command_parent)?);
            Some((events, commands))
        }
        None => None,
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill().await;
        return Err(io::Error::other("browser stderr pipe missing"));
    };
    #[cfg(target_os = "macos")]
    let watcher = match child.id() {
        Some(pid) => match macos::watch(pid) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                let _ = child.kill().await;
                return Err(io::Error::other(format!("watch the browser: {error}")));
            }
        },
        None => None,
    };
    Ok(SpawnedEngine {
        process: EngineProcess {
            child,
            #[cfg(target_os = "macos")]
            watcher,
        },
        stderr: Box::new(stderr),
        pipe,
    })
}

/// Linux sends PR_SET_PDEATHSIG when the *thread* that forked the child exits,
/// not the process. Tokio's worker threads come and go, so every child that
/// asks for it is forked from one thread that lives as long as this process.
#[cfg(target_os = "linux")]
pub(super) async fn spawn_steady(command: Command) -> io::Result<Child> {
    use std::sync::{mpsc as std_mpsc, OnceLock};
    type Job = (
        Command,
        tokio::runtime::Handle,
        oneshot::Sender<io::Result<Child>>,
    );
    static SPAWNER: OnceLock<Result<std_mpsc::Sender<Job>, String>> = OnceLock::new();
    let spawner = SPAWNER.get_or_init(|| {
        let (jobs, queue) = std_mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("agentfox-spawner".into())
            .spawn(move || {
                for (mut command, runtime, reply) in queue {
                    let _runtime = runtime.enter();
                    let _ = reply.send(command.spawn());
                }
            })
            .map(|_| jobs)
            .map_err(|error| error.to_string())
    });
    let spawner = spawner
        .as_ref()
        .map_err(|error| io::Error::other(format!("start the spawner thread: {error}")))?;
    let (reply, result) = oneshot::channel();
    spawner
        .send((command, tokio::runtime::Handle::current(), reply))
        .map_err(|_| io::Error::other("the spawner thread stopped"))?;
    result
        .await
        .map_err(|_| io::Error::other("the spawner thread stopped"))?
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) async fn spawn_steady(mut command: Command) -> io::Result<Child> {
    command.spawn()
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io;
    use std::process::{Child, Command, ExitCode, Stdio};

    /// Starts `agentfox engine-watch <this pid> <engine pid>`.
    pub(super) fn watch(engine: u32) -> io::Result<Child> {
        Command::new(std::env::current_exe()?)
            .arg("engine-watch")
            .arg(std::process::id().to_string())
            .arg(engine.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    fn exit_event(pid: u32) -> libc::kevent {
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        event.ident = pid as libc::uintptr_t;
        event.filter = libc::EVFILT_PROC;
        event.flags = libc::EV_ADD | libc::EV_ONESHOT;
        event.fflags = libc::NOTE_EXIT;
        event
    }

    /// False when the process is already gone.
    fn register(queue: i32, pid: u32) -> bool {
        let change = exit_event(pid);
        unsafe { libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) == 0 }
    }

    fn kill(engine: u32) {
        unsafe { libc::kill(engine as libc::pid_t, libc::SIGKILL) };
    }

    /// Waits for the embedder or the engine to exit. When the embedder goes
    /// first the engine is killed; when the engine goes first there is nothing
    /// left to do.
    pub(crate) fn run(embedder: u32, engine: u32) -> ExitCode {
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return ExitCode::FAILURE;
        }
        if !register(queue, engine) {
            return ExitCode::SUCCESS;
        }
        if !register(queue, embedder) || unsafe { libc::getppid() } as u32 != embedder {
            kill(engine);
            return ExitCode::SUCCESS;
        }
        loop {
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            let count = unsafe {
                libc::kevent(queue, std::ptr::null(), 0, &mut event, 1, std::ptr::null())
            };
            if count < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return ExitCode::FAILURE;
            }
            if count == 1 {
                if event.ident == embedder as libc::uintptr_t {
                    kill(engine);
                }
                return ExitCode::SUCCESS;
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::run as watch_main;

#[cfg(windows)]
mod windows {
    use std::ffi::{c_void, OsStr, OsString};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::os::windows::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, ResumeThread, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject, CREATE_SUSPENDED,
        CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    };

    use super::{PipeReader, PipeWriter, SpawnedEngine};

    pub(super) struct Engine {
        process: OwnedHandle,
        /// Kills every engine process when the last handle closes, so the
        /// engine dies with this process however it ends.
        job: OwnedHandle,
        pid: u32,
        status: Option<ExitStatus>,
    }

    impl Engine {
        pub(super) fn id(&self) -> Option<u32> {
            self.status.is_none().then_some(self.pid)
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.status {
                return Ok(Some(status));
            }
            let process = self.process.as_raw_handle() as HANDLE;
            match unsafe { WaitForSingleObject(process, 0) } {
                WAIT_OBJECT_0 => {
                    let mut code = 0u32;
                    if unsafe { GetExitCodeProcess(process, &mut code) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let status = ExitStatus::from_raw(code);
                    self.status = Some(status);
                    Ok(Some(status))
                }
                WAIT_TIMEOUT => Ok(None),
                _ => Err(io::Error::last_os_error()),
            }
        }

        pub(super) fn start_kill(&mut self) -> io::Result<()> {
            if self.status.is_some() {
                return Ok(());
            }
            if unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            let _ = self.start_kill();
        }
    }

    fn handle(owned: &OwnedHandle) -> HANDLE {
        owned.as_raw_handle() as HANDLE
    }

    fn owned(raw: HANDLE) -> OwnedHandle {
        unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) }
    }

    /// An anonymous pipe (read end, write end); neither end is inherited until marked.
    fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
        let mut read: HANDLE = null_mut();
        let mut write: HANDLE = null_mut();
        if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((owned(read), owned(write)))
    }

    fn inheritable(owned: &OwnedHandle) -> io::Result<()> {
        if unsafe { SetHandleInformation(handle(owned), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The handles the engine may inherit, each once: Windows refuses a list with
    /// a repeated or null handle.
    pub(super) fn handle_list(handles: &[usize]) -> Vec<usize> {
        let mut list = Vec::with_capacity(handles.len());
        for handle in handles {
            if *handle != 0 && !list.contains(handle) {
                list.push(*handle);
            }
        }
        list
    }

    /// One argument for the Microsoft C runtime's command-line parser: quoted
    /// when it is empty or has a space or tab; backslashes doubled only before a
    /// quote.
    fn append_argument(line: &mut Vec<u16>, argument: &OsStr, force_quotes: bool) {
        const QUOTE: u16 = b'"' as u16;
        const BACKSLASH: u16 = b'\\' as u16;
        let quote = force_quotes
            || argument.is_empty()
            || argument
                .encode_wide()
                .any(|unit| unit == b' ' as u16 || unit == b'\t' as u16);
        if quote {
            line.push(QUOTE);
        }
        let mut backslashes = 0;
        for unit in argument.encode_wide() {
            if unit == BACKSLASH {
                backslashes += 1;
            } else {
                if unit == QUOTE {
                    line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                }
                backslashes = 0;
            }
            line.push(unit);
        }
        if quote {
            line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
            line.push(QUOTE);
        }
    }

    /// The NUL-terminated command line: the program, always quoted, then each argument.
    pub(super) fn command_line(program: &OsStr, arguments: &[&OsStr]) -> Vec<u16> {
        let mut line = Vec::new();
        append_argument(&mut line, program, true);
        for argument in arguments {
            line.push(b' ' as u16);
            append_argument(&mut line, argument, false);
        }
        line.push(0);
        line
    }

    /// The environment block: `base` with `changes` applied (`None` removes),
    /// sorted by name without regard to case, as Windows expects.
    pub(super) fn environment_block(
        base: impl IntoIterator<Item = (OsString, OsString)>,
        changes: impl IntoIterator<Item = (OsString, Option<OsString>)>,
    ) -> Vec<u16> {
        let mut variables = std::collections::BTreeMap::new();
        let key = |name: &OsStr| name.to_string_lossy().to_uppercase();
        for (name, value) in base {
            variables.insert(key(&name), (name, value));
        }
        for (name, value) in changes {
            match value {
                Some(value) => {
                    variables.insert(key(&name), (name, value));
                }
                None => {
                    variables.remove(&key(&name));
                }
            }
        }
        let mut block = Vec::new();
        for (name, value) in variables.into_values() {
            block.extend(name.encode_wide());
            block.push(b'=' as u16);
            block.extend(value.encode_wide());
            block.push(0);
        }
        if block.is_empty() {
            block.push(0);
        }
        block.push(0);
        block
    }

    fn wide(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain([0]).collect()
    }

    /// The attribute list that limits inheritance to the given handles.
    struct AttributeList {
        buffer: Vec<usize>,
        /// The list keeps a pointer to this array until it is deleted.
        _handles: Vec<HANDLE>,
    }

    impl AttributeList {
        fn new(handles: Vec<HANDLE>) -> io::Result<Self> {
            let mut size = 0usize;
            unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
            if size == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
            if unsafe {
                InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), 1, 0, &mut size)
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let mut list = Self {
                buffer,
                _handles: handles,
            };
            if unsafe {
                UpdateProcThreadAttribute(
                    list.as_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    list._handles.as_ptr().cast(),
                    list._handles.len() * size_of::<HANDLE>(),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(list)
        }

        fn as_ptr(&mut self) -> *mut c_void {
            self.buffer.as_mut_ptr().cast()
        }
    }

    impl Drop for AttributeList {
        fn drop(&mut self) {
            unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
        }
    }

    fn job() -> io::Result<OwnedHandle> {
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = owned(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // Breakaway stays allowed: Firefox's sandbox may start its children in jobs
        // of their own, and they exit with the engine anyway.
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if unsafe {
            SetInformationJobObject(
                handle(&job),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(super) fn spawn(
        command: &std::process::Command,
        with_pipe: bool,
    ) -> io::Result<SpawnedEngine> {
        // Engine-side ends are marked inheritable; this side's ends never are.
        let bidi = if with_pipe {
            let (engine_read, commands) = pipe()?;
            let (events, engine_write) = pipe()?;
            inheritable(&engine_read)?;
            inheritable(&engine_write)?;
            Some((engine_read, engine_write, events, commands))
        } else {
            None
        };
        let (stderr, engine_stderr) = pipe()?;
        inheritable(&engine_stderr)?;
        let null_device: OwnedHandle = OpenOptions::new()
            .read(true)
            .write(true)
            .open("NUL")?
            .into();
        inheritable(&null_device)?;

        let mut changes: Vec<(OsString, Option<OsString>)> = command
            .get_envs()
            .map(|(name, value)| (name.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        let mut inherited = vec![
            handle(&null_device) as usize,
            handle(&engine_stderr) as usize,
        ];
        if let Some((engine_read, engine_write, _, _)) = bidi.as_ref() {
            changes.push((
                "AGENTFOX_PIPE_READ".into(),
                Some((handle(engine_read) as usize).to_string().into()),
            ));
            changes.push((
                "AGENTFOX_PIPE_WRITE".into(),
                Some((handle(engine_write) as usize).to_string().into()),
            ));
            inherited.push(handle(engine_read) as usize);
            inherited.push(handle(engine_write) as usize);
        }
        let mut environment = environment_block(std::env::vars_os(), changes);
        let program = command.get_program();
        let arguments: Vec<&OsStr> = command.get_args().collect();
        let mut line = command_line(program, &arguments);
        let application = wide(program);
        let directory = command.get_current_dir().map(|dir| wide(dir.as_os_str()));
        let mut attributes = AttributeList::new(
            handle_list(&inherited)
                .into_iter()
                .map(|value| value as HANDLE)
                .collect(),
        )?;

        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handle(&null_device);
        startup.StartupInfo.hStdOutput = handle(&null_device);
        startup.StartupInfo.hStdError = handle(&engine_stderr);
        startup.lpAttributeList = attributes.as_ptr();
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // Suspended until it is in the job, so no child can start outside it.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_mut_ptr().cast::<c_void>(),
                directory.as_ref().map_or(null(), |dir| dir.as_ptr()),
                (&raw const startup).cast::<STARTUPINFOW>(),
                &mut info,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        let process = owned(info.hProcess);
        let thread = owned(info.hThread);
        let started = (|| {
            let job = job()?;
            if unsafe { AssignProcessToJobObject(handle(&job), handle(&process)) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if unsafe { ResumeThread(handle(&thread)) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        })();
        drop(thread);
        let job = match started {
            Ok(job) => job,
            Err(error) => {
                unsafe { TerminateProcess(handle(&process), 1) };
                return Err(error);
            }
        };
        drop(attributes);
        // The engine holds its own copies now.
        drop(engine_stderr);
        drop(null_device);
        let bidi = bidi.map(|(engine_read, engine_write, events, commands)| {
            drop(engine_read);
            drop(engine_write);
            let events: PipeReader = Box::new(tokio::fs::File::from_std(File::from(events)));
            let commands: PipeWriter = Box::new(tokio::fs::File::from_std(File::from(commands)));
            (events, commands)
        });
        Ok(SpawnedEngine {
            process: super::EngineProcess {
                engine: Engine {
                    process,
                    job,
                    pid: info.dwProcessId,
                    status: None,
                },
            },
            stderr: Box::new(tokio::fs::File::from_std(File::from(stderr))),
            pipe: bidi,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_handle_list_names_each_handle_once_and_never_null() {
            assert_eq!(handle_list(&[8, 12, 8, 0, 16, 12]), vec![8, 12, 16]);
            assert!(handle_list(&[0, 0]).is_empty());
        }

        #[test]
        fn the_command_line_quotes_like_the_c_runtime() {
            let text = |line: Vec<u16>| String::from_utf16(&line[..line.len() - 1]).unwrap();
            assert_eq!(
                text(command_line(
                    OsStr::new(r"C:\Program Files\AgentFox\agentfox.exe"),
                    &[
                        OsStr::new("--profile"),
                        OsStr::new(r"C:\Users\me\a b\"),
                        OsStr::new(""),
                        OsStr::new(r#"say "hi""#),
                        OsStr::new(r"plain\path"),
                    ],
                )),
                r#""C:\Program Files\AgentFox\agentfox.exe" --profile "C:\Users\me\a b\\" "" "say \"hi\"" plain\path"#
            );
        }

        #[test]
        fn the_environment_block_is_sorted_and_applies_changes() {
            let block = environment_block(
                [
                    ("Path".into(), "C:\\bin".into()),
                    ("AGENTFOX_SECRET".into(), "x".into()),
                    ("b".into(), "2".into()),
                ],
                [
                    ("AGENTFOX_SECRET".into(), None),
                    ("a".into(), Some("1".into())),
                    ("PATH".into(), Some("D:\\bin".into())),
                ],
            );
            let text = String::from_utf16(&block).unwrap();
            assert_eq!(text, "a=1\0b=2\0PATH=D:\\bin\0\0");
            assert_eq!(environment_block([], []), vec![0, 0]);
        }
    }
}
