//! Main-thread C ABI for the parent-process Shields module.

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::{ptr, slice, thread};

mod frame;
use frame::Frame;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::{MimeType, Resource, ResourceType};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;

const MAX_CUSTOM: usize = 64 * 1024;
const MAX_URL: usize = 32 * 1024;
const MATCHED: u32 = 1;
const IMPORTANT: u32 = 2;
const EXCEPTION: u32 = 4;
const TRACKER: u32 = 8;
type CosmeticTokens = Vec<(String, u16)>;

pub struct Shields {
    owner: thread::ThreadId,
    tiers: [Option<(Engine, Engine)>; 4],
    custom: Option<Engine>,
}

// Read only the immutable owner field before forming any reference to the handle.
// The C caller still owns lifetime and must not race free against any call.
unsafe fn owns(handle: *const Shields) -> bool {
    !handle.is_null() && unsafe { ptr::addr_of!((*handle).owner).read() == thread::current().id() }
}

#[unsafe(no_mangle)]
pub extern "C" fn afab_v1_format() -> *const c_char {
    concat!("adblock-", env!("AFAB_ADBLOCK_VERSION"), "/afab-2\0")
        .as_ptr()
        .cast()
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

fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(f)).ok()
}

// SAFETY: inputs are caller-owned NUL-terminated strings valid for this call.
unsafe fn input<'a>(value: *const c_char, max: usize) -> Option<&'a str> {
    if value.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(value) }.to_bytes();
    (bytes.len() <= max).then_some(())?;
    str::from_utf8(bytes).ok()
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

// ABI version is encoded in the exported symbol names. The JS caller confines
// each handle to the Firefox parent main thread (adblock's single-thread mode).
#[unsafe(no_mangle)]
pub extern "C" fn afab_v1_new() -> *mut Shields {
    Box::into_raw(Box::new(Shields {
        owner: thread::current().id(),
        tiers: std::array::from_fn(|_| None),
        custom: None,
    }))
}

/// # Safety
/// Handle must be valid, non-null and uniquely owned. Bytes must be readable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_load(
    handle: *mut Shields,
    data: *const u8,
    len: usize,
    tier: u32,
) -> bool {
    if !unsafe { owns(handle) } || data.is_null() || !(1..=frame::MAX_ENGINE).contains(&len) {
        return false;
    }
    guarded(|| {
        let bytes = unsafe { slice::from_raw_parts(data, len) };
        let Some(engines) = decode(bytes, tier) else {
            return false;
        };
        unsafe { &mut *handle }.tiers[tier as usize - 1] = Some(engines);
        true
    })
    .unwrap_or(false)
}

/// # Safety
/// Handle must be valid, non-null and uniquely owned. Rules are a UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_custom(handle: *mut Shields, rules: *const c_char) -> bool {
    if !unsafe { owns(handle) } {
        return false;
    }
    guarded(|| {
        let handle = unsafe { &mut *handle };
        let Some(rules) = (unsafe { input(rules, MAX_CUSTOM) }) else {
            return false;
        };
        if rules.is_empty() {
            handle.custom = None;
        } else {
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
            handle.custom = Some(engine);
        }
        true
    })
    .unwrap_or(false)
}

impl Shields {
    fn engines(&self, tier: u32) -> Option<&(Engine, Engine)> {
        self.tiers
            .get(tier.checked_sub(1)? as usize)?
            .as_ref()
            .or_else(|| self.tiers[0].as_ref())
    }

    fn selected(&self, tier: u32) -> Option<&Engine> {
        self.engines(tier).map(|pair| &pair.0)
    }

