use std::fs::{self, OpenOptions};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Child;

use super::config::{atomic_private_write, private_write, Vpn};
use super::namespace::{guarded, quiet_status, Namespace};

const MARK: &str = "51820";
const TAP: &str = "tap0";
const GATEWAY: &str = "10.0.2.2";

pub(super) struct Tunnel {
    slirp: Child,
    openvpn: Option<Child>,
}

impl Tunnel {
    pub(super) async fn start(ns: &Namespace, vpn: &Vpn) -> Result<Self, String> {
        let source = read_config(vpn.path())?;
        let plan = match vpn {
            Vpn::WireGuard(_) => Plan::wireguard(&source)?,
            Vpn::OpenVpn(_) => Plan::openvpn(&source)?,
        };
        let endpoint = resolve_endpoint(&plan.endpoint, plan.port).await?;
        let loopback = endpoint.is_loopback();
        let endpoint = if loopback {
            Ipv4Addr::new(10, 0, 2, 2)
        } else {
            endpoint
        };
        let mut command = tokio::process::Command::new("slirp4netns");
        guarded(&mut command);
        command.args(["--configure", "--mtu=1500", "--ready-fd=1"]);
        if !loopback {
            command.arg("--disable-host-loopback");
        }
        let mut slirp = command
            .arg(ns.pid.to_string())
            .arg(TAP)
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("start slirp4netns: {e}"))?;
        let mut ready = slirp.stdout.take().ok_or("slirp readiness pipe missing")?;
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(5),
                tokio::io::AsyncReadExt::read_u8(&mut ready)
            )
            .await,
            Ok(Ok(_))
        ) {
            return Err("slirp4netns did not become ready".into());
        }

        // Remove the underlay from *both* unmarked routing tables before a browser
        // can enter. Only the tunnel sockets can set this mark in the parent netns.
        ns.ip(&["link", "set", "lo", "up"]).await?;
        let mut sysctl = ns.admin("sysctl");
        sysctl.args([
            "-qw",
            "net.ipv4.conf.all.rp_filter=0",
            "net.ipv4.conf.default.rp_filter=0",
            "net.ipv4.conf.tap0.rp_filter=0",
            "net.ipv6.conf.tap0.disable_ipv6=1",
        ]);
        quiet_status(&mut sysctl, "lock down VPN underlay interface").await?;
        ns.ip(&["addr", "flush", "dev", TAP]).await?;
        ns.ip(&["-4", "route", "flush", "table", "main"]).await?;
        ns.ip(&["addr", "add", "10.0.2.100/32", "dev", TAP]).await?;
        ns.ip(&[
            "-4", "route", "add", "default", "via", GATEWAY, "dev", TAP, "onlink", "table", MARK,
        ])
        .await?;
        ns.ip(&[
            "-4", "rule", "add", "fwmark", MARK, "table", MARK, "priority", "100",
        ])
        .await?;

        let openvpn = match plan.kind {
            PlanKind::WireGuard {
                addresses,
                dns,
                mut config,
            } => {
                config.push_str(&format!("Endpoint = {endpoint}:{}\n", plan.port));
                let path = ns.dir.path().join("wg.conf");
                private_write(&path, config.as_bytes())
                    .map_err(|e| format!("stage WireGuard config: {e}"))?;
                ns.ip(&["link", "add", "wg0", "type", "wireguard"]).await?;
                let mut wg = ns.admin("wg");
                wg.args(["setconf", "wg0"]).arg(&path);
                let result = quiet_status(&mut wg, "configure WireGuard").await;
                let _ = fs::remove_file(path);
                result?;
                ns.ip(&["link", "set", "wg0", "mtu", "1420", "up"]).await?;
                let ipv6 = addresses.iter().any(|addr| addr.contains(':'));
                for address in addresses {
                    ns.ip(&["addr", "add", &address, "dev", "wg0"]).await?;
                }
                ns.ip(&["-4", "route", "add", "default", "dev", "wg0"])
                    .await?;
                if ipv6 {
                    ns.ip(&["-6", "route", "add", "default", "dev", "wg0"])
                        .await?;
                }
                write_dns(ns.dir.path(), &dns, &[])?;
                None
            }
            PlanKind::OpenVpn { config, protocol } => {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                let up = format!(
                    "\"{}\" __vpn-dns",
                    exe.to_string_lossy()
                        .replace('\\', "\\\\")
                        .replace('"', "\\\"")
                );
                let path = ns.dir.path().join("ovpn.conf");
                private_write(&path, config.as_bytes())
                    .map_err(|e| format!("stage OpenVPN config: {e}"))?;
                let mut command = ns.admin("openvpn");
                command
                    .arg("--config")
                    .arg(&path)
                    .args([
                        "--dev",
                        "tun0",
                        "--dev-type",
                        "tun",
                        "--proto",
                        protocol,
                        "--remote",
                        &endpoint.to_string(),
                        &plan.port.to_string(),
                        "--nobind",
                        "--mark",
                        MARK,
                        "--disable-dco",
                        "--route-noexec",
                        "--script-security",
                        "2",
                        "--up",
                        &up,
                        "--remap-usr1",
                        "SIGTERM",
                        "--auth-nocache",
                        "--pull-filter",
                        "ignore",
                        "redirect-gateway",
                        "--pull-filter",
                        "ignore",
                        "redirect-private",
                        "--pull-filter",
                        "ignore",
                        "setenv",
                        "--setenv",
                        "AGENTFOX_VPN_DNS",
                    ])
                    .arg(ns.dir.path());
                if let Some(parent) = vpn.path().parent() {
                    command.current_dir(parent);
                }
                let mut openvpn = command.spawn().map_err(|e| format!("start OpenVPN: {e}"))?;
                let started = async {
                    loop {
                        if openvpn
                            .try_wait()
                            .map_err(|e| format!("wait for OpenVPN: {e}"))?
                            .is_some()
                        {
                            return Err("OpenVPN exited before providing tunnel DNS; check the local configuration and endpoint".to_string());
                        }
                        if ns.dir.path().join("resolv").is_file() {
                            return Ok(());
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                };
                let result = tokio::time::timeout(Duration::from_secs(20), started).await;
                let _ = fs::remove_file(path);
                result.map_err(|_| {
                    "OpenVPN did not establish a tunnel with DNS within 20 seconds"
                })??;
                ns.ip(&["-4", "route", "replace", "default", "dev", "tun0"])
                    .await?;
                if fs::read_to_string(format!("/proc/{}/net/if_inet6", ns.pid))
                    .is_ok_and(|data| data.lines().any(|line| line.ends_with("tun0")))
                {
                    ns.ip(&["-6", "route", "replace", "default", "dev", "tun0"])
                        .await?;
                }
                Some(openvpn)
            }
        };
        Ok(Self { slirp, openvpn })
    }

    pub(super) fn alive(&mut self) -> bool {
        matches!(self.slirp.try_wait(), Ok(None))
            && self
                .openvpn
                .as_mut()
                .is_none_or(|child| matches!(child.try_wait(), Ok(None)))
    }

    pub(super) async fn stop(mut self) {
        if let Some(mut openvpn) = self.openvpn.take() {
            let _ = openvpn.kill().await;
        }
        let _ = self.slirp.kill().await;
    }
}

