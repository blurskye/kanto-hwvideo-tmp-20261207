//! The Shields filtering core: serialized engine frames, the owner's custom rules,
//! and request and cosmetic decisions. The engine links it into libxul behind
//! nsIAgentFoxShields (patch 0015, browser/components/adblock), which the
//! parent-process Shields module calls on the main thread.

use std::collections::{HashMap, HashSet};

pub mod frame;
use frame::Frame;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::{MimeType, Resource, ResourceType};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;

const MAX_CUSTOM: usize = 64 * 1024;
const MAX_URL: usize = 32 * 1024;
const MAX_TOKENS: usize = 64 * 1024;
const MAX_REDIRECT: usize = 64 * 1024;
pub const MATCHED: u32 = 1;
pub const IMPORTANT: u32 = 2;
pub const EXCEPTION: u32 = 4;
pub const TRACKER: u32 = 8;
type CosmeticTokens = Vec<(String, u16)>;

/// Each tier's matcher and tracker engines, and the custom rules. adblock runs
/// in its single-thread mode: a value stays on the thread that made it.
#[derive(Default)]
pub struct Shields {
    tiers: [Option<(Engine, Engine)>; 4],
    custom: Option<Engine>,
}

// Bundles do not serialize resources. These small local replacements and aliases
// are intentionally fixed, not arbitrary JavaScript downloaded with filter lists.
fn resources(engine: &mut Engine) {
    engine.use_resources([
        ("noop.js", &["empty"][..], ResourceType::Mime(MimeType::ApplicationJavascript), "Lyogbm9vcCAqLw=="),
        ("noop.css", &[][..], ResourceType::Mime(MimeType::TextCss), "Lyogbm9vcCAqLw=="),
        ("noop.html", &["blank.html"][..], ResourceType::Mime(MimeType::TextHtml), "PCFkb2N0eXBlIGh0bWw+"),
        ("1x1.gif", &["transparent.gif"][..], ResourceType::Mime(MimeType::ImageGif), "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"),
        ("noop.txt", &["empty.txt"][..], ResourceType::Mime(MimeType::TextPlain), ""),
        ("google-analytics_analytics.js", &["analytics.js"][..], ResourceType::Mime(MimeType::ApplicationJavascript), ""),
        ("googletagmanager_gtm.js", &["gtm.js"][..], ResourceType::Mime(MimeType::ApplicationJavascript), ""),
        ("noeval.js", &["noeval-silent.js"][..], ResourceType::Template, ""),
    ].map(|(name, aliases, kind, content)| Resource {
        name: name.into(),
        aliases: aliases.iter().map(|name| (*name).into()).collect(),
        kind,
        content: match name {
            "noeval.js" => STANDARD.encode("window.eval = function () { return undefined; };"),
            "google-analytics_analytics.js" => STANDARD.encode(
                "(()=>{const ga=()=>{};ga.create=()=>({get:ga,send:ga,set:ga});ga.getAll=()=>[];ga.loaded=true;window[window.GoogleAnalyticsObject||'ga']??=ga;})();"
            ),
            "googletagmanager_gtm.js" => STANDARD.encode(
                "(()=>{window.dataLayer??=[];window.gtag??=(...args)=>window.dataLayer.push(args);window.google_tag_manager??={};})();"
            ),
            _ => content.into(),
        },
        dependencies: Vec::new(),
        permission: Default::default(),
    }));
}

fn decode(bytes: &[u8], tier: u32) -> Option<(Engine, Engine)> {
    let frame = Frame::read(bytes)?;
    if u32::from(frame.tier) != tier {
        return None;
    }
    let mut matcher = Engine::default();
    let mut trackers = Engine::default();
    matcher.deserialize(frame.matcher).ok()?;
    trackers.deserialize(frame.trackers).ok()?;
    resources(&mut matcher);
    Some((matcher, trackers))
}

