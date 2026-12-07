//! Session network policy and ownership. Protected modes fail closed at the IP layer.
//! They need Linux network namespaces; elsewhere every session is direct.
mod check;
mod config;
#[cfg(target_os = "linux")]
mod namespace;
mod prefs;
#[cfg(target_os = "linux")]
mod proxy;
#[cfg(target_os = "linux")]
mod vpn;

#[cfg(target_os = "linux")]
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::process::Command;
use tokio::task::JoinHandle;

pub(crate) use check::run_check;
pub(crate) use config::{cli_proxy_password, Config, OPTIONS};
pub(crate) use prefs::layers_requested;

#[cfg(target_os = "linux")]
use config::Mode;
#[cfg(target_os = "linux")]
use namespace::Namespace;
#[cfg(target_os = "linux")]
use proxy::Relay;
#[cfg(target_os = "linux")]
use vpn::Tunnel;

#[cfg(target_os = "linux")]
enum Transport {
    Proxy(Relay),
    Vpn(Box<Tunnel>),
}

/// A proxy or VPN session's namespace and the transport inside it.
#[cfg(target_os = "linux")]
struct Running {
    transport: Transport,
    namespace: Namespace,
}

#[cfg(target_os = "linux")]
impl Running {
    async fn stop(self) {
        match self.transport {
            Transport::Vpn(tunnel) => tunnel.stop().await,
            Transport::Proxy(relay) => drop(relay),
        }
        self.namespace.stop().await;
    }

    fn command(&self, executable: &Path) -> Result<Command, String> {
        self.namespace.command(executable)
    }

    fn alive(&mut self) -> bool {
        match &mut self.transport {
            Transport::Proxy(relay) => relay.alive(),
            Transport::Vpn(tunnel) => tunnel.alive(),
        }
    }
}

/// No proxy or VPN session runs off Linux.
#[cfg(not(target_os = "linux"))]
enum Running {}

#[cfg(not(target_os = "linux"))]
impl Running {
    async fn stop(self) {
        match self {}
    }

    fn command(&self, _executable: &Path) -> Result<Command, String> {
        match *self {}
    }

    fn alive(&mut self) -> bool {
        match *self {}
    }
}

pub(crate) struct Network {
    mode: &'static str,
    geo_auto: bool,
    running: Arc<Mutex<Option<Running>>>,
    watch: Option<JoinHandle<()>>,
    check: Mutex<Value>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            mode: "direct",
            geo_auto: false,
            running: Arc::default(),
            watch: None,
            check: Mutex::new(Value::Null),
        }
    }
}

impl Network {
    pub(crate) async fn start(config: &Config, profile: &Path) -> Result<Self, String> {
        let network = Self {
            mode: config.mode_name(),
            geo_auto: config.geo_auto,
            ..Self::default()
        };
        let relay_path = if config.protected() {
            network.isolate(config).await?
        } else {
            None
        };
        prefs::install(profile, config, relay_path.as_deref())?;
        Ok(network)
    }

    /// Starts the session's namespace and its proxy relay or VPN tunnel; the
    /// relay's socket path when there is one.
    #[cfg(target_os = "linux")]
    async fn isolate(&self, config: &Config) -> Result<Option<PathBuf>, String> {
        let namespace = Namespace::start().await?;
        let (transport, path) = match &config.mode {
            Mode::Proxy(proxy) => {
                // No slirp and no UP interface in this netns: IP fallback is impossible
                // even if a Firefox component ignores the configured SOCKS prefs.
                let resolv = namespace.dir.path().join("resolv");
                config::private_write(
                    &resolv,
                    b"nameserver 127.0.0.1\noptions timeout:1 attempts:1\n",
                )
                .map_err(|e| format!("write proxy DNS overlay: {e}"))?;
                let path = namespace.dir.path().join("socks");
                let pin = proxy.pin(config.proxy_public_only).await?;
                let relay = Relay::start(&path, proxy.clone(), pin)
                    .map_err(|e| format!("start proxy relay: {e}"))?;
                (Transport::Proxy(relay), Some(path))
            }
            Mode::Vpn(vpn) => (
                Transport::Vpn(Box::new(Tunnel::start(&namespace, vpn).await?)),
                None,
            ),
            Mode::Direct => unreachable!("protected modes"),
        };
        *self.running.lock().expect("network lock") = Some(Running {
            transport,
            namespace,
        });
        Ok(path)
    }

    #[cfg(not(target_os = "linux"))]
    async fn isolate(&self, _config: &Config) -> Result<Option<PathBuf>, String> {
        Err("Proxy and VPN sessions are not available on this system.".into())
    }

