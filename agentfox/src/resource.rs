use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CPU_PERIOD_US: u64 = 100_000;
const ENV_CPU: &str = "AGENTFOX_CGROUP_CPU_PERCENT";
const ENV_MEMORY_HIGH: &str = "AGENTFOX_CGROUP_MEMORY_HIGH";
const ENV_MEMORY_MAX: &str = "AGENTFOX_CGROUP_MEMORY_MAX";
const ENV_PIDS_MAX: &str = "AGENTFOX_CGROUP_PIDS_MAX";

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BrowserLimits {
    pub cpu_percent: Option<u32>,
    pub memory_high: Option<u64>,
    pub memory_max: Option<u64>,
    pub pids_max: Option<u64>,
}

impl BrowserLimits {
    pub fn from_env() -> Result<Option<Self>, String> {
        let present = [ENV_CPU, ENV_MEMORY_HIGH, ENV_MEMORY_MAX, ENV_PIDS_MAX]
            .iter()
            .any(|name| std::env::var_os(name).is_some());
        if !present {
            return Ok(None);
        }
        let limits = Self {
            cpu_percent: parse_env(ENV_CPU, parse_positive_u32)?,
            memory_high: parse_env(ENV_MEMORY_HIGH, parse_bytes)?,
            memory_max: parse_env(ENV_MEMORY_MAX, parse_bytes)?,
            pids_max: parse_env(ENV_PIDS_MAX, parse_positive_u64)?,
        };
        limits.validate()?;
        Ok(Some(limits))
    }

    fn validate(&self) -> Result<(), String> {
        if let (Some(high), Some(max)) = (self.memory_high, self.memory_max) {
            if high > max {
                return Err(format!(
                    "{ENV_MEMORY_HIGH} ({high}) must not exceed {ENV_MEMORY_MAX} ({max})"
                ));
            }
        }
        if let Some(percent) = self.cpu_percent {
            u64::from(percent)
                .checked_mul(CPU_PERIOD_US / 100)
                .ok_or_else(|| format!("{ENV_CPU} is too large"))?;
        }
        Ok(())
    }
}

pub struct CgroupScope {
    path: PathBuf,
    attach: Option<File>,
    cleaned: bool,
}

impl CgroupScope {
    pub fn create(profile: &Path, limits: &BrowserLimits) -> Result<Self, String> {
        limits.validate()?;
        let root = delegated_root()?;
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let profile_name = profile
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("profile");
        let name = format!(
            "agentfox-{}-{}-{nonce}.scope",
            safe_name(profile_name),
            std::process::id()
        );
        let path = root.join(name);
        fs::create_dir(&path)
            .map_err(|error| format!("create browser cgroup {}: {error}", path.display()))?;

        let result = (|| {
            let attach = OpenOptions::new()
                .write(true)
                .open(path.join("cgroup.procs"))
                .map_err(|error| format!("open browser cgroup.procs: {error}"))?;
            let scope = Self {
                path: path.clone(),
                attach: Some(attach),
                cleaned: false,
            };
            scope.update(limits)?;
            Ok(scope)
        })();
        if result.is_err() {
            let _ = fs::remove_dir(&path);
        }
        result
    }

    #[cfg(target_os = "linux")]
    pub fn attach_fd(&self) -> RawFd {
        self.attach
            .as_ref()
            .expect("cgroup attach descriptor is available before launch")
            .as_raw_fd()
    }

    pub fn update(&self, limits: &BrowserLimits) -> Result<(), String> {
        limits.validate()?;
        apply_limits(&self.path, limits)
    }

    pub fn snapshot(&self, browser_pid: Option<u32>) -> Result<Value, String> {
        let processes = read_numbers(self.path.join("cgroup.procs"))?;
        let browser_member = browser_pid
            .map(|pid| processes.contains(&u64::from(pid)))
            .unwrap_or(false);
        Ok(json!({
            "limited": true,
            "path": self.path,
            "browserPid": browser_pid,
            "browserMember": browser_member,
            "brokerOutside": !processes.contains(&u64::from(std::process::id())),
            "processes": processes,
            "limits": {
                "cpu.max": read_trimmed(self.path.join("cpu.max"))?,
                "memory.high": read_trimmed(self.path.join("memory.high"))?,
                "memory.max": read_trimmed(self.path.join("memory.max"))?,
                "pids.max": read_trimmed(self.path.join("pids.max"))?,
            },
            "usage": {
                "memory.current": read_optional(self.path.join("memory.current")),
                "pids.current": read_optional(self.path.join("pids.current")),
            },
            "events": {
                "cgroup": read_keyed(self.path.join("cgroup.events")),
                "memory": read_keyed(self.path.join("memory.events")),
                "pids": read_keyed(self.path.join("pids.events")),
            },
            "pressure": {
                "cpu": read_optional(self.path.join("cpu.pressure")),
                "memory": read_optional(self.path.join("memory.pressure")),
                "io": read_optional(self.path.join("io.pressure")),
            }
        }))
    }