    fn check(&self, request: &Request, tier: u32) -> (u32, Option<String>) {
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

/// # Safety
/// Handle must be valid and all three input strings NUL-terminated. The redirect
/// out-pointer must be writable; a non-null result must be freed with afab_v1_free_string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_check(
    handle: *const Shields,
    url: *const c_char,
    source: *const c_char,
    kind: *const c_char,
    tier: u32,
    redirect: *mut *mut c_char,
) -> u32 {
    if redirect.is_null() {
        return 0;
    }
    unsafe { *redirect = ptr::null_mut() };
    if !unsafe { owns(handle) } {
        return 0;
    }
    guarded(|| {
        let handle = unsafe { handle.as_ref()? };
        let url = unsafe { input(url, MAX_URL)? };
        let source = unsafe { input(source, MAX_URL)? };
        let kind = unsafe { input(kind, 32)? };
        let request = Request::new(url, source, kind).ok()?;
        let (flags, resource) = handle.check(&request, tier);
        if let Some(resource) = resource.filter(|value| value.len() <= 64 * 1024) {
            unsafe { *redirect = CString::new(resource).ok()?.into_raw() };
        }
        Some(flags)
    })
    .flatten()
    .unwrap_or(0)
}

/// # Safety
/// Handle must be valid and both input strings NUL-terminated. Tokens are JSON
/// arrays of classes and IDs. A non-null result must be freed with afab_v1_free_string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_cosmetic(
    handle: *const Shields,
    url: *const c_char,
    tier: u32,
    tokens: *const c_char,
    scriptlets: bool,
) -> *mut c_char {
    if !unsafe { owns(handle) } {
        return ptr::null_mut();
    }
    guarded(|| {
        let handle = unsafe { handle.as_ref()? };
        let url = unsafe { input(url, MAX_URL)? };
        let (classes, ids): (CosmeticTokens, CosmeticTokens) =
            serde_json::from_str(unsafe { input(tokens, 64 * 1024)? }).ok()?;
        if !(1..=4).contains(&tier) || classes.len() + ids.len() > 512 {
            return None;
        }
        let mut ranked = std::collections::HashMap::new();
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
        let engines: Vec<_> = handle
            .selected(tier)
            .into_iter()
            .chain(handle.custom.iter())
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
        let specific: std::collections::HashSet<_> = values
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
        Some(CString::new(value.to_string()).ok()?.into_raw())
    })
    .flatten()
    .unwrap_or(ptr::null_mut())
}

/// # Safety
/// Pointer must be null or previously returned by this library and not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_free_string(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

