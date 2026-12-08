use std::fs::{self, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use serde_json::{json, Value};
use url::Url;

pub(crate) const OPTIONS: &[&str] = &[
    "proxy",
    "vpn",
    "timezone",
    "locale",
    "accept_languages",
    "geo_consistency",
    "persist_network",
    "use_account_network",
];

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Proxy {
    url: Url,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) scheme: ProxyScheme,
    pub(super) auth: Option<(Vec<u8>, Vec<u8>)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProxyScheme {
    Http,
    Https,
    Socks,
}

impl Proxy {
    fn parse(input: &str) -> Result<Self, String> {
        // Never put the input, URL parse error, or any userinfo in an error.
        let invalid = || {
            "invalid proxy URL; expected http, https, socks5 or socks5h with optional user:pass"
                .to_string()
        };
        let url = Url::parse(input).map_err(|_| invalid())?;
        let (scheme, default_port) = match url.scheme() {
            "http" => (ProxyScheme::Http, 80),
            "https" => (ProxyScheme::Https, 443),
            "socks5" | "socks5h" => (ProxyScheme::Socks, 1080),
            _ => return Err(invalid()),
        };
        if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
            return Err(invalid());
        }
        let host = url.host_str().ok_or_else(invalid)?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        if host.is_empty()
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
        {
            return Err(invalid());
        }
        let port = url.port().unwrap_or(default_port);
        if port == 0 {
            return Err(invalid());
        }
        let auth = match (url.username(), url.password()) {
            ("", None) => None,
            (user, Some(pass)) if !user.is_empty() => {
                let user = percent_decode_str(user).collect::<Vec<_>>();
                let pass = percent_decode_str(pass).collect::<Vec<_>>();
                if (scheme == ProxyScheme::Socks
                    && (user.len() > 255 || pass.is_empty() || pass.len() > 255))
                    || (scheme != ProxyScheme::Socks && user.contains(&b':'))
                {
                    return Err(invalid());
                }
                Some((user, pass))
            }
            _ => return Err(invalid()),
        };
        Ok(Self {
            url,
            host,
            port,
            scheme,
            auth,
        })
    }

    pub(super) async fn pin(&self, public_only: bool) -> Result<Option<SocketAddr>, String> {
        if !public_only {
            return Ok(None);
        }
        let answers = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((self.host.as_str(), self.port)),
        )
        .await
        .map_err(|_| "proxy endpoint resolution timed out")?
        .map_err(|_| "could not resolve proxy endpoint")?;
        let mut selected = None;
        for answer in answers {
            if !public_ip(answer.ip()) {
                return Err("remote owners must use a publicly routable proxy endpoint".into());
            }
            selected.get_or_insert(answer);
        }
        selected
            .map(Some)
            .ok_or_else(|| "proxy endpoint has no public addresses".into())
    }

    fn label(&self) -> String {
        let mut clean = self.url.clone();
        let _ = clean.set_password(None);
        let _ = clean.set_username("");
        clean.to_string()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Vpn {
    WireGuard(PathBuf),
    OpenVpn(PathBuf),
}

impl Vpn {
    fn parse(input: &str) -> Result<Self, String> {
        let invalid = || {
            "vpn must be wireguard:/absolute/path.conf or openvpn:/absolute/path.ovpn".to_string()
        };
        let (kind, path) = input.split_once(':').ok_or_else(invalid)?;
        let path = PathBuf::from(path);
        if !path.is_absolute() || input.contains('\0') {
            return Err(invalid());
        }
        match kind {
            "wireguard" => Ok(Self::WireGuard(path)),
            "openvpn" => Ok(Self::OpenVpn(path)),
            _ => Err(invalid()),
        }
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::WireGuard(_) => "wireguard",
            Self::OpenVpn(_) => "openvpn",
        }
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::WireGuard(path) | Self::OpenVpn(path) => path,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Direct,
    Proxy(Proxy),
    Vpn(Vpn),
}

// Deliberately no Debug or Serialize: serializing a session must use redacted().
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Config {
    pub(super) mode: Mode,
    pub(super) timezone: Option<String>,
    pub(super) locale: Option<String>,
    pub(super) languages: Option<String>,
    pub(super) geo_auto: bool,
    pub(super) proxy_public_only: bool,
}

impl Config {
    pub(crate) fn resolve(
        account: Option<&Path>,
        options: &Value,
        local: bool,
    ) -> Result<Self, String> {
        let stored = account.map(Self::load).transpose()?.flatten();
        if options["use_account_network"] == true && !stored.as_ref().is_some_and(Self::protected) {
            return Err(
                "use_account_network requires a named account with a saved proxy or VPN".into(),
            );
        }
        stored.unwrap_or_default().overridden(options, local)
    }

    pub(crate) fn overridden(&self, options: &Value, local: bool) -> Result<Self, String> {
        let mut out = self.clone();
        out.proxy_public_only = !local;
        let read = |field| {
            options
                .get(field)
                .map(|value| {
                    value
                        .as_str()
                        .ok_or_else(|| format!("{field} must be a string"))
                })
                .transpose()
        };
        if options["use_account_network"] == true
            && (options.get("proxy").is_some() || options.get("vpn").is_some())
        {
            return Err("use_account_network cannot be combined with proxy or vpn".into());
        }
        match (read("proxy")?, read("vpn")?) {
            (Some(_), Some(_)) => return Err("proxy and vpn are mutually exclusive".into()),
            (Some("direct"), None) => out.mode = Mode::Direct,
            (Some(url), None) => out.mode = Mode::Proxy(Proxy::parse(url)?),
            (None, Some(spec)) if local => out.mode = Mode::Vpn(Vpn::parse(spec)?),
            (None, Some(_)) => {
                return Err("VPN host paths are only available to local trusted users".into())
            }
            (None, None) => {}
        }
        if !local && matches!(out.mode, Mode::Vpn(_)) {
            return Err("VPN host paths are only available to local trusted users".into());
        }
        if let Some(tz) = read("timezone")? {
            if tz.len() > 128
                || tz
                    .split('/')
                    .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || !tz
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/_+-".contains(&c))
                || !zoneinfo_available(tz)
            {
                return Err(
                    "timezone must be an installed IANA timezone (for example Europe/Paris)".into(),
                );
            }
            out.timezone = Some(tz.to_string());
        }
        let language = |tag: &str| {
            tag.len() <= 63
                && tag.split('-').all(|part| {
                    !part.is_empty()
                        && part.len() <= 8
                        && part.bytes().all(|c| c.is_ascii_alphanumeric())
                })
                && tag.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        };
        if let Some(locale) = read("locale")? {
            if !language(locale) {
                return Err("locale must be one language tag (for example en-GB)".into());
            }
            out.locale = Some(locale.into());
        }
        if let Some(languages) = read("accept_languages")? {
            let codes = languages.split(',').map(str::trim).collect::<Vec<_>>();
            if languages.len() > 256 || !codes.iter().all(|tag| language(tag)) {
                return Err("accept_languages must be comma-separated language tags".into());
            }
            out.languages = Some(codes.join(","));
        }
        if let Some(geo) = read("geo_consistency")? {
            out.geo_auto = match geo {
                "auto" => true,
                "off" => false,
                _ => return Err("geo_consistency must be auto or off".into()),
            };
        }
        Ok(out)
    }

    pub(super) fn mode_name(&self) -> &'static str {
        match &self.mode {
            Mode::Direct => "direct",
            Mode::Proxy(_) => "proxy",
            Mode::Vpn(vpn) => vpn.kind(),
        }
    }

    pub(crate) fn redacted(&self) -> Value {
        let mut value = json!({});
        match &self.mode {
            Mode::Direct => {}
            Mode::Proxy(proxy) => value["proxy"] = json!(proxy.label()),
            Mode::Vpn(vpn) => value["vpn"] = json!(vpn.kind()),
        }
        self.add_identity(&mut value);
        value
    }

    fn add_identity(&self, value: &mut Value) {
        if let Some(tz) = &self.timezone {
            value["timezone"] = json!(tz);
        }
        if let Some(locale) = &self.locale {
            value["locale"] = json!(locale);
        }
        if let Some(languages) = &self.languages {
            value["accept_languages"] = json!(languages);
        }
        if self.geo_auto {
            value["geo_consistency"] = json!("auto");
        }
    }

    pub(crate) fn load(dir: &Path) -> Result<Option<Self>, String> {
        let file = match crate::sys::open_no_follow(
            OpenOptions::new().read(true),
            &dir.join("network.json"),
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("open account network.json: {error}")),
        };
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        if !metadata.is_file()
            || !crate::sys::file_owned_by_me(&file).unwrap_or(false)
            || crate::sys::mode(&metadata).is_some_and(|mode| mode != 0o600)
            || metadata.len() > 65536
        {
            return Err("account network.json must be a local user-owned mode-0600 regular file (at most 64 KiB)".into());
        }
        let mut contents = Vec::new();
        file.take(65537)
            .read_to_end(&mut contents)
            .map_err(|e| e.to_string())?;
        let options: Value =
            serde_json::from_slice(&contents).map_err(|_| "invalid account network.json")?;
        if contents.len() > 65536
            || !options.as_object().is_some_and(|object| {
                object.keys().all(|key| {
                    !matches!(key.as_str(), "persist_network" | "use_account_network")
                        && OPTIONS.contains(&key.as_str())
                })
            })
        {
            return Err("invalid account network.json".into());
        }
        Self::default().overridden(&options, true).map(Some)
    }

    pub(crate) fn save(&self, dir: &Path) -> Result<(), String> {
        let mut value = json!({});
        match &self.mode {
            Mode::Direct => {}
            Mode::Proxy(proxy) => value["proxy"] = json!(proxy.url.as_str()),
            Mode::Vpn(vpn) => {
                value["vpn"] = json!(format!("{}:{}", vpn.kind(), vpn.path().display()));
            }
        }
        self.add_identity(&mut value);
        atomic_private_write(
            dir,
            "network.json",
            &serde_json::to_vec_pretty(&value).map_err(|_| "encode account network settings")?,
        )
        .map_err(|error| format!("persist account network.json: {error}"))
    }

    pub(crate) fn set_timezone(&self, command: &mut tokio::process::Command) {
        if let Some(tz) = &self.timezone {
            command.env("TZ", tz);
        }
    }

    pub(crate) fn protected(&self) -> bool {
        !matches!(self.mode, Mode::Direct)
    }
}