fn read_config(path: &Path) -> Result<String, String> {
    const LIMIT: u64 = 1024 * 1024;
    let read_error = |error| format!("read trusted VPN config: {error}");
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(read_error)?;
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return Err("VPN config must be a regular file of at most 1 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > LIMIT {
        return Err("VPN config exceeds 1 MiB".into());
    }
    String::from_utf8(bytes).map_err(|_| "VPN config must use UTF-8".into())
}

struct Plan {
    endpoint: String,
    port: u16,
    kind: PlanKind,
}

enum PlanKind {
    WireGuard {
        addresses: Vec<String>,
        dns: Vec<IpAddr>,
        config: String,
    },
    OpenVpn {
        config: String,
        protocol: &'static str,
    },
}

fn parse_address(value: &str) -> bool {
    let (address, prefix) = value.split_once('/').unwrap_or((value, ""));
    address.parse::<IpAddr>().is_ok_and(|ip| {
        prefix.is_empty()
            || prefix
                .parse::<u8>()
                .is_ok_and(|prefix| prefix <= if ip.is_ipv4() { 32 } else { 128 })
    })
}

impl Plan {
    fn wireguard(source: &str) -> Result<Self, String> {
        let mut config = String::from("[Interface]\nFwMark = 51820\n");
        let mut section = "";
        let mut addresses = Vec::new();
        let mut dns = Vec::new();
        let mut allowed = false;
        let mut endpoint = None;
        let mut peer = false;
        for line in source
            .lines()
            .map(|line| line.split('#').next().unwrap_or_default().trim())
        {
            match line {
                "" => continue,
                "[Interface]" if section.is_empty() => {
                    section = "interface";
                    continue;
                }
                "[Peer]" if section == "interface" && !peer => {
                    section = "peer";
                    peer = true;
                    config.push_str("[Peer]\n");
                    continue;
                }
                _ => {}
            }
            let (key, value) = line
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .ok_or("invalid WireGuard configuration")?;
            match (section, key) {
                ("interface", "Address") => {
                    for value in value.split(',').map(str::trim) {
                        if !parse_address(value) {
                            return Err("invalid WireGuard interface address".into());
                        }
                        addresses.push(value.into());
                    }
                }
                ("interface", "DNS") => {
                    for server in value.split(',').map(str::trim) {
                        dns.push(server.parse().map_err(|_| "WireGuard DNS must use numeric IP addresses")?);
                    }
                }
                ("peer", "Endpoint") if endpoint.is_none() => endpoint = value.rsplit_once(':'),
                ("peer", "AllowedIPs") => {
                    allowed = value.split(',').map(str::trim).any(|net| net == "0.0.0.0/0");
                    config.push_str(&format!("AllowedIPs = {value}\n"));
                }
                ("interface", "PrivateKey" | "ListenPort") | ("peer", "PublicKey" | "PresharedKey" | "PersistentKeepalive") => {
                    config.push_str(&format!("{key} = {value}\n"));
                }
                _ => return Err("unsupported WireGuard config directive (single full-tunnel peer, no hooks, tables or custom marks)".into()),
            }
        }
        if addresses.is_empty() || dns.is_empty() || !allowed {
            return Err(
                "WireGuard requires Address, numeric DNS and AllowedIPs containing 0.0.0.0/0"
                    .into(),
            );
        }
        let (host, port) = endpoint.ok_or("WireGuard requires one peer Endpoint")?;
        Ok(Self {
            endpoint: host.into(),
            port: parse_port(port)?,
            kind: PlanKind::WireGuard {
                addresses,
                dns,
                config,
            },
        })
    }