    pub(crate) fn command(&self, executable: &Path) -> Result<Command, String> {
        let running = self.running.lock().expect("network lock");
        let mut command = match running.as_ref() {
            Some(running) => running.command(executable)?,
            None if self.mode == "direct" => Command::new(executable),
            None => return Err("network namespace is closed".into()),
        };
        strip_agentfox_env(&mut command);
        Ok(command)
    }

    /// Stops a proxy or VPN session's network when its browser exits.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn watch_browser(
        &mut self,
        _pid: u32,
        _capsule: Option<(u32, PathBuf)>,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Stops a proxy or VPN session's network when its browser exits.
    #[cfg(target_os = "linux")]
    pub(crate) fn watch_browser(
        &mut self,
        pid: u32,
        capsule: Option<(u32, PathBuf)>,
    ) -> Result<(), String> {
        if self.mode == "direct" {
            return Ok(());
        }
        let poll = tokio::io::unix::AsyncFd::new(pidfd(pid)?)
            .map_err(|e| format!("watch network browser: {e}"))?;
        let capsule = capsule
            .map(|(pid, runtime)| pidfd(pid).map(|fd| (fd, runtime)))
            .transpose()?;
        let running = self.running.lock().expect("network lock");
        if let Some(Running {
            transport: Transport::Proxy(relay),
            ..
        }) = running.as_ref()
        {
            relay.allow_browser(pid);
        }
        let weak = Arc::downgrade(&self.running);
        self.watch = Some(tokio::spawn(async move {
            let _ = poll.readable().await;
            // The capsule runs in the same network namespace but has its own
            // PID supervisor. Kill it too so it cannot pin the namespace on crash.
            if let Some((fd, runtime)) = capsule {
                unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        fd.as_raw_fd(),
                        libc::SIGTERM,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    );
                }
                let _ = std::fs::remove_dir_all(runtime);
            }
            if let Some(shared) = weak.upgrade() {
                let running = shared.lock().expect("network lock").take();
                if let Some(running) = running {
                    running.stop().await;
                }
            }
        }));
        Ok(())
    }

    pub(crate) async fn stop(&mut self) {
        let running = self.running.lock().expect("network lock").take();
        if let Some(running) = running {
            running.stop().await;
        }
        if let Some(watch) = &mut self.watch {
            if tokio::time::timeout(Duration::from_secs(3), &mut *watch)
                .await
                .is_err()
            {
                watch.abort();
            }
        }
    }

    pub(crate) fn record(&self, result: Value) {
        *self.check.lock().expect("network check lock") = result;
    }

    pub(crate) fn diagnostics(&self) -> Value {
        let check = self.check.lock().expect("network check lock");
        let alive = self
            .running
            .lock()
            .expect("network lock")
            .as_mut()
            .is_some_and(Running::alive);
        let upstream = match (self.mode, alive, check["exit_ip"].is_string()) {
            ("direct", _, _) => "not_applicable",
            (_, false, _) => "down",
            (_, true, true) => "reachable_at_last_check",
            (_, true, false) if !check.is_null() => "unreachable_at_last_check",
            _ => "configured_unverified",
        };
        json!({
            "mode": self.mode,
            "exit_ip": check["exit_ip"],
            "leak_check": check["status"].as_str().unwrap_or("not_run"),
            "tunnel_health": upstream,
            "last_check": *check,
            "geo_consistency": self.geo_auto.then_some(json!({
                "status":"skipped",
                "reason":"no trusted in-browser geolocation service is configured; no lookup was sent",
            })),
        })
    }
}

#[cfg(target_os = "linux")]
fn pidfd(pid: u32) -> Result<OwnedFd, String> {
    // A pidfd does not migrate to a reused PID after the supervisor exits.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd == -1 {
        return Err(format!(
            "watch isolated process: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

pub(crate) fn strip_agentfox_env(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"AGENTFOX_") {
            command.env_remove(key);
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn helper(args: &[OsString]) -> Option<Result<(), String>> {
    let (command, rest) = args.split_first()?;
    match (command.to_str()?, rest) {
        ("__netns-hold", [dir]) => {
            Some(namespace::hold(Path::new(dir)).map_err(|e| format!("network namespace: {e}")))
        }
        ("__netns-exec", rest) => Some(namespace::exec(rest)),
        // OpenVPN appends `dev mtu link-mtu ip netmask init|restart` to --up;
        // the hook reads only its environment, so those are ignored.
        ("__vpn-dns", _) => Some(vpn::openvpn_dns()),
        ("__netns-hold", _) => Some(Err("invalid network helper arguments".into())),
        _ => None,
    }
}
