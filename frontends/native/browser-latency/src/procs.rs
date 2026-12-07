//! The daemon's process tree and what it holds open, per system: Linux reads /proc, macOS
//! asks ps and the kernel's proc_pidinfo, Windows asks PowerShell for its process list.
//! Also the browser's per-session folders, to see none are left behind.
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    /// The program's file name.
    pub program: String,
    /// The whole command line, as one string.
    pub command: String,
}

impl Process {
    /// The engine's own process: the browser AgentFox drives over its BiDi pipe. Its
    /// content processes are its children and end with it.
    pub fn is_engine(&self) -> bool {
        self.command.contains("--webdriver-bidi-pipe")
    }

    /// The private compositor a Linux browser draws in.
    pub fn is_cage(&self) -> bool {
        self.program == "cage"
    }

    /// Any process a running browser adds under the daemon.
    pub fn is_browser_part(&self) -> bool {
        let program = self.program.to_ascii_lowercase();
        let program = program.trim_end_matches(".exe");
        self.is_engine()
            || self.command.contains("-contentproc")
            || self.command.contains("agentfox")
            || matches!(
                program,
                "cage"
                    | "agentfox"
                    | "firefox"
                    | "firefox-bin"
                    | "plugin-container"
                    | "kanto-browser-input"
            )
    }
}

/// Every process on the machine now; empty when the system would not say.
pub fn table() -> Vec<Process> {
    system::table()
}

/// The processes below `root`, children first.
pub fn descendants(table: &[Process], root: u32) -> Vec<Process> {
    let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
    for process in table {
        if process.pid != process.ppid {
            children.entry(process.ppid).or_default().push(process);
        }
    }
    let mut found = Vec::new();
    let mut seen = BTreeSet::from([root]);
    let mut queue = vec![root];
    while let Some(parent) = queue.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            if seen.insert(child.pid) {
                found.push((*child).clone());
                queue.push(child.pid);
            }
        }
    }
    found
}

/// Which of `processes` still run: the same pid with the same command line, so a pid the
/// system gave to something new does not count.
pub fn still_running(table: &[Process], processes: &[Process]) -> Vec<Process> {
    processes
        .iter()
        .filter(|old| {
            table
                .iter()
                .any(|now| now.pid == old.pid && now.command == old.command)
        })
        .cloned()
        .collect()
}

/// Ends a process at once, as kill -9 does.
pub fn kill(pid: u32) -> std::io::Result<()> {
    system::kill(pid)
}

/// What one process holds: open files (handles on Windows) and threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub files: u64,
    pub threads: u64,
}

/// None when the system would not say.
pub fn counts(pid: u32) -> Option<Counts> {
    system::counts(pid)
}

/// How much the daemon's open files may differ from the start once everything is
/// closed. Windows counts every handle (threads, events, registry keys), which come and
/// go with the thread pool, so it gets more room.
#[cfg(windows)]
pub const FILE_SLACK: u64 = 16;
#[cfg(not(windows))]
pub const FILE_SLACK: u64 = 2;
pub const THREAD_SLACK: u64 = 2;

/// The browser's per-session folders now: `kanto-browser*` in the temporary folders, and
/// each session's folder in the data folder.
pub fn browser_dirs(data_dir: Option<&Path>) -> BTreeSet<PathBuf> {
    let mut roots = vec![std::env::temp_dir()];
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        roots.push(PathBuf::from(runtime));
    }
    roots.sort();
    roots.dedup();
    let mut found = BTreeSet::new();
    for root in roots {
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("kanto-browser")
            {
                found.insert(entry.path());
            }
        }
    }
    if let Some(data_dir) = data_dir {
        let sessions = data_dir.join("browser").join("sessions");
        for entry in std::fs::read_dir(sessions).into_iter().flatten().flatten() {
            found.insert(entry.path());
        }
    }
    found
}

/// The file name of a program path, either separator.
fn base_name(path: &str) -> String {
    let path = path.trim_end_matches(" (deleted)");
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
}

#[cfg(target_os = "linux")]
mod system {
    use super::{base_name, Counts, Process};