    fn openvpn(source: &str) -> Result<Self, String> {
        let mut config = String::from("client\nremote-cert-tls server\n");
        let mut remote = None;
        let mut protocol = "udp4";
        let mut inline_end: Option<String> = None;
        let mut local_dns = Vec::new();
        for raw in source.lines() {
            if raw.len() > 240
                || raw
                    .bytes()
                    .any(|byte| byte.is_ascii_control() && byte != b'\t')
            {
                return Err("OpenVPN config line too long or contains control characters".into());
            }
            let line = raw.trim();
            if let Some(end) = &inline_end {
                if line == end {
                    config.push_str(end);
                    config.push('\n');
                    inline_end = None;
                } else if line.starts_with('<') {
                    // OpenVPN treats a *prefix* as a close tag. Never copy
                    // malformed closers, nested blocks or unknown tags.
                    return Err("malformed or nested OpenVPN inline tag".into());
                } else {
                    config.push_str(line);
                    config.push('\n');
                }
                continue;
            }
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            if let Some(tag) = line
                .strip_prefix('<')
                .and_then(|line| line.strip_suffix('>'))
            {
                if !matches!(
                    tag,
                    "ca" | "cert"
                        | "key"
                        | "tls-auth"
                        | "tls-crypt"
                        | "tls-crypt-v2"
                        | "pkcs12"
                        | "extra-certs"
                ) {
                    return Err("unsupported OpenVPN inline block".into());
                }
                inline_end = Some(format!("</{tag}>"));
                config.push_str(line);
                config.push('\n');
                continue;
            }
            // Disallow multiline/quoted directives; accepted options form a bounded,
            // non-executable client profile (no plugins, scripts, logs or includes).
            if line.contains(['\\', '"', '\'', '\0']) {
                return Err(
                    "OpenVPN config accepts simple unquoted directives and inline certificates"
                        .into(),
                );
            }
            let fields: Vec<_> = line.split_whitespace().collect();
            match fields.as_slice() {
                ["remote", host, port] if remote.is_none() => remote = Some((*host, parse_port(port)?)),
                ["proto", "udp" | "udp4"] => protocol = "udp4",
                ["proto", "tcp" | "tcp-client" | "tcp4-client"] => protocol = "tcp4-client",
                ["dhcp-option", "DNS", ip] => local_dns.push(ip.parse::<IpAddr>().map_err(|_| "OpenVPN DNS must use numeric IP addresses")?),
                ["dev", "tun" | "tun0"] | ["remote-cert-tls", "server"]
                | ["client" | "nobind" | "persist-key" | "persist-tun" | "auth-nocache" | "pull" | "remote-random" | "explicit-exit-notify"]
                | ["verb" | "resolv-retry" | "explicit-exit-notify", _] => {}
                ["ca" | "cert" | "key" | "tls-auth" | "tls-crypt" | "tls-crypt-v2" | "pkcs12"
                   | "extra-certs" | "auth-user-pass" | "cipher" | "data-ciphers" | "data-ciphers-fallback"
                   | "auth" | "key-direction" | "tls-version-min" | "tls-version-max" | "tls-cipher"
                   | "tls-ciphersuites" | "verify-x509-name" | "remote-cert-ku" | "remote-cert-eku"
                   | "tun-mtu" | "mssfix" | "ping" | "ping-restart" | "reneg-sec" | "connect-retry"
                   | "peer-fingerprint", _, ..] => {
                    config.push_str(&fields.join(" "));
                    config.push('\n');
                }
                _ => return Err("unsupported OpenVPN config directive (single IPv4 UDP or TCP client remote; no hooks or includes)".into()),
            }
        }
        if inline_end.is_some() {
            return Err("unterminated OpenVPN inline block".into());
        }
        if !local_dns.is_empty() {
            config.push_str(&format!(
                "setenv AGENTFOX_STATIC_DNS {}\n",
                local_dns
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        let (host, port) = remote.ok_or("OpenVPN requires one remote HOST PORT")?;
        Ok(Self {
            endpoint: host.into(),
            port,
            kind: PlanKind::OpenVpn { config, protocol },
        })
    }
}

fn parse_port(port: &str) -> Result<u16, String> {
    port.parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| "invalid VPN endpoint port".into())
}

async fn resolve_endpoint(host: &str, port: u16) -> Result<Ipv4Addr, String> {
    let resolved = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| "VPN endpoint bootstrap resolution timed out")?
    .map_err(|_| "could not resolve VPN endpoint")?;
    resolved
        .into_iter()
        .find_map(|addr| match addr {
            SocketAddr::V4(addr) => Some(*addr.ip()),
            SocketAddr::V6(_) => None,
        })
        .ok_or_else(|| "VPN underlay requires an IPv4 endpoint".into())
}

pub(super) fn openvpn_dns() -> Result<(), String> {
    let dir = std::env::var_os("AGENTFOX_VPN_DNS").ok_or("OpenVPN DNS runtime missing")?;
    let mut servers = Vec::<IpAddr>::new();
    let mut domains = Vec::<String>::new();
    if let Ok(list) = std::env::var("AGENTFOX_STATIC_DNS") {
        servers.extend(list.split(',').filter_map(|ip| ip.parse::<IpAddr>().ok()));
    }
    for i in 1..=128 {
        let Ok(option) = std::env::var(format!("foreign_option_{i}")) else {
            break;
        };
        let fields: Vec<_> = option.split_whitespace().collect();
        match fields.as_slice() {
            ["dhcp-option", "DNS" | "DNS6", ip] => servers.extend(ip.parse::<IpAddr>().ok()),
            ["dhcp-option", "DOMAIN" | "DOMAIN-SEARCH", domain]
                if domain.len() <= 253
                    && domain
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)) =>
            {
                domains.push(domain.to_string());
            }
            _ => {}
        }
    }
    write_dns(Path::new(&dir), &servers, &domains)
}

