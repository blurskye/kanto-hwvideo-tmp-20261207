use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use super::config::{atomic_private_write, Config};

const BEGIN: &str = "// BEGIN AgentFox managed network settings";
const END: &str = "// END AgentFox managed network settings";

/// Whether the embedding host composites the page's layers itself (engine patch
/// 0025): it set the live-view socket and asked for layers.
pub(crate) fn layers_requested() -> bool {
    std::env::var_os("AGENTFOX_VIDEO_SOCKET").is_some()
        && std::env::var("AGENTFOX_VIDEO_LAYERS").is_ok_and(|value| value == "1")
}

/// Whether the embedding host takes the engine's sound (engine patch 0029): every
/// stream then plays into the engine's own sink and no sound device is opened.
fn sound_sink_requested() -> bool {
    std::env::var("AGENTFOX_AUDIO_SINK").is_ok_and(|value| value == "1")
}

/// Keeps the sound of an engine whose window sits in a host's panel off the
/// owner's speakers when no host sink takes it. A zero volume scale keeps every
/// stream playing at its normal speed; a null audio context would fail audio-only
/// media in a way the page can see. Firefox reads this pref as a string. With the
/// sink the scale stays 1, or the host would get silence.
fn speaker_silence(sound_sink: bool) -> Option<(&'static str, Value)> {
    (!sound_sink).then(|| ("media.volume_scale", json!("0.0")))
}

fn entries(config: &Config, relay: Option<&Path>) -> Vec<(&'static str, Value)> {
    // A killed browser opens fresh: no restore page and no safe-mode prompt.
    let mut entries = vec![
        ("browser.sessionstore.resume_from_crash", json!(false)),
        ("toolkit.startup.max_resumed_crashes", json!(-1)),
    ];
    // The engine's own window sits in the host's panel on Windows and macOS
    // (contract C7): it draws without the system compositor, and its sound
    // never reaches the speakers.
    if cfg!(any(windows, target_os = "macos")) {
        entries.push(("gfx.webrender.compositor", json!(false)));
        entries.extend(speaker_silence(sound_sink_requested()));
    }
    if cfg!(windows) {
        entries.push(("gfx.webrender.layer-compositor", json!(false)));
    }
    if config.protected() {
        entries.extend([
            (
                "network.proxy.type",
                json!(if relay.is_some() { 1 } else { 0 }),
            ),
            ("network.proxy.no_proxies_on", json!("")),
            ("network.proxy.allow_bypass", json!(false)),
            ("network.proxy.failover_direct", json!(false)),
            ("network.proxy.allow_hijacking_localhost", json!(true)),
            ("network.proxy.http", json!("")),
            ("network.proxy.ssl", json!("")),
            ("network.proxy.share_proxy_settings", json!(false)),
            (
                "network.proxy.socks",
                json!(relay
                    .map(|path| format!("file://{}", path.display()))
                    .unwrap_or_default()),
            ),
            ("network.proxy.socks_port", json!(0)),
            ("network.proxy.socks_version", json!(5)),
            ("network.proxy.socks5_remote_dns", json!(true)),
            ("network.trr.mode", json!(5)),
            ("network.dns.disablePrefetch", json!(true)),
            ("network.dns.disablePrefetchFromHTTPS", json!(true)),
            ("network.prefetch-next", json!(false)),
            ("network.predictor.enabled", json!(false)),
            ("network.predictor.enable-prefetch", json!(false)),
            ("network.http.speculative-parallel-limit", json!(0)),
            ("network.http.http3.enable", json!(false)),
            ("network.captive-portal-service.enabled", json!(false)),
            ("network.connectivity-service.enabled", json!(false)),
            ("media.peerconnection.enabled", json!(false)),
        ]);
    }
    // Layers come from WebRender's software compositor; the window still presents
    // as usual and pages see the same rendering.
    if layers_requested() {
        entries.extend([
            ("gfx.webrender.software", json!(true)),
            ("gfx.webrender.agentfox.layers", json!(true)),
        ]);
    }
    if let Some(locale) = &config.locale {
        entries.push(("intl.locale.requested", json!(locale)));
    }
    if let Some(languages) = config.languages.as_ref().or(config.locale.as_ref()) {
        entries.push(("intl.accept_languages", json!(languages)));
    }
    entries
}

fn pref_name(line: &str) -> Option<&str> {
    line.trim_start()
        .strip_prefix("user_pref(\"")?
        .split_once('"')
        .map(|(key, _)| key)
}