// Conservative global-unicast allowlist: reject IPv4 special-use and IPv6
// outside global-unicast space (including mapped IPv4 and NAT64 addresses).
fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 168, _)
                    | (192, 0, 0 | 2)
                    | (192, 31, 196)
                    | (192, 52, 193)
                    | (192, 88, 99)
                    | (192, 175, 48)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, c, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !matches!(
                    (a, b, c),
                    (0x2001, 0..=0x01ff | 0x0db8, _)
                        | (0x2002 | 0x3fff, _, _)
                        | (0x2620, 0x004f, 0x8000)
                )
        }
    }
}

pub(crate) fn cli_proxy_password(options: &mut Value, from_stdin: bool) -> Result<(), String> {
    let Some(spec) = options
        .get("proxy")
        .and_then(Value::as_str)
        .filter(|value| *value != "direct")
    else {
        return if from_stdin {
            Err("--proxy-password-stdin requires --proxy URL".into())
        } else {
            Ok(())
        };
    };
    let password = if from_stdin {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            return Err("--proxy-password-stdin requires piped input".into());
        }
        let mut secret = String::new();
        stdin
            .lock()
            .take(4097)
            .read_to_string(&mut secret)
            .map_err(|_| "could not read proxy password from stdin")?;
        if secret.len() > 4096 {
            return Err("proxy password input is too long".into());
        }
        let stripped = secret.strip_suffix('\n').unwrap_or(&secret);
        Some(stripped.strip_suffix('\r').unwrap_or(stripped).to_owned())
    } else {
        std::env::var("AGENTFOX_PROXY_PASSWORD").ok()
    };
    let Some(password) = password else {
        return Ok(());
    };
    let mut url = Url::parse(spec).map_err(|_| "invalid proxy URL")?;
    if url.password().is_some() {
        return Err(
            "choose either a URL password or a proxy password from stdin/environment".into(),
        );
    }
    if url.username().is_empty() {
        let username = std::env::var("AGENTFOX_PROXY_USERNAME")
            .map_err(|_| "proxy username required in URL or AGENTFOX_PROXY_USERNAME")?;
        if username.is_empty() {
            return Err("proxy username must not be empty".into());
        }
        url.set_username(&utf8_percent_encode(&username, NON_ALPHANUMERIC).to_string())
            .map_err(|_| "invalid proxy URL")?;
    }
    url.set_password(Some(
        &utf8_percent_encode(&password, NON_ALPHANUMERIC).to_string(),
    ))
    .map_err(|_| "invalid proxy URL")?;
    Proxy::parse(url.as_str())?;
    options["proxy"] = json!(url.as_str());
    Ok(())
}