fn write_dns(dir: &Path, servers: &[IpAddr], domains: &[String]) -> Result<(), String> {
    if servers.is_empty()
        || servers
            .iter()
            .any(|ip| ip.is_unspecified() || ip.is_loopback())
    {
        return Err(
            "VPN must supply numeric, non-loopback DNS servers; no host DNS fallback".into(),
        );
    }
    let mut resolv = String::from("options timeout:2 attempts:2\n");
    for ip in servers.iter().take(3) {
        resolv.push_str(&format!("nameserver {ip}\n"));
    }
    if !domains.is_empty() {
        resolv.push_str(&format!("search {}\n", domains.join(" ")));
    }
    atomic_private_write(dir, "resolv", resolv.as_bytes())
        .map_err(|e| format!("write VPN DNS overlay: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vpn_dns_hook_accepts_openvpn_up_arguments() {
        // OpenVPN runs `--up` as: cmd dev mtu link-mtu ip netmask init.
        let args: Vec<std::ffi::OsString> = [
            "__vpn-dns",
            "tun0",
            "1500",
            "0",
            "10.98.0.2",
            "255.255.255.0",
            "init",
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        let result = crate::net::helper(&args).expect("routed to the DNS hook");
        // Without AGENTFOX_VPN_DNS the hook itself reports a missing runtime,
        // proving dispatch reached it instead of rejecting OpenVPN's arguments.
        if std::env::var_os("AGENTFOX_VPN_DNS").is_none() {
            assert_eq!(result.unwrap_err(), "OpenVPN DNS runtime missing");
        }
    }

    #[test]
    fn wireguard_full_tunnel_only() {
        let config = "[Interface]\nPrivateKey = fake\nAddress = 10.66.0.2/32\nDNS = 10.66.0.1\n[Peer]\nPublicKey = fake\nAllowedIPs = 0.0.0.0/0\nEndpoint = example.com:10001\n";
        let parsed = Plan::wireguard(config).unwrap();
        assert_eq!(parsed.port, 10001);
        assert!(Plan::wireguard(&config.replace("0.0.0.0/0", "10.66.0.1/32")).is_err());
        assert!(Plan::wireguard(&config.replace("[Peer]", "PostUp = true\n[Peer]")).is_err());
    }

    #[test]
    fn openvpn_normalizes_inline_closers_and_crlf() {
        let prefix = "client\r\nremote example.com 1234\r\n";
        for malformed in [
            "</ca> junk\r\nscript-security 3\r\nup /bin/sh\r\n",
            "<cert>\n</cert>\n</ca>\n",
            "</wrong>\n</ca>\n",
            "</ca>\0\n",
        ] {
            assert!(Plan::openvpn(&format!("{prefix}<ca>\n{malformed}")).is_err());
        }
        assert!(Plan::openvpn(&format!("{prefix}<unknown>\n</unknown>")).is_err());
        let plan = Plan::openvpn(&format!("{prefix}  <ca>\r\n  CERT\r\n   </ca>  \r\n")).unwrap();
        let PlanKind::OpenVpn { config, .. } = plan.kind else {
            panic!("expected OpenVPN plan")
        };
        assert!(config.ends_with("<ca>\nCERT\n</ca>\n"));
    }

    #[test]
    fn rejects_fifo_without_waiting_for_a_writer() {
        let dir = super::super::namespace::RuntimeDir::create().unwrap();
        let path = dir.path().join("config");
        use std::os::unix::ffi::OsStrExt;
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(read_config(&path).is_err());
    }

    #[test]
    fn openvpn_rejects_external_hooks_and_embedded_connection_profiles() {
        let config = "client\ndev tun\nremote example.com 19999\nproto tcp-client\n<ca>\nCERTIFICATE HERE\n</ca>\n";
        assert_eq!(Plan::openvpn(config).unwrap().port, 19999);
        for line in [
            "script-security 3",
            "up /tmp/script",
            "plugin /tmp/example.so",
            "config another.ovpn",
            "<connection>",
        ] {
            assert!(Plan::openvpn(&format!("{config}{line}\n")).is_err());
        }
    }
}