    pub async fn cleanup(mut self, timeout: Duration) -> Result<(), String> {
        self.attach = None;
        let deadline = Instant::now() + timeout;
        while populated(&self.path)? && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if populated(&self.path)? {
            let kill = self.path.join("cgroup.kill");
            if kill.exists() {
                write_control(&kill, "1")?;
                let kill_deadline = Instant::now() + Duration::from_secs(2);
                while populated(&self.path)? && Instant::now() < kill_deadline {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        if populated(&self.path)? {
            return Err(format!(
                "browser cgroup {} is still populated",
                self.path.display()
            ));
        }
        fs::remove_dir(&self.path)
            .map_err(|error| format!("remove browser cgroup {}: {error}", self.path.display()))?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for CgroupScope {
    fn drop(&mut self) {
        if !self.cleaned {
            self.attach = None;
            let _ = fs::remove_dir(&self.path);
        }
    }
}

/// Browser limits need a delegated cgroup v2 tree, which only Linux has.
#[cfg(not(target_os = "linux"))]
fn delegated_root() -> Result<PathBuf, String> {
    Err("Browser resource limits are not available on this system.".into())
}

#[cfg(target_os = "linux")]
fn delegated_root() -> Result<PathBuf, String> {
    if let Some(root) = std::env::var_os("AGENTFOX_CGROUP_ROOT") {
        return validate_root(PathBuf::from(root));
    }
    let own = fs::read_to_string("/proc/self/cgroup")
        .map_err(|error| format!("read /proc/self/cgroup: {error}"))?;
    for line in own.lines() {
        let Some(relative) = line.strip_prefix("0::/") else {
            continue;
        };
        let mut root = PathBuf::from("/sys/fs/cgroup");
        for component in Path::new(relative).components() {
            root.push(component);
            if component.as_os_str() == "app.slice" {
                return validate_root(root);
            }
        }
    }
    let uid = unsafe { libc::geteuid() };
    validate_root(PathBuf::from(format!(
        "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/app.slice"
    )))
}

fn validate_root(root: PathBuf) -> Result<PathBuf, String> {
    if !root.join("cgroup.controllers").is_file() {
        return Err(format!(
            "{} is not a delegated cgroup v2 root",
            root.display()
        ));
    }
    Ok(root)
}

fn apply_limits(path: &Path, limits: &BrowserLimits) -> Result<(), String> {
    limits.validate()?;
    let cpu = limits
        .cpu_percent
        .map(|percent| format!("{} {CPU_PERIOD_US}", u64::from(percent) * 1_000))
        .unwrap_or_else(|| format!("max {CPU_PERIOD_US}"));
    write_control(&path.join("cpu.max"), &cpu)?;
    write_control(&path.join("memory.max"), &limit_value(limits.memory_max))?;
    write_control(&path.join("memory.high"), &limit_value(limits.memory_high))?;
    write_control(&path.join("pids.max"), &limit_value(limits.pids_max))?;
    Ok(())
}

fn limit_value(value: Option<u64>) -> String {
    value.map_or_else(|| "max".into(), |value| value.to_string())
}

fn write_control(path: &Path, value: &str) -> Result<(), String> {
    fs::write(path, value).map_err(|error| format!("write {}={value}: {error}", path.display()))
}

fn populated(path: &Path) -> Result<bool, String> {
    let events = read_keyed_result(path.join("cgroup.events"))?;
    if let Some(value) = events.get("populated").and_then(Value::as_u64) {
        return Ok(value != 0);
    }
    Ok(!read_numbers(path.join("cgroup.procs"))?.is_empty())
}

fn read_trimmed(path: PathBuf) -> Result<String, String> {
    fs::read_to_string(&path)
        .map(|value| value.trim().to_string())
        .map_err(|error| format!("read {}: {error}", path.display()))
}

fn read_optional(path: PathBuf) -> Value {
    fs::read_to_string(path)
        .map(|value| Value::String(value.trim().to_string()))
        .unwrap_or(Value::Null)
}

fn read_numbers(path: PathBuf) -> Result<Vec<u64>, String> {
    let value =
        fs::read_to_string(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    value
        .split_whitespace()
        .map(|item| {
            item.parse::<u64>()
                .map_err(|error| format!("parse {}: {error}", path.display()))
        })
        .collect()
}

fn read_keyed(path: PathBuf) -> Value {
    read_keyed_result(path).unwrap_or(Value::Null)
}

fn read_keyed_result(path: PathBuf) -> Result<Value, String> {
    let content =
        fs::read_to_string(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let mut values = serde_json::Map::new();
    for line in content.lines() {
        let mut fields = line.split_whitespace();
        let Some(key) = fields.next() else { continue };
        let Some(raw) = fields.next() else { continue };
        if let Ok(value) = raw.parse::<u64>() {
            values.insert(key.into(), Value::from(value));
        }
    }
    Ok(Value::Object(values))
}

fn parse_env<T>(name: &str, parser: fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    match std::env::var(name) {
        Ok(value) => parser(&value)
            .map(Some)
            .map_err(|error| format!("{name}: {error}")),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

fn parse_positive_u32(raw: &str) -> Result<u32, String> {
    let value = raw
        .parse::<u32>()
        .map_err(|_| "must be a positive integer".to_string())?;
    if value == 0 {
        return Err("must be greater than zero".into());
    }
    Ok(value)
}

fn parse_positive_u64(raw: &str) -> Result<u64, String> {
    let value = raw
        .parse::<u64>()
        .map_err(|_| "must be a positive integer".to_string())?;
    if value == 0 {
        return Err("must be greater than zero".into());
    }
    Ok(value)
}

fn parse_bytes(raw: &str) -> Result<u64, String> {
    let raw = raw.trim();
    let split = raw
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(raw.len());
    let (number, suffix) = raw.split_at(split);
    let value = parse_positive_u64(number)?;
    let multiplier = match suffix.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        _ => return Err("must use bytes or a K/M/G suffix".into()),
    };
    value
        .checked_mul(multiplier)
        .ok_or_else(|| "byte value is too large".into())
}

fn safe_name(raw: &str) -> String {
    let value: String = raw
        .chars()
        .filter_map(|character| {
            if character.is_ascii_alphanumeric() {
                Some(character.to_ascii_lowercase())
            } else if character == '-' || character == '_' {
                Some('-')
            } else {
                None
            }
        })
        .take(48)
        .collect();
    if value.is_empty() {
        "profile".into()
    } else {
        value
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn validates_and_formats_limits_in_fake_cgroup() {
        let root = std::env::temp_dir().join(format!(
            "agentfox-cgroup-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        for file in ["cpu.max", "memory.max", "memory.high", "pids.max"] {
            fs::write(root.join(file), "max").unwrap();
        }
        let limits = BrowserLimits {
            cpu_percent: Some(50),
            memory_high: Some(512 * 1024 * 1024),
            memory_max: Some(768 * 1024 * 1024),
            pids_max: Some(128),
        };
        apply_limits(&root, &limits).unwrap();
        assert_eq!(read_trimmed(root.join("cpu.max")).unwrap(), "50000 100000");
        assert_eq!(read_trimmed(root.join("memory.high")).unwrap(), "536870912");
        assert_eq!(read_trimmed(root.join("memory.max")).unwrap(), "805306368");
        assert_eq!(read_trimmed(root.join("pids.max")).unwrap(), "128");
        apply_limits(
            &root,
            &BrowserLimits {
                cpu_percent: Some(200),
                memory_high: Some(1024 * 1024 * 1024),
                memory_max: Some(2 * 1024 * 1024 * 1024),
                pids_max: Some(256),
            },
        )
        .unwrap();
        assert_eq!(read_trimmed(root.join("cpu.max")).unwrap(), "200000 100000");
        assert_eq!(read_trimmed(root.join("pids.max")).unwrap(), "256");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_inverted_memory_limits() {
        let limits = BrowserLimits {
            memory_high: Some(2),
            memory_max: Some(1),
            ..BrowserLimits::default()
        };
        assert!(limits.validate().unwrap_err().contains("must not exceed"));
    }

    #[test]
    fn parses_byte_suffixes_and_safe_names() {
        assert_eq!(parse_bytes("512MiB").unwrap(), 512 * 1024 * 1024);
        assert_eq!(parse_bytes("2G").unwrap(), 2 * 1024 * 1024 * 1024);
        assert!(parse_bytes("1TB").is_err());
        assert_eq!(safe_name("Account 1/Primary"), "account1primary");
    }
}