fn zoneinfo_available(tz: &str) -> bool {
    let root = std::env::var_os("TZDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/zoneinfo"));
    tz == "UTC" || root.join(tz).is_file() || Path::new("/etc/zoneinfo").join(tz).is_file()
}

pub(super) fn private_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file =
        crate::sys::open_no_follow(OpenOptions::new().write(true).create_new(true), path)?;
    crate::sys::set_file_private(&file)?;
    file.write_all(data)?;
    file.sync_all()
}

pub(super) fn atomic_private_write(dir: &Path, filename: &str, data: &[u8]) -> std::io::Result<()> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let intermediate = dir.join(format!(".{filename}-{}-{nonce}.tmp", std::process::id()));
    let result = private_write(&intermediate, data)
        .and_then(|()| fs::rename(&intermediate, dir.join(filename)));
    if result.is_err() {
        let _ = fs::remove_file(&intermediate);
    }
    result
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn redacts_and_compares_credentials() {
        let base = Config::default();
        let proxy = |p| json!({"proxy": format!("socks5h://alice:{p}@example.net:1080")});
        let a = base.overridden(&proxy("secret%21"), true).unwrap();
        let b = a.overridden(&proxy("different"), true).unwrap();
        assert!(a != b);
        assert_eq!(a.redacted()["proxy"], "socks5h://example.net:1080");
        assert!(a
            .overridden(&json!({"vpn":"wireguard:/host.conf"}), false)
            .is_err());
        assert!(base
            .overridden(
                &json!({"vpn":"wireguard:/host.conf","proxy":"direct"}),
                true
            )
            .is_err());
        assert!(!a
            .overridden(&json!({"proxy":"direct"}), true)
            .unwrap()
            .protected());
        assert!(!Proxy::parse("https://alice:secret@example.net/wrong")
            .err()
            .unwrap()
            .contains("secret"));
    }

    #[test]
    fn rejects_special_use_proxy_addresses() {
        for host in [
            "0.0.0.0",
            "127.0.0.1",
            "10.10.1.1",
            "172.21.0.1",
            "192.168.1.2",
            "169.254.169.254",
            "100.64.1.2",
            "198.18.1.2",
            "192.0.2.1",
            "::1",
            "::ffff:8.8.8.8",
            "fc00::1",
            "fe80::1",
            "64:ff9b::a9fe:a9fe",
            "2001:db8::1",
        ] {
            assert!(!public_ip(host.parse().unwrap()), "{host}");
        }
        for host in ["8.8.8.8", "2606:4700:4700::1111"] {
            assert!(public_ip(host.parse().unwrap()), "{host}");
        }
    }

    #[tokio::test]
    async fn pins_remote_proxy_ip_and_rejects_loopback() {
        let localhost = Proxy::parse("http://127.0.0.1").unwrap();
        assert!(localhost.pin(true).await.is_err());
        assert!(localhost.pin(false).await.unwrap().is_none());
        let public = Proxy::parse("https://8.8.8.8:443").unwrap();
        assert_eq!(
            public.pin(true).await.unwrap(),
            Some("8.8.8.8:443".parse().unwrap())
        );
    }

    #[test]
    fn private_account_config_round_trip() {
        let dir = crate::net::namespace::RuntimeDir::create().unwrap();
        let a = Config::default().overridden(&json!({"proxy":"https://u:p@example.net","locale":"en-GB","accept_languages":"en-GB, en"}), true).unwrap();
        a.save(dir.path()).unwrap();
        let path = dir.path().join("network.json");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(Config::load(dir.path()).unwrap().unwrap() == a);
        assert!(
            Config::resolve(Some(dir.path()), &json!({"use_account_network":true}), true).unwrap()
                == a
        );
        assert!(Config::resolve(
            Some(dir.path()),
            &json!({"use_account_network":true,"proxy":"direct"}),
            true
        )
        .is_err());
        assert!(Config::resolve(None, &json!({"use_account_network":true}), true).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Config::load(dir.path()).is_err());
    }
}
