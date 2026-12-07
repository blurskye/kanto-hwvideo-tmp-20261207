//! How much of one core each process a measurement runs through used while its input
//! went: the client (the desktop app, the web viewer's Chromium or this tool), the
//! engine's parent and content processes, the daemon and its input helper. Read from
//! /proc, so only on Linux; elsewhere every sample is empty.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The thread a Kanto live viewer decodes its pictures on.
pub const DECODE_THREAD: &str = "browser-video";

/// A process tree to watch, by what it is: "daemon", "app", "web" or "tool".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub name: String,
    pub pid: u32,
}

impl Root {
    /// "NAME=PID", as --cpu takes it.
    pub fn parse(text: &str) -> Option<Self> {
        let (name, pid) = text.split_once('=')?;
        let name = name.trim();
        let pid = pid.trim().parse().ok().filter(|pid| *pid > 0)?;
        (!name.is_empty()).then(|| Self {
            name: name.to_owned(),
            pid,
        })
    }
}

#[derive(Clone, Debug, Default)]
struct Process {
    ppid: u32,
    /// User and system time of the whole process, threads that ended included.
    ticks: u64,
    /// The program's file name.
    program: String,
    args: Vec<String>,
    /// Each thread's name and ticks, by thread id.
    threads: HashMap<u32, (String, u64)>,
    /// Which root's tree it is in.
    root: usize,
}

/// Every watched process at one moment.
pub struct Snapshot {
    at: u64,
    processes: HashMap<u32, Process>,
}

/// One kind of process over a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoleUse {
    pub role: String,
    pub processes: usize,
    /// % of one core.
    pub percent: f64,
    /// The processes' main threads, % of one core.
    pub main: f64,
    /// Threads by name, busiest first, % of one core.
    pub threads: Vec<(String, f64)>,
}

/// What every watched process used over a window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub seconds: f64,
    pub roles: Vec<RoleUse>,
}

impl Usage {
    fn role(&self, role: &str) -> Option<&RoleUse> {
        self.roles.iter().find(|used| used.role == role)
    }

    /// The roles together, % of one core; None when none of them ran.
    pub fn percent(&self, roles: &[&str]) -> Option<f64> {
        let found: Vec<f64> = roles
            .iter()
            .filter_map(|role| self.role(role))
            .map(|used| used.percent)
            .collect();
        (!found.is_empty()).then(|| found.iter().sum())
    }

    /// The threads of this name in this role.
    pub fn thread(&self, role: &str, name: &str) -> Option<f64> {
        self.role(role)?
            .threads
            .iter()
            .find(|(thread, _)| thread == name)
            .map(|(_, percent)| *percent)
    }

    pub fn main(&self, role: &str) -> Option<f64> {
        self.role(role).map(|used| used.main)
    }

