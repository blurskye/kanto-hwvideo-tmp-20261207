//! AgentFox daemon configuration.
//!
//! Environment variables:
//!   AGENTFOX_HOST, AGENTFOX_PORT, AGENTFOX_TOKEN,
//!   AGENTFOX_STATE_DIR, AGENTFOX_TIMEOUT,
//!   AGENTFOX_IDLE_TIMEOUT, AGENTFOX_ALLOW_UNSAFE_NETWORK,
//!   AGENTFOX_BUILD_ID

use std::collections::HashMap;
use std::env;
use std::net::IpAddr;
use std::path::PathBuf;

pub const DEFAULT_PORT: u16 = 18_764;

fn default_state_dir() -> PathBuf {
    if let Some(path) = env::var_os("XDG_STATE_HOME").filter(|path| !path.is_empty()) {
        return PathBuf::from(path).join("agentfox");
    }
    if let Some(home) = env::var_os("HOME").filter(|path| !path.is_empty()) {
        return PathBuf::from(home).join(".local/state/agentfox");
    }
    PathBuf::from(".agentfox")
}

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub host: String,
    pub port: u16,
    pub api_token: Option<String>,
    pub state_dir: PathBuf,
    pub request_timeout_seconds: f64,
    pub idle_timeout_seconds: Option<f64>,
    pub allow_unsafe_network: bool,
    pub build_id: String,
}

