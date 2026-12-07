//! Client-local visits, accepted only from the current compact browser view.
use crate::platform::preferences::{self, Preference};
use dioxus::prelude::*;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

const LIMIT: usize = 6;
const OWNERS: usize = 12;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub machine: String,
    pub principal: String,
    pub profile: String,
}
impl Key {
    fn valid(&self) -> bool {
        let label = |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
        label(&self.machine)
            && label(&self.principal)
            && kanto_contracts::browser::valid_profile(&self.profile)
    }
}

pub(crate) fn page_url(url: &str) -> Option<url::Url> {
    if url.len() > kanto_contracts::browser::MAX_URL || url.chars().any(char::is_control) {
        return None;
    }
    url::Url::parse(url).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

fn recent_url(url: &str) -> Option<String> {
    let mut url = page_url(url)?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    entries: Vec<(Key, Vec<String>)>,
}
impl Record {
    fn decode(raw: &str) -> Option<Self> {
        if raw.len() > MAX_BYTES {
            return None;
        }
        let mut record: Self = serde_json::from_str(raw).ok()?;
        if record.entries.len() > OWNERS
            || record.entries.iter().enumerate().any(|(i, (key, pages))| {
                !key.valid()
                    || pages.len() > LIMIT
                    || record.entries[..i].iter().any(|(other, _)| other == key)
                    || pages
                        .iter()
                        .enumerate()
                        .any(|(i, url)| page_url(url).is_none() || pages[..i].contains(url))
            })
        {
            return None;
        }
        for (_, pages) in &mut record.entries {
            let mut clean = Vec::new();
            for url in pages.drain(..).filter_map(|url| recent_url(&url)) {
                if !clean.contains(&url) {
                    clean.push(url);
                }
            }
            *pages = clean;
        }
        Some(record)
    }
    fn pages(&self, key: &Key) -> Vec<String> {
        self.entries
            .iter()
            .find(|(other, _)| other == key)
            .map(|(_, pages)| pages.clone())
            .unwrap_or_default()
    }
    fn remember(&mut self, key: Key, url: String) -> bool {
        if !key.valid() {
            return false;
        }
        let Some(url) = recent_url(&url) else {
            return false;
        };
        let mut pages = self.pages(&key);
        if pages.first() == Some(&url) {
            return false;
        }
        pages.retain(|other| *other != url);
        pages.insert(0, url);
        pages.truncate(LIMIT);
        self.entries.retain(|(other, _)| *other != key);
        self.entries.insert(0, (key, pages));
        self.entries.truncate(OWNERS);
        while serde_json::to_string(self).is_ok_and(|raw| raw.len() > MAX_BYTES) {
            self.entries.pop();
        }
        true
    }
}

/// A write to the saved record, applied in order.
enum Write {
    Remember(Key, String),
    /// Settings → Clear browsing data: one person's pages on one machine.
    Forget {
        machine: String,
        principal: String,
    },
}

#[derive(Clone, Copy)]
pub(in crate::features::browser) struct Store {
    record: Signal<Record>,
    writer: Coroutine<Write>,
}
impl Store {
    pub(super) fn pages(self, key: &Key) -> Vec<String> {
        self.record.read().pages(key)
    }
    pub(super) fn remember(self, key: Key, url: String) {
        self.writer.send(Write::Remember(key, url));
    }
    pub(in crate::features::browser) fn forget(self, machine: String, principal: String) {
        self.writer.send(Write::Forget { machine, principal });
    }
}

/// Root lifetime keeps visits across tab closure. The coroutine starts after hydration,
/// queues visits during the initial read, and serializes all writes without polling.
pub(crate) fn provide() {
    let mut record = use_signal(Record::default);
    let writer = use_coroutine(move |mut visits: UnboundedReceiver<Write>| async move {
        if let Ok(Some(raw)) = preferences::load(Preference::RecentPages).await {
            if let Some(saved) = Record::decode(&raw) {
                let clean = serde_json::to_string(&saved);
                record.set(saved);
                if let Ok(clean) = clean {
                    if clean != raw {
                        let _ = preferences::save(Preference::RecentPages, clean).await;
                    }
                }
            }
        }
        while let Some(write) = visits.next().await {
            let mut next = record.peek().clone();
            let changed = match write {
                Write::Remember(key, url) => next.remember(key, url),
                Write::Forget { machine, principal } => {
                    let before = next.entries.len();
                    next.entries
                        .retain(|(key, _)| key.machine != machine || key.principal != principal);
                    next.entries.len() != before
                }
            };
            if changed {
                let raw = serde_json::to_string(&next);
                record.set(next);
                if let Ok(raw) = raw {
                    let _ = preferences::save(Preference::RecentPages, raw).await;
                }
            }
        }
    });
    use_context_provider(|| Store { record, writer });
}

/// The phone's new tab page, as the mock: recent pages in one card of rows,
/// or nothing. Settings → Browser → Clear browsing data empties it.
#[component]
pub(super) fn Recent(
    pages: Vec<String>,
    disabled: bool,
    onaddress: EventHandler<String>,
) -> Element {
    rsx! {
        div { class: "phone-new-tab", onwheel: move |event: WheelEvent| event.stop_propagation(),
            if !pages.is_empty() {
                h2 { "Recent" }
                ul { class: "phone-new-tab-card", aria_label: "Recent pages",
                    for url in pages {
                        li { key: "{url}",
                            button { r#type: "button", disabled,
                                onclick: { let url = url.clone(); move |event: MouseEvent| {
                                    event.stop_propagation();
                                    onaddress.call(url.clone());
                                } },
                                span { class: "phone-tool-icon", aria_hidden: "true",
                                    if let Some(mark) = site_mark(&url) {
                                        super::SiteMark { name: mark }
                                    } else {
                                        svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                            circle { cx: "12", cy: "12", r: "10" }
                                            path { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }
                                            path { d: "M2 12h20" }
                                        }
                                    }
                                }
                                span { class: "phone-tool-text",
                                    span { class: "phone-tool-name", "{site_name(&url)}" }
                                    span { class: "phone-tool-where", "{crate::features::workspace::shown_url(&url)}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn site_mark(url: &str) -> Option<&'static str> {
    let url = page_url(url)?;
    let host = url.host_str()?.trim_start_matches("www.");
    match host {
        "google.com" => Some("Google"),
        "github.com" => Some("GitHub"),
        "youtube.com" => Some("YouTube"),
        host if host == "wikipedia.org" || host.ends_with(".wikipedia.org") => Some("Wikipedia"),
        _ => None,
    }
}

fn site_name(url: &str) -> String {
    page_url(url)
        .and_then(|url| {
            url.host_str()
                .map(|host| host.strip_prefix("www.").unwrap_or(host).to_owned())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(profile: &str) -> Key {
        Key {
            machine: "a".repeat(32),
            principal: "person".into(),
            profile: profile.into(),
        }
    }

    #[test]
    fn visits_dedupe_newest_first_and_keep_six_after_reload() {
        let mut record = Record::default();
        for n in 0..8 {
            record.remember(key("sandbox"), format!("https://example.com/{n}"));
        }
        record.remember(key("sandbox"), "https://example.com/4".into());
        let restored = Record::decode(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(
            restored.pages(&key("sandbox")),
            [4, 7, 6, 5, 3, 2].map(|n| format!("https://example.com/{n}"))
        );
    }

    #[test]
    fn saved_visits_reject_schemes_oversize_and_never_cross_owners() {
        let mut record = Record::default();
        for url in [
            "about:blank",
            "file:///tmp/a",
            "javascript:alert(1)",
            "https://",
            "https://user:secret@example.com",
        ] {
            assert!(!record.remember(key("sandbox"), url.into()));
        }
        record.remember(
            key("sandbox"),
            "https://example.com/?token=secret#sign-in".into(),
        );
        assert_eq!(record.pages(&key("sandbox")), ["https://example.com/"]);
        let mut other = key("sandbox");
        other.principal = "other".into();
        assert!(record.pages(&other).is_empty());
        other = key("sandbox");
        other.machine = "b".repeat(32);
        assert!(record.pages(&other).is_empty());
        assert!(record.pages(&key("work")).is_empty());
        assert!(Record::decode(&" ".repeat(MAX_BYTES + 1)).is_none());
    }
}