fn read_if_present(path: &Path) -> std::io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

/// user.js overrides Firefox's prefs.js at startup; clear expired managed prefs
/// there too so a reopened profile doesn't retain an old SOCKS path or locale.
pub(super) fn install(profile: &Path, config: &Config, relay: Option<&Path>) -> Result<(), String> {
    let result = (|| {
        let original = read_if_present(&profile.join("user.js"))?;
        let next = entries(config, relay);
        let mut preserved = String::new();
        let mut previous = BTreeSet::new();
        let mut managed = false;
        for line in original.lines() {
            match line {
                BEGIN => managed = true,
                END => managed = false,
                _ if managed => {
                    previous.extend(pref_name(line));
                }
                _ => {
                    preserved.push_str(line);
                    preserved.push('\n');
                }
            }
        }
        if previous.is_empty() && next.is_empty() {
            return Ok(());
        }
        let active = next.iter().map(|(key, _)| *key).collect::<BTreeSet<_>>();
        if previous.iter().any(|key| !active.contains(key)) {
            let old = read_if_present(&profile.join("prefs.js"))?;
            let restored = old
                .lines()
                .filter(|line| {
                    pref_name(line)
                        .is_none_or(|key| !previous.contains(key) || active.contains(key))
                })
                .map(|line| format!("{line}\n"))
                .collect::<String>();
            if !old.is_empty() {
                atomic_private_write(profile, "prefs.js", restored.as_bytes())?;
            }
        }
        if !next.is_empty() {
            preserved.push_str(BEGIN);
            preserved.push('\n');
            for (key, value) in next {
                preserved.push_str(&format!("user_pref({key:?}, {value});\n"));
            }
            preserved.push_str(END);
            preserved.push('\n');
        }
        atomic_private_write(profile, "user.js", preserved.as_bytes())
    })();
    result.map_err(|error| format!("install managed network preferences: {error}"))
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn every_profile_opens_fresh_after_a_crash() {
        let entries = entries(&Config::default(), None);
        let value = |name: &str| {
            entries
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            value("browser.sessionstore.resume_from_crash"),
            Some(json!(false))
        );
        assert_eq!(
            value("toolkit.startup.max_resumed_crashes"),
            Some(json!(-1))
        );
        let window = cfg!(any(windows, target_os = "macos"));
        assert_eq!(
            value("gfx.webrender.compositor").is_some(),
            window,
            "the system compositor is off only where the engine has its own window"
        );
        assert_eq!(
            value("media.volume_scale"),
            (window && !sound_sink_requested()).then(|| json!("0.0")),
            "silent on the speakers only where the engine has its own window and no \
             host takes its sound"
        );
        assert_eq!(
            value("gfx.webrender.layer-compositor").is_some(),
            cfg!(windows)
        );
        assert!(value("network.proxy.type").is_none());
    }

    #[test]
    fn a_host_sound_sink_needs_the_full_volume() {
        assert_eq!(speaker_silence(true), None);
        assert_eq!(
            speaker_silence(false),
            Some(("media.volume_scale", json!("0.0")))
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::net::namespace::RuntimeDir;

    #[test]
    fn resets_only_managed_prefs_on_reopen() {
        let dir = RuntimeDir::create().unwrap();
        let proxy = Config::default()
            .overridden(&json!({"proxy":"https://alice:SECRET@example.net"}), true)
            .unwrap();
        install(dir.path(), &proxy, Some(Path::new("/tmp/socks"))).unwrap();
        let user_js = fs::read_to_string(dir.path().join("user.js")).unwrap();
        assert!(user_js.contains("file:///tmp/socks"));
        assert!(!user_js.contains("SECRET"));
        fs::write(
            dir.path().join("prefs.js"),
            format!("{user_js}user_pref(\"custom\", 47);\n"),
        )
        .unwrap();
        install(dir.path(), &Config::default(), None).unwrap();
        let user_js = fs::read_to_string(dir.path().join("user.js")).unwrap();
        assert_eq!(
            user_js,
            format!(
                "{BEGIN}\nuser_pref(\"browser.sessionstore.resume_from_crash\", false);\n\
user_pref(\"toolkit.startup.max_resumed_crashes\", -1);\n{END}\n"
            )
        );
        let prefs_js = fs::read_to_string(dir.path().join("prefs.js")).unwrap();
        assert!(prefs_js.contains("custom"));
        assert!(!prefs_js.contains("network.proxy.socks"));
        assert!(prefs_js.contains("browser.sessionstore.resume_from_crash"));
    }
}