impl Shields {
    /// Replaces one tier's engines with a frame the daemon compiled. On false
    /// (another format, another tier, a damaged frame) the tier keeps what it had.
    pub fn load(&mut self, bytes: &[u8], tier: u32) -> bool {
        if !(1..=frame::MAX_ENGINE).contains(&bytes.len()) {
            return false;
        }
        let Some(engines) = decode(bytes, tier) else {
            return false;
        };
        self.tiers[tier as usize - 1] = Some(engines);
        true
    }

    /// Replaces the custom rules, one per line; empty clears them. On false (a
    /// rule that does not parse, or too much text) the old rules stay.
    pub fn set_custom(&mut self, rules: &str) -> bool {
        if rules.len() > MAX_CUSTOM {
            return false;
        }
        if rules.is_empty() {
            self.custom = None;
            return true;
        }
        let mut set = FilterSet::new(false);
        for line in rules.lines() {
            if !line.trim().is_empty()
                && !line.starts_with(['!', '['])
                && set.add_filter(line, ParseOptions::default()).is_err()
            {
                return false;
            }
        }
        let mut engine = Engine::from_filter_set(set, true);
        resources(&mut engine);
        self.custom = Some(engine);
        true
    }

    /// The flags for one request, and the replacement (a data: URL) when the
    /// rule that blocks it redirects.
    pub fn check(&self, url: &str, source: &str, kind: &str, tier: u32) -> (u32, Option<String>) {
        if url.len() > MAX_URL || source.len() > MAX_URL || kind.len() > 32 {
            return (0, None);
        }
        let Ok(request) = Request::new(url, source, kind) else {
            return (0, None);
        };
        let (flags, redirect) = self.decide(&request, tier);
        (flags, redirect.filter(|value| value.len() <= MAX_REDIRECT))
    }