    pub fn json(&self) -> Value {
        json!({
            "seconds": self.seconds,
            "roles": self.roles.iter().map(|used| json!({
                "role": used.role,
                "processes": used.processes,
                "percent": used.percent,
                "main_thread_percent": used.main,
                "threads": used.threads.iter().take(8).map(|(name, percent)| json!({
                    "name": name,
                    "percent": percent,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// The process trees one run watches.
pub struct Watch {
    roots: Vec<Root>,
    /// Clock ticks a second.
    hz: f64,
}

impl Watch {
    pub fn new(roots: Vec<Root>) -> Self {
        // SAFETY: sysconf only reads a system constant.
        #[cfg(unix)]
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        // Only Linux has /proc to read; elsewhere the samples stay empty.
        #[cfg(not(unix))]
        let hz = 100;
        Self {
            roots,
            hz: if hz > 0 { hz as f64 } else { 100.0 },
        }
    }

    /// Every process in the watched trees now.
    pub fn snapshot(&self) -> Snapshot {
        let at = crate::viewer::now_us();
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        if !self.roots.is_empty() {
            for pid in all_pids() {
                if let Some(stat) = read_stat(&format!("/proc/{pid}/stat")) {
                    children.entry(stat.ppid).or_default().push(pid);
                }
            }
        }
        let mut processes = HashMap::new();
        for (index, root) in self.roots.iter().enumerate() {
            let mut queue = vec![root.pid];
            while let Some(pid) = queue.pop() {
                if processes.contains_key(&pid) {
                    continue;
                }
                let Some(process) = read_process(pid, index) else {
                    continue;
                };
                processes.insert(pid, process);
                queue.extend(children.get(&pid).into_iter().flatten().copied());
            }
        }
        Snapshot { at, processes }
    }

    /// What each kind of process used between two snapshots. A process that started in
    /// between counts from its start; one that ended in between is not counted.
    pub fn usage(&self, from: &Snapshot, to: &Snapshot) -> Usage {
        let seconds = to.at.saturating_sub(from.at) as f64 / 1e6;
        if seconds <= 0.0 || self.roots.is_empty() {
            return Usage::default();
        }
        let percent = |now: u64, before: Option<u64>| {
            now.saturating_sub(before.unwrap_or(0)) as f64 / self.hz / seconds * 100.0
        };
        let parents = engine_parents(&to.processes);
        let mut roles: BTreeMap<String, (RoleUse, BTreeMap<String, f64>)> = BTreeMap::new();
        for (pid, process) in &to.processes {
            // A pid used again by a new process starts again from nothing.
            let before = from
                .processes
                .get(pid)
                .filter(|before| before.ticks <= process.ticks);
            let root = &self.roots[process.root];
            let role = role(&root.name, *pid == root.pid, parents.contains(pid), process);
            let (used, threads) = roles.entry(role.clone()).or_insert_with(|| {
                (
                    RoleUse {
                        role,
                        ..RoleUse::default()
                    },
                    BTreeMap::new(),
                )
            });
            used.processes += 1;
            used.percent += percent(process.ticks, before.map(|before| before.ticks));
            for (tid, (name, ticks)) in &process.threads {
                let earlier = before
                    .and_then(|before| before.threads.get(tid))
                    .map(|(_, ticks)| *ticks)
                    .filter(|earlier| earlier <= ticks);
                let thread = percent(*ticks, earlier);
                if tid == pid {
                    used.main += thread;
                }
                *threads.entry(name.clone()).or_default() += thread;
            }
        }
        let mut roles: Vec<RoleUse> = roles
            .into_values()
            .map(|(mut used, threads)| {
                used.threads = threads.into_iter().collect();
                used.threads.sort_by(|a, b| b.1.total_cmp(&a.1));
                used
            })
            .collect();
        roles.sort_by(|a, b| b.percent.total_cmp(&a.percent));
        Usage { seconds, roles }
    }
}

fn has(args: &[String], wanted: &str) -> bool {
    args.iter().any(|arg| arg == wanted)
}

/// The engine's parent processes: the ones its child processes came from. With Firefox's
/// fork server in between, the fork server's parent.
fn engine_parents(processes: &HashMap<u32, Process>) -> HashSet<u32> {
    processes
        .values()
        .filter(|process| has(&process.args, "-contentproc"))
        .map(|process| match processes.get(&process.ppid) {
            Some(fork) if has(&fork.args, "-forkserver") => fork.ppid,
            _ => process.ppid,
        })
        .collect()
}

/// What a process is, from the tree it is in and how it was started.
fn role(root: &str, is_root: bool, engine_parent: bool, process: &Process) -> String {
    let program = process.program.as_str();
    let args = &process.args;
    let role = match root {
        "daemon" => {
            if is_root {
                "daemon"
            } else if has(args, "-contentproc") {
                // Page content runs in "tab" processes; the rest decode media, do the
                // network or other helper work.
                if has(args, "-isForBrowser") || args.last().is_some_and(|arg| arg == "tab") {
                    "engine content"
                } else {
                    "engine helper"
                }
            } else if has(args, "-forkserver") {
                "engine helper"
            } else if engine_parent {
                "engine parent"
            } else if program.trim_end_matches(".exe") == "agentfox" {
                // AgentFox itself, which starts the engine and drives it.
                "engine driver"
            } else if program == "kanto-browser-input" {
                "input helper"
            } else if program == "cage" {
                "engine compositor"
            } else {
                "daemon other"
            }
        }
        "app" => {
            if is_root {
                "app compositor"
            } else if program.starts_with("kanto-desktop") {
                "app"
            } else {
                "app other"
            }
        }
        "web" => {
            if is_root {
                "web compositor"
            } else if has(args, "--type=renderer") {
                "web renderer"
            } else if has(args, "--type=gpu-process") {
                "web gpu"
            } else if args.iter().any(|arg| arg.starts_with("--type=")) {
                "web helper"
            } else if program.contains("chrom") {
                "web browser"
            } else {
                "web other"
            }
        }
        "tool" => {
            if is_root {
                "this tool"
            } else {
                "tool helper"
            }
        }
        other => {
            return if is_root {
                other.to_owned()
            } else {
                format!("{other} child")
            };
        }
    };
    role.to_owned()
}

/// The web viewer's processes, all of them Chromium's.
pub const WEB_ROLES: [&str; 4] = ["web browser", "web renderer", "web gpu", "web helper"];

struct Stat {
    name: String,
    ppid: u32,
    ticks: u64,
}

/// /proc/PID/stat: "pid (name) state ppid ... utime stime ...". The name may hold
/// spaces and brackets, so the fields count from the last ')'.
fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_owned();
    let fields: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    let ppid = fields.get(1)?.parse().ok()?;
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(Stat {
        name,
        ppid,
        ticks: utime + stime,
    })
}

fn read_stat(path: &str) -> Option<Stat> {
    parse_stat(&std::fs::read_to_string(path).ok()?)
}

fn all_pids() -> Vec<u32> {
    std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The file name of a path, without the mark the kernel adds for a deleted program.
fn base_name(path: &str) -> String {
    let path = path.trim_end_matches(" (deleted)");
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn split_args(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

fn read_process(pid: u32, root: usize) -> Option<Process> {
    let stat = read_stat(&format!("/proc/{pid}/stat"))?;
    let args = std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|bytes| split_args(&bytes))
        .unwrap_or_default();
    let program = std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|path| base_name(&path.to_string_lossy()))
        .or_else(|| args.first().map(|arg| base_name(arg)))
        .unwrap_or_else(|| stat.name.clone());
    let mut threads = HashMap::new();
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/task")) {
        for entry in entries.flatten() {
            let Some(tid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some(thread) = read_stat(&format!("/proc/{pid}/task/{tid}/stat")) {
                threads.insert(tid, (thread.name, thread.ticks));
            }
        }
    }
    Some(Process {
        ppid: stat.ppid,
        ticks: stat.ticks,
        program,
        args,
        threads,
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(ppid: u32, program: &str, args: &[&str], root: usize) -> Process {
        Process {
            ppid,
            program: program.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            root,
            ..Process::default()
        }
    }

    #[test]
    fn stat_fields_count_from_the_last_bracket() {
        let line = "4242 (Web Content (1)) S 4100 4242 4100 0 -1 4194560 100 0 0 0 250 70 0 0 20 0 30 0 1000 0 0";
        let stat = parse_stat(line).unwrap();
        assert_eq!(stat.name, "Web Content (1)");
        assert_eq!(stat.ppid, 4100);
        assert_eq!(stat.ticks, 320);
        assert!(parse_stat("4242 (short) S 1").is_none());
        assert_eq!(
            base_name("/nix/store/x/bin/kanto-daemon (deleted)"),
            "kanto-daemon"
        );
        assert_eq!(
            split_args(b"agentfox-bin\0-contentproc\0tab\0"),
            ["agentfox-bin", "-contentproc", "tab"]
        );
    }

    #[test]
    fn roots_are_name_equals_pid() {
        assert_eq!(
            Root::parse("daemon=1234"),
            Some(Root {
                name: "daemon".into(),
                pid: 1234
            })
        );
        assert_eq!(Root::parse("daemon=0"), None);
        assert_eq!(Root::parse("=12"), None);
        assert_eq!(Root::parse("daemon"), None);
    }

    #[test]
    fn processes_are_named_by_their_tree_and_how_they_started() {
        let mut processes = HashMap::new();
        processes.insert(10, process(1, "kanto-daemon", &[], 0));
        processes.insert(11, process(10, "kanto-browser-input", &[], 0));
        processes.insert(12, process(10, "cage", &["cage", "--"], 0));
        processes.insert(17, process(12, "agentfox", &["agentfox", "embed"], 0));
        processes.insert(
            13,
            process(17, "agentfox-bin", &["agentfox-bin", "--kiosk"], 0),
        );
        processes.insert(
            14,
            process(13, "agentfox-bin", &["agentfox-bin", "-forkserver"], 0),
        );
        processes.insert(
            15,
            process(
                14,
                "agentfox-bin",
                &["agentfox-bin", "-contentproc", "-isForBrowser", "7", "tab"],
                0,
            ),
        );
        processes.insert(
            16,
            process(
                13,
                "agentfox-bin",
                &["agentfox-bin", "-contentproc", "9", "rdd"],
                0,
            ),
        );
        let parents = engine_parents(&processes);
        assert_eq!(parents, HashSet::from([13]));
        let named = |pid: u32| {
            role(
                "daemon",
                pid == 10,
                parents.contains(&pid),
                &processes[&pid],
            )
        };
        assert_eq!(named(10), "daemon");
        assert_eq!(named(11), "input helper");
        assert_eq!(named(12), "engine compositor");
        assert_eq!(named(13), "engine parent");
        assert_eq!(named(14), "engine helper");
        assert_eq!(named(15), "engine content");
        assert_eq!(named(16), "engine helper");
        assert_eq!(named(17), "engine driver");

        let app = process(20, "kanto-desktop-native", &[], 1);
        assert_eq!(role("app", false, false, &app), "app");
        assert_eq!(
            role("app", true, false, &process(1, "cage", &[], 1)),
            "app compositor"
        );
        let web = |args: &[&str]| {
            role(
                "web",
                false,
                false,
                &process(30, ".chromium-wrapped", args, 2),
            )
        };
        assert_eq!(web(&["chromium", "--type=renderer"]), "web renderer");
        assert_eq!(web(&["chromium", "--type=gpu-process"]), "web gpu");
        assert_eq!(web(&["chromium", "--type=zygote"]), "web helper");
        assert_eq!(web(&["chromium", "--kiosk"]), "web browser");
        let tool = |is_root: bool, program: &str| {
            role("tool", is_root, false, &process(1, program, &[], 3))
        };
        assert_eq!(tool(true, "kanto-browser-latency"), "this tool");
        assert_eq!(tool(false, "kanto-browser-input"), "tool helper");
        assert_eq!(
            role("lab", false, false, &process(1, "x", &[], 4)),
            "lab child"
        );
    }

    #[test]
    fn use_is_the_ticks_spent_in_the_window_as_a_share_of_one_core() {
        let watch = Watch {
            roots: vec![Root {
                name: "app".into(),
                pid: 1,
            }],
            hz: 100.0,
        };
        let app = |ticks: u64, main: u64, video: u64| {
            let mut app = process(1, "kanto-desktop-native", &[], 0);
            app.ticks = ticks;
            app.threads = HashMap::from([
                (2, ("kanto-desktop-n".to_owned(), main)),
                (3, (DECODE_THREAD.to_owned(), video)),
            ]);
            app
        };
        let cage = process(0, "cage", &[], 0);
        let from = Snapshot {
            at: 1_000_000,
            processes: HashMap::from([(1, cage.clone()), (2, app(500, 200, 300))]),
        };
        // Two seconds later: 100 ticks more, 40 on the main thread and 60 decoding.
        let to = Snapshot {
            at: 3_000_000,
            processes: HashMap::from([(1, cage), (2, app(600, 240, 360))]),
        };
        let usage = watch.usage(&from, &to);
        assert_eq!(usage.seconds, 2.0);
        assert_eq!(usage.percent(&["app"]), Some(50.0));
        assert_eq!(usage.main("app"), Some(20.0));
        assert_eq!(usage.thread("app", DECODE_THREAD), Some(30.0));
        assert_eq!(usage.percent(&["app compositor"]), Some(0.0));
        assert_eq!(usage.percent(&["app", "app compositor"]), Some(50.0));
        assert_eq!(usage.percent(&["engine parent"]), None);
        assert_eq!(usage.roles[0].role, "app");

        // A pid used again by a new process counts from nothing.
        let reused = Snapshot {
            at: 3_000_000,
            processes: HashMap::from([(2, app(50, 10, 40))]),
        };
        assert_eq!(watch.usage(&from, &reused).percent(&["app"]), Some(25.0));
        assert_eq!(watch.usage(&from, &from), Usage::default());
    }
}