/// # Safety
/// Pointer must be null or previously returned by afab_v1_new and not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn afab_v1_free(handle: *mut Shields) {
    if unsafe { owns(handle) } {
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let standard = fixture(1, "||tracker.example^", "||tracker.example^");
        let aggressive = fixture(2, "||ads.example^", "||tracker.example^");
        let handle = afab_v1_new();
        // Give the daemon test an actual library-authored fixture when both
        // crates run in the combined builder gate, without checking blobs in.
        if let Some(path) = std::env::var_os("AFAB_TEST_FRAME") {
            std::fs::write(path, &standard).unwrap();
        }
        unsafe {
            assert_eq!(
                CStr::from_ptr(afab_v1_format()).to_str().unwrap(),
                frame::VERSION
            );
            assert!(afab_v1_load(handle, standard.as_ptr(), standard.len(), 1));
            assert!(afab_v1_load(
                handle,
                aggressive.as_ptr(),
                aggressive.len(),
                2
            ));
            assert!(!afab_v1_load(
                handle,
                aggressive.as_ptr(),
                aggressive.len(),
                3
            ));
            assert!(!afab_v1_load(
                handle,
                aggressive.as_ptr(),
                aggressive.len() - 1,
                2
            ));
            let mut incompatible = standard.clone();
            incompatible[4] ^= 1; // frame version
            assert!(!afab_v1_load(
                handle,
                incompatible.as_ptr(),
                incompatible.len(),
                1
            ));
            let mut incompatible = standard.clone();
            incompatible[b"AFAB\x02adblock-".len()] ^= 1; // crate version
            assert!(!afab_v1_load(
                handle,
                incompatible.as_ptr(),
                incompatible.len(),
                1
            ));
            let mut corrupt = standard.clone();
            let start = b"AFAB\x02".len() + frame::VERSION.len() + 1 + 4;
            corrupt[start] ^= 0xff;
            assert!(!afab_v1_load(handle, corrupt.as_ptr(), corrupt.len(), 1));
            let request = Request::new(
                "https://tracker.example/path",
                "https://page.example",
                "script",
            )
            .unwrap();
            assert_eq!((&*handle).check(&request, 1).0, MATCHED | TRACKER);
            assert_eq!((&*handle).check(&request, 2).0, 0);
            assert_eq!((&*handle).check(&request, 3).0, MATCHED | TRACKER); // default tier fallback
            afab_v1_free(handle);
        }
    }

    #[test]
    fn null_and_wrong_thread_handles_are_rejected() {
        let handle = afab_v1_new();
        let address = handle as usize;
        std::thread::spawn(move || {
            let handle = address as *mut Shields;
            let mut out = ptr::null_mut();
            unsafe {
                assert!(!afab_v1_custom(handle, c"||example.com^".as_ptr()));
                assert_eq!(
                    afab_v1_check(
                        handle,
                        c"https://example.com".as_ptr(),
                        c"https://test.example".as_ptr(),
                        c"script".as_ptr(),
                        1,
                        &mut out
                    ),
                    0
                );
                assert!(out.is_null());
                assert!(
                    afab_v1_cosmetic(
                        handle,
                        c"https://example.com".as_ptr(),
                        1,
                        c"[[],[]]".as_ptr(),
                        false
                    )
                    .is_null()
                );
            }
        })
        .join()
        .unwrap();
        unsafe {
            assert!(!afab_v1_load(ptr::null_mut(), ptr::null(), 0, 1));
            assert!(!afab_v1_custom(ptr::null_mut(), c"".as_ptr()));
            assert_eq!(
                afab_v1_check(
                    ptr::null(),
                    c"".as_ptr(),
                    c"".as_ptr(),
                    c"".as_ptr(),
                    1,
                    ptr::null_mut()
                ),
                0
            );
            assert!(
                afab_v1_cosmetic(ptr::null(), c"".as_ptr(), 1, c"[[],[]]".as_ptr(), false)
                    .is_null()
            );
            afab_v1_free(ptr::null_mut());
            afab_v1_free(handle);
        }
    }

    #[test]
    fn ffi_decisions_and_cosmetic() {
        let handle = afab_v1_new();
        let rules = c"||ad.test^$script,third-party,redirect=noop.js
@@||ad.test/except$script
||ad.test/except/important$script,important
example.com##.sponsor
##.generic-ad
example.com#@#.allowed
##.allowed";
        unsafe {
            assert!(afab_v1_custom(handle, rules.as_ptr()));
            let check = |url: &CStr, source: &CStr| {
                let mut redirect = ptr::null_mut();
                let flags = afab_v1_check(
                    handle,
                    url.as_ptr(),
                    source.as_ptr(),
                    c"script".as_ptr(),
                    1,
                    &mut redirect,
                );
                let data = (!redirect.is_null())
                    .then(|| CStr::from_ptr(redirect).to_str().unwrap().to_owned());
                afab_v1_free_string(redirect);
                (flags, data)
            };
            let (flags, resource) = check(c"https://ad.test/test", c"https://example.com");
            assert_eq!(flags, MATCHED);
            assert!(resource.unwrap().starts_with("data:"));
            assert_eq!(check(c"https://ad.test/test", c"https://sub.ad.test").0, 0);
            assert_eq!(
                check(c"https://ad.test/except/test", c"https://example.com").0,
                EXCEPTION
            );
            assert_eq!(
                check(c"https://ad.test/except/important", c"https://example.com").0,
                MATCHED | IMPORTANT
            );
            let result = afab_v1_cosmetic(
                handle,
                c"https://example.com".as_ptr(),
                1,
                c"[[[\"generic-ad\",1],[\"allowed\",1]],[]]".as_ptr(),
                false,
            );
            let value: serde_json::Value =
                serde_json::from_str(CStr::from_ptr(result).to_str().unwrap()).unwrap();
            assert_eq!(value["selectors"], json!([".sponsor", ".generic-ad"]));
            afab_v1_free_string(result);
            afab_v1_free(handle);
        }
    }
}