    pub fn table() -> Vec<Process> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(read)
            .collect()
    }

    fn read(pid: u32) -> Option<Process> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (name, ppid) = parse_stat(&stat)?;
        let args: Vec<String> = std::fs::read(format!("/proc/{pid}/cmdline"))
            .unwrap_or_default()
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8_lossy(arg).into_owned())
            .collect();
        let program = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|path| base_name(&path.to_string_lossy()))
            .or_else(|| args.first().map(|arg| base_name(arg)))
            .unwrap_or(name);
        Some(Process {
            pid,
            ppid,
            program,
            command: args.join(" "),
        })
    }

    /// "pid (name) state ppid ...": the name may hold spaces and brackets, so the fields
    /// count from the last ')'.
    pub(super) fn parse_stat(text: &str) -> Option<(String, u32)> {
        let open = text.find('(')?;
        let close = text.rfind(')')?;
        let name = text.get(open + 1..close)?.to_owned();
        let ppid = text
            .get(close + 1..)?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
        Some((name, ppid))
    }

    pub fn kill(pid: u32) -> std::io::Result<()> {
        // SAFETY: kill only sends a signal.
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn counts(pid: u32) -> Option<Counts> {
        let count = |dir: String| {
            std::fs::read_dir(dir)
                .ok()
                .map(|entries| entries.count() as u64)
        };
        Some(Counts {
            files: count(format!("/proc/{pid}/fd"))?,
            threads: count(format!("/proc/{pid}/task"))?,
        })
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::{base_name, Counts, Process};

    pub fn table() -> Vec<Process> {
        let Ok(output) = std::process::Command::new("ps")
            .args(["-axww", "-o", "pid=,ppid=,command="])
            .output()
        else {
            return Vec::new();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(parse_ps)
            .collect()
    }

    /// "  PID  PPID command line".
    pub(super) fn parse_ps(line: &str) -> Option<Process> {
        let line = line.trim_start();
        let (pid, rest) = line.split_once(char::is_whitespace)?;
        let rest = rest.trim_start();
        let (ppid, command) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let command = command.trim().to_owned();
        Some(Process {
            pid: pid.parse().ok()?,
            ppid: ppid.parse().ok()?,
            program: base_name(command.split_whitespace().next().unwrap_or("")),
            command,
        })
    }

    pub fn kill(pid: u32) -> std::io::Result<()> {
        // SAFETY: kill only sends a signal.
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn counts(pid: u32) -> Option<Counts> {
        let pid = libc::c_int::try_from(pid).ok()?;
        // SAFETY: proc_taskinfo is plain data; all zeroes is a valid value.
        let mut task: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: the buffer is one proc_taskinfo of the size given.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut task as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        if got != size {
            return None;
        }
        // SAFETY: a null buffer only asks how large the list may be.
        let need =
            unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if need < 0 {
            return None;
        }
        let entry = std::mem::size_of::<libc::proc_fdinfo>();
        // Room for files opened between the two calls.
        let mut list: Vec<libc::proc_fdinfo> = Vec::with_capacity(need as usize / entry + 32);
        let room = libc::c_int::try_from(list.capacity() * entry).ok()?;
        // SAFETY: the buffer has room for `room` bytes of proc_fdinfo entries.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                list.as_mut_ptr().cast(),
                room,
            )
        };
        if got < 0 {
            return None;
        }
        Some(Counts {
            files: got as u64 / entry as u64,
            threads: u64::try_from(task.pti_threadnum).unwrap_or(0),
        })
    }
}

#[cfg(windows)]
mod system {
    use super::{base_name, Counts, Process};
    use serde_json::Value;

    /// One PowerShell query of Win32_Process, as JSON.
    fn query(filter: Option<u32>) -> Vec<Value> {
        let filter = filter
            .map(|pid| format!(" -Filter \"ProcessId={pid}\""))
            .unwrap_or_default();
        let script = format!(
            "Get-CimInstance Win32_Process{filter} | Select-Object \
             ProcessId,ParentProcessId,Name,CommandLine,ThreadCount,HandleCount | \
             ConvertTo-Json -Compress"
        );
        let Ok(output) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        else {
            return Vec::new();
        };
        parse(&String::from_utf8_lossy(&output.stdout))
    }

    /// ConvertTo-Json gives one object for one process and an array for more.
    pub(super) fn parse(text: &str) -> Vec<Value> {
        match serde_json::from_str::<Value>(text.trim()) {
            Ok(Value::Array(items)) => items,
            Ok(item @ Value::Object(_)) => vec![item],
            _ => Vec::new(),
        }
    }

    pub(super) fn process(item: &Value) -> Option<Process> {
        let number = |key: &str| item[key].as_u64().and_then(|n| u32::try_from(n).ok());
        let name = item["Name"].as_str().unwrap_or_default();
        Some(Process {
            pid: number("ProcessId")?,
            ppid: number("ParentProcessId").unwrap_or(0),
            program: base_name(name),
            command: item["CommandLine"].as_str().unwrap_or(name).to_owned(),
        })
    }

    pub fn table() -> Vec<Process> {
        query(None).iter().filter_map(process).collect()
    }

    pub fn kill(pid: u32) -> std::io::Result<()> {
        let status = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "taskkill could not end process {pid}"
            )))
        }
    }

    pub fn counts(pid: u32) -> Option<Counts> {
        let item = query(Some(pid)).into_iter().next()?;
        Some(Counts {
            files: item["HandleCount"].as_u64()?,
            threads: item["ThreadCount"].as_u64()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, ppid: u32, program: &str, command: &str) -> Process {
        Process {
            pid,
            ppid,
            program: program.into(),
            command: command.into(),
        }
    }

    #[test]
    fn descendants_walk_the_whole_tree_below_the_root() {
        let table = [
            process(1, 0, "init", "init"),
            process(10, 1, "kanto-daemon", "kanto-daemon --managed-daemon"),
            process(11, 10, "cage", "cage -- agentfox embed"),
            process(12, 11, "agentfox", "agentfox embed"),
            process(
                13,
                12,
                "agentfox-engine",
                "engine --webdriver-bidi-pipe -profile x",
            ),
            process(14, 13, "agentfox-engine", "engine -contentproc 3"),
            process(20, 1, "other", "other"),
        ];
        let below: Vec<u32> = descendants(&table, 10).iter().map(|p| p.pid).collect();
        assert_eq!(below.len(), 4);
        for pid in [11, 12, 13, 14] {
            assert!(below.contains(&pid));
        }
        let engine: Vec<_> = descendants(&table, 10)
            .into_iter()
            .filter(Process::is_engine)
            .collect();
        assert_eq!(engine.len(), 1);
        assert_eq!(engine[0].pid, 13);
        assert!(table[2].is_cage() && table[2].is_browser_part());
        assert!(table[5].is_browser_part());
        assert!(!table[6].is_browser_part());
        // The engine plays into its own sound sink; a sound server is none of the browser.
        assert!(!process(30, 10, "pulseaudio", "pulseaudio -n").is_browser_part());
    }

    #[test]
    fn a_reused_pid_is_not_the_old_process() {
        let old = [process(5, 1, "cage", "cage -- agentfox embed")];
        let now = [process(5, 1, "bash", "bash")];
        assert!(still_running(&now, &old).is_empty());
        assert_eq!(still_running(&old, &old), old);
    }

    #[test]
    fn program_names_drop_either_separator() {
        assert_eq!(base_name("/usr/bin/cage"), "cage");
        assert_eq!(base_name("C:\\Kanto\\agentfox.exe"), "agentfox.exe");
        assert_eq!(base_name("/opt/x (deleted)"), "x");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_names_may_hold_spaces_and_brackets() {
        assert_eq!(
            system::parse_stat("42 (a (b) c) S 7 42 42 0"),
            Some(("a (b) c".into(), 7))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ps_lines_split_into_pid_ppid_and_command() {
        let process = system::parse_ps("  512   1 /Applications/K.app/agentfox embed --x").unwrap();
        assert_eq!((process.pid, process.ppid), (512, 1));
        assert_eq!(process.program, "agentfox");
        assert_eq!(process.command, "/Applications/K.app/agentfox embed --x");
    }

    #[cfg(windows)]
    #[test]
    fn powershell_gives_one_object_or_an_array() {
        let one = r#"{"ProcessId":4,"ParentProcessId":0,"Name":"System","CommandLine":null}"#;
        let items = system::parse(one);
        assert_eq!(items.len(), 1);
        let process = system::process(&items[0]).unwrap();
        assert_eq!(process.command, "System");
        let many = format!("[{one},{one}]");
        assert_eq!(system::parse(&many).len(), 2);
    }
}