    /// Cosmetic filtering for a document as JSON {selectors, script}. Tokens are
    /// JSON [classes, ids], each a list of [name, count] seen in the document.
    /// None for input out of bounds.
    pub fn cosmetic(&self, url: &str, tier: u32, tokens: &str, scriptlets: bool) -> Option<String> {
        if url.len() > MAX_URL || tokens.len() > MAX_TOKENS {
            return None;
        }
        let (classes, ids): (CosmeticTokens, CosmeticTokens) = serde_json::from_str(tokens).ok()?;
        if !(1..=4).contains(&tier) || classes.len() + ids.len() > 512 {
            return None;
        }
        let mut ranked = HashMap::new();
        let classes: Vec<_> = classes
            .into_iter()
            .map(|(name, count)| {
                ranked.insert(format!(".{name}"), count);
                name
            })
            .collect();
        let ids: Vec<_> = ids
            .into_iter()
            .map(|(name, count)| {
                ranked.insert(format!("#{name}"), count);
                name
            })
            .collect();
        let engines: Vec<_> = self
            .selected(tier)
            .into_iter()
            .chain(self.custom.iter())
            .collect();
        let values: Vec<_> = engines
            .iter()
            .map(|e| e.url_cosmetic_resources(url))
            .collect();
        let exceptions = values
            .iter()
            .flat_map(|r| r.exceptions.iter().cloned())
            .collect();
        let generichide = values.iter().any(|r| r.generichide);
        let specific: HashSet<_> = values
            .iter()
            .flat_map(|r| r.hide_selectors.iter().cloned())
            .collect();
        let mut selectors = specific.clone();
        if !generichide {
            for engine in engines {
                selectors.extend(engine.hidden_class_id_selectors(&classes, &ids, &exceptions));
            }
        }
        let mut selectors: Vec<_> = selectors
            .into_iter()
            .filter(|selector| selector.len() <= 1024 && !exceptions.contains(selector))
            .collect();
        // Domain-scoped rules first, then generic rules weighted by the DOM's
        // observed class/id frequency (including complex selectors with that prefix).
        let priority = |selector: &String| {
            let end = selector
                .char_indices()
                .skip(1)
                .find(|(_, c)| *c != '-' && *c != '_' && !c.is_alphanumeric())
                .map_or(selector.len(), |(index, _)| index);
            let key = &selector[..end];
            (
                specific.contains(selector),
                ranked.get(key).copied().unwrap_or(0),
            )
        };
        selectors.sort_unstable_by(|a, b| priority(b).cmp(&priority(a)).then_with(|| a.cmp(b)));
        let mut budget: usize = 64 * 1024;
        selectors.retain(|selector| {
            if let Some(remaining) = budget.checked_sub(selector.len() + 25) {
                budget = remaining;
                true
            } else {
                false
            }
        });
        let script = if scriptlets {
            values
                .iter()
                .map(|r| r.injected_script.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            String::new()
        };
        let value = json!({
            "selectors": selectors,
            "script": if script.len() <= 64 * 1024 { script } else { String::new() },
        });
        Some(value.to_string())
    }

    fn engines(&self, tier: u32) -> Option<&(Engine, Engine)> {
        self.tiers
            .get(tier.checked_sub(1)? as usize)?
            .as_ref()
            .or_else(|| self.tiers[0].as_ref())
    }

    fn selected(&self, tier: u32) -> Option<&Engine> {
        self.engines(tier).map(|pair| &pair.0)
    }

    fn decide(&self, request: &Request, tier: u32) -> (u32, Option<String>) {
        if !(1..=4).contains(&tier) {
            return (0, None);
        }
        let base = self
            .selected(tier)
            .map(|e| e.check_network_request(request));
        let custom = self
            .custom
            .as_ref()
            .map(|e| e.check_network_request_subset(request, false, true));
        let important = custom.as_ref().is_some_and(|m| m.important)
            || base.as_ref().is_some_and(|m| m.important);
        let exception = !important
            && (custom.as_ref().is_some_and(|m| m.exception.is_some())
                || base.as_ref().is_some_and(|m| m.exception.is_some())
                || (custom.as_ref().is_some_and(|m| m.matched)
                    && self.selected(tier).is_some_and(|e| {
                        e.check_network_request_subset(request, false, true)
                            .exception
                            .is_some()
                    })));
        if exception {
            return (EXCEPTION, None);
        }
        if !base.as_ref().is_some_and(|m| m.matched) && !custom.as_ref().is_some_and(|m| m.matched)
        {
            return (0, None);
        }
        let tracker = self
            .engines(tier)
            .is_some_and(|pair| pair.1.check_network_request(request).matched);
        let mut flags = MATCHED;
        if important {
            flags |= IMPORTANT;
        }
        if tracker {
            flags |= TRACKER;
        }
        let redirect = custom
            .and_then(|m| m.redirect)
            .or_else(|| base.and_then(|m| m.redirect));
        (flags, redirect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Once;

    // The engine resolves registrable domains with Gecko's eTLD service; the
    // last two labels are enough for these hosts.
    struct LastTwoLabels;

    impl adblock::url_parser::ResolvesDomain for LastTwoLabels {
        fn get_host_domain(&self, host: &str) -> (usize, usize) {
            let start = host
                .rmatch_indices('.')
                .nth(1)
                .map_or(0, |(index, _)| index + 1);
            (start, host.len())
        }
    }

    fn shields() -> Shields {
        static RESOLVER: Once = Once::new();
        RESOLVER.call_once(|| {
            let _ = adblock::url_parser::set_domain_resolver(Box::new(LastTwoLabels));
        });
        Shields::default()
    }

    fn fixture(tier: u8, rule: &str, tracker: &str) -> Vec<u8> {
        let matcher = Engine::from_rules([rule], ParseOptions::default()).serialize();
        let trackers = Engine::from_rules([tracker], ParseOptions::default()).serialize();
        Frame {
            tier,
            matcher: &matcher,
            trackers: &trackers,
        }
        .write()
        .unwrap()
    }

    #[test]
    fn serialized_pairs_are_tier_checked_and_transactional() {
        let mut shields = shields();
        let standard = fixture(1, "||tracker.example^", "||tracker.example^");
        let aggressive = fixture(2, "||ads.example^", "||tracker.example^");
        // Give the daemon test a frame from this build when both crates run in
        // the combined builder gate, without checking blobs in.
        if let Some(path) = std::env::var_os("AFAB_TEST_FRAME") {
            std::fs::write(path, &standard).unwrap();
        }
        assert!(frame::version().starts_with(concat!(
            "adblock-",
            env!("AFAB_ADBLOCK_VERSION"),
            "/afab-3/fx-"
        )));
        assert!(shields.load(&standard, 1));
        assert!(shields.load(&aggressive, 2));
        assert!(!shields.load(&aggressive, 3));
        assert!(!shields.load(&aggressive[..aggressive.len() - 1], 2));
        let mut incompatible = standard.clone();
        incompatible[4] ^= 1; // frame version
        assert!(!shields.load(&incompatible, 1));
        let mut incompatible = standard.clone();
        incompatible[b"AFAB\x02adblock-".len()] ^= 1; // crate version
        assert!(!shields.load(&incompatible, 1));
        let mut incompatible = standard.clone();
        incompatible[b"AFAB\x02".len() + frame::version().len() - 1] ^= 1; // hasher
        assert!(!shields.load(&incompatible, 1));
        let mut corrupt = standard.clone();
        let start = b"AFAB\x02".len() + frame::version().len() + 1 + 4;
        corrupt[start] ^= 0xff;
        assert!(!shields.load(&corrupt, 1));
        let check = |tier| {
            shields
                .check(
                    "https://tracker.example/path",
                    "https://page.example",
                    "script",
                    tier,
                )
                .0
        };
        assert_eq!(check(1), MATCHED | TRACKER);
        assert_eq!(check(2), 0);
        assert_eq!(check(3), MATCHED | TRACKER); // default tier fallback
        assert_eq!(check(5), 0);
    }

    #[test]
    fn input_out_of_bounds_is_refused() {
        let mut shields = shields();
        assert!(!shields.load(&[], 1));
        assert!(!shields.set_custom(&"x".repeat(MAX_CUSTOM + 1)));
        assert!(shields.set_custom("||example.com^"));
        let request = |url: &str| shields.check(url, "https://test.example", "script", 1);
        assert_eq!(request("https://example.com/").0, MATCHED);
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert_eq!(request(&long), (0, None));
        assert!(
            shields
                .cosmetic("https://example.com", 1, "not json", false)
                .is_none()
        );
        assert!(
            shields
                .cosmetic("https://example.com", 0, "[[],[]]", false)
                .is_none()
        );
        assert!(
            shields
                .cosmetic("https://example.com", 1, "[[],[]]", false)
                .is_some()
        );
        assert!(shields.set_custom(""));
        assert_eq!(
            shields.check("https://example.com/", "https://test.example", "script", 1),
            (0, None)
        );
    }

    #[test]
    fn decisions_and_cosmetic() {
        let mut shields = shields();
        assert!(shields.set_custom(
            "||ad.test^$script,third-party,redirect=noop.js
@@||ad.test/except$script
||ad.test/except/important$script,important
example.com##.sponsor
##.generic-ad
example.com#@#.allowed
##.allowed"
        ));
        let check = |url: &str, source: &str| shields.check(url, source, "script", 1);
        let (flags, resource) = check("https://ad.test/test", "https://example.com");
        assert_eq!(flags, MATCHED);
        assert!(resource.unwrap().starts_with("data:"));
        assert_eq!(check("https://ad.test/test", "https://sub.ad.test").0, 0);
        assert_eq!(
            check("https://ad.test/except/test", "https://example.com").0,
            EXCEPTION
        );
        assert_eq!(
            check("https://ad.test/except/important", "https://example.com").0,
            MATCHED | IMPORTANT
        );
        let result = shields
            .cosmetic(
                "https://example.com",
                1,
                r#"[[["generic-ad",1],["allowed",1]],[]]"#,
                false,
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(value["selectors"], json!([".sponsor", ".generic-ad"]));
    }
}