impl DaemonConfig {
    pub fn pid_file(&self) -> PathBuf {
        self.state_dir.join("daemon.pid")
    }

    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join("daemon.log")
    }

    pub fn profile_root(&self) -> PathBuf {
        self.state_dir.join("profiles")
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.port == 0 {
            return Err(ConfigError("Port must be between 1 and 65535".into()));
        }
        if !self.request_timeout_seconds.is_finite() || self.request_timeout_seconds <= 0.0 {
            return Err(ConfigError(
                "Request timeout must be a finite positive number".into(),
            ));
        }
        if let Some(t) = self.idle_timeout_seconds {
            if !t.is_finite() || t <= 0.0 {
                return Err(ConfigError(
                    "Idle timeout must be a finite positive number".into(),
                ));
            }
        }
        if !is_loopback_host(&self.host) && self.api_token.is_none() && !self.allow_unsafe_network {
            return Err(ConfigError(
                "Refusing to bind browser control outside loopback without AGENTFOX_TOKEN. \
                 Use --allow-unsafe-network only on an explicitly isolated network."
                    .into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let normalized = host.trim().to_lowercase();
    if normalized == "localhost" || normalized == "::1" {
        return true;
    }
    normalized
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

pub fn parse_bool(value: Option<&str>, default: bool) -> Result<bool, ConfigError> {
    let Some(value) = value else {
        return Ok(default);
    };
    match value.trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(ConfigError(format!("Invalid boolean value: {value:?}"))),
    }
}

/// Parse durations: "30", "30s", "500ms", "5m", "2h".
pub fn parse_seconds(value: Option<&str>) -> Result<Option<f64>, ConfigError> {
    let Some(value) = value else { return Ok(None) };
    let text = value.trim().to_lowercase();
    if text.is_empty() {
        return Ok(None);
    }
    let (num_part, multiplier) = if let Some(rest) = text.strip_suffix("ms") {
        (rest, 0.001)
    } else if let Some(rest) = text.strip_suffix('s') {
        (rest, 1.0)
    } else if let Some(rest) = text.strip_suffix('m') {
        (rest, 60.0)
    } else if let Some(rest) = text.strip_suffix('h') {
        (rest, 3600.0)
    } else {
        (text.as_str(), 1.0)
    };
    num_part
        .trim()
        .parse::<f64>()
        .map(|n| Some(n * multiplier))
        .map_err(|_| ConfigError(format!("Invalid duration: {value:?}")))
}

/// Load configuration from the environment (defaults applied).
pub fn load_config_from_env() -> Result<DaemonConfig, ConfigError> {
    let port = env::var("AGENTFOX_PORT")
        .ok()
        .map(|v| v.parse::<u16>())
        .transpose()
        .map_err(|_| ConfigError("AGENTFOX_PORT must be an integer".into()))?
        .unwrap_or(DEFAULT_PORT);

    let timeout = env::var("AGENTFOX_TIMEOUT")
        .ok()
        .map(|v| v.parse::<f64>())
        .transpose()
        .map_err(|_| ConfigError("AGENTFOX_TIMEOUT must be a number".into()))?
        .unwrap_or(60.0);

    let config = DaemonConfig {
        host: env::var("AGENTFOX_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        port,
        api_token: env::var("AGENTFOX_TOKEN").ok().filter(|v| !v.is_empty()),
        state_dir: env::var_os("AGENTFOX_STATE_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default_state_dir),
        request_timeout_seconds: timeout,
        idle_timeout_seconds: parse_seconds(env::var("AGENTFOX_IDLE_TIMEOUT").ok().as_deref())?,
        allow_unsafe_network: parse_bool(
            env::var("AGENTFOX_ALLOW_UNSAFE_NETWORK").ok().as_deref(),
            false,
        )?,
        build_id: env::var("AGENTFOX_BUILD_ID").unwrap_or_else(|_| "development".into()),
    };
    config.validate()?;
    Ok(config)
}

/// Apply non-None overrides onto a config (used by `daemon` CLI flags).
pub fn with_overrides(
    config: &DaemonConfig,
    overrides: &HashMap<String, Option<serde_json::Value>>,
) -> Result<DaemonConfig, ConfigError> {
    let mut merged = config.clone();
    for (key, value) in overrides {
        let Some(value) = value else { continue };
        match key.as_str() {
            "host" => {
                if let serde_json::Value::String(s) = value {
                    merged.host = s.clone();
                }
            }
            "port" => {
                if let serde_json::Value::Number(n) = value {
                    merged.port = n.as_u64().unwrap_or(0) as u16;
                }
            }
            "api_token" => {
                if let serde_json::Value::String(s) = value {
                    merged.api_token = if s.is_empty() { None } else { Some(s.clone()) };
                }
            }
            "state_dir" => {
                if let serde_json::Value::String(s) = value {
                    merged.state_dir = PathBuf::from(s);
                }
            }
            "request_timeout_seconds" => {
                if let serde_json::Value::Number(n) = value {
                    merged.request_timeout_seconds = n.as_f64().unwrap_or(60.0);
                }
            }
            "idle_timeout_seconds" => {
                if let serde_json::Value::Number(n) = value {
                    merged.idle_timeout_seconds = n.as_f64();
                } else if value.is_null() {
                    merged.idle_timeout_seconds = None;
                }
            }
            "allow_unsafe_network" => {
                if let serde_json::Value::Bool(value) = value {
                    merged.allow_unsafe_network = *value;
                }
            }
            _ => {}
        }
    }
    merged.validate()?;
    Ok(merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_seconds_units() {
        assert_eq!(parse_seconds(Some("500ms")).unwrap(), Some(0.5));
        assert_eq!(parse_seconds(Some("30s")).unwrap(), Some(30.0));
        assert_eq!(parse_seconds(Some("5m")).unwrap(), Some(300.0));
        assert_eq!(parse_seconds(Some("2h")).unwrap(), Some(7200.0));
        assert_eq!(parse_seconds(Some("42")).unwrap(), Some(42.0));
        assert_eq!(parse_seconds(None).unwrap(), None);
        assert!(parse_seconds(Some("zzz")).is_err());
    }

    #[test]
    fn loopback_detection() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("::1"));
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("192.168.1.5"));
        assert!(!is_loopback_host("example.com"));
    }

    #[test]
    fn unsafe_bind_requires_token() {
        let mut config = DaemonConfig {
            host: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            api_token: None,
            state_dir: PathBuf::from("/tmp/x"),
            request_timeout_seconds: 60.0,
            idle_timeout_seconds: None,
            allow_unsafe_network: false,
            build_id: "test".into(),
        };
        assert!(config.validate().is_err());
        config.api_token = Some("secret".into());
        assert!(config.validate().is_ok());
        config.api_token = None;
        config.allow_unsafe_network = true;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn overrides_apply_unsafe_network_and_reject_non_finite_timeouts() {
        let config = DaemonConfig {
            host: "127.0.0.1".into(),
            port: DEFAULT_PORT,
            api_token: None,
            state_dir: PathBuf::from("/tmp/x"),
            request_timeout_seconds: 60.0,
            idle_timeout_seconds: None,
            allow_unsafe_network: false,
            build_id: "test".into(),
        };
        let overrides = HashMap::from([
            ("host".into(), Some(serde_json::json!("0.0.0.0"))),
            ("allow_unsafe_network".into(), Some(serde_json::json!(true))),
        ]);
        assert!(
            with_overrides(&config, &overrides)
                .unwrap()
                .allow_unsafe_network
        );

        for timeout in [f64::NAN, f64::INFINITY] {
            let mut invalid = config.clone();
            invalid.request_timeout_seconds = timeout;
            assert!(invalid.validate().is_err());
            invalid.request_timeout_seconds = 1.0;
            invalid.idle_timeout_seconds = Some(timeout);
            assert!(invalid.validate().is_err());
        }
    }
}
