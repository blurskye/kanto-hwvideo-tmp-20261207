//! Ad blocking settings: one level for every site, the filter lists the engine uses, the
//! owner's own rules and the sites set apart from the level by the address box's shield.
//! AgentFox runs Brave's filter engine; Strict is its aggressive mode.
use super::{BrowserError, BrowserResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Lists the owner can have, built-in ones included.
pub const MAX_FILTER_LISTS: usize = 32;
/// The engine takes up to 512 rules and 64 KiB of them.
pub const MAX_ADBLOCK_RULES_TEXT: usize = 64 * 1024;
pub const MAX_ADBLOCK_RULES: usize = 512;
pub const MAX_ADBLOCK_RULE: usize = 2048;
/// Each site is set for both its plain and its www. host, and the engine keeps 512.
pub const MAX_ADBLOCK_SITES: usize = 200;
pub const MAX_FILTER_LIST_URL: usize = 2048;
pub const MAX_FILTER_LIST_NAME: usize = 80;
pub const FILTER_LIST_ADDRESS_ERROR: &str =
    "Enter the list address, like https://example.com/list.txt.";
pub const FILTER_LIST_DUPLICATE_ERROR: &str = "That list is already added.";

/// How much every site blocks unless the shield set it apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserBlocking {
    Off,
    #[default]
    Standard,
    /// Also blocks ads the site serves itself: Brave's aggressive mode.
    Strict,
}

impl BrowserBlocking {
    pub const ALL: [Self; 3] = [Self::Off, Self::Standard, Self::Strict];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Standard => "Standard",
            Self::Strict => "Strict",
        }
    }

    /// What the choice does, in a few words.
    pub fn caption(self) -> &'static str {
        match self {
            Self::Off => "Shows ads unless a site is turned on",
            Self::Standard => "Blocks ads and trackers from other sites",
            Self::Strict => "Also blocks ads from the site itself",
        }
    }

    /// The level's name in AgentFox's engine.
    pub fn engine_level(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Standard => "standard",
            Self::Strict => "aggressive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserFilterList {
    pub id: String,
    pub name: String,
    pub url: String,
    pub on: bool,
}

/// A list that comes with the browser. It can be turned off but not removed.
pub struct BuiltInFilterList {
    pub id: &'static str,
    pub name: &'static str,
    /// What it blocks, in a few words.
    pub blocks: &'static str,
    pub url: &'static str,
    pub on: bool,
    /// Counted as trackers rather than ads on the page.
    pub tracker: bool,
}

/// As in Brave, the first three are on.
pub const BUILT_IN_FILTER_LISTS: [BuiltInFilterList; 6] = [
    BuiltInFilterList {
        id: "easylist",
        name: "EasyList",
        blocks: "Ads",
        url: "https://easylist.to/easylist/easylist.txt",
        on: true,
        tracker: false,
    },
    BuiltInFilterList {
        id: "easyprivacy",
        name: "EasyPrivacy",
        blocks: "Trackers",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        on: true,
        tracker: true,
    },
    BuiltInFilterList {
        id: "ubo",
        name: "uBlock Origin filters",
        blocks: "Ads and trackers the others miss",
        url: "https://ublockorigin.github.io/uAssets/filters/filters.txt",
        on: true,
        tracker: false,
    },
    BuiltInFilterList {
        id: "cookies",
        name: "EasyList Cookie",
        blocks: "Cookie notices",
        url: "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt",
        on: false,
        tracker: false,
    },
    BuiltInFilterList {
        id: "annoyances",
        name: "Fanboy's Annoyances",
        blocks: "Pop-ups and chat boxes",
        url: "https://secure.fanboy.co.nz/fanboy-annoyance.txt",
        on: false,
        tracker: false,
    },
    BuiltInFilterList {
        id: "social",
        name: "Fanboy's Social",
        blocks: "Share buttons and social widgets",
        url: "https://easylist.to/easylist/fanboy-social.txt",
        on: false,
        tracker: false,
    },
];

pub fn built_in_list(id: &str) -> Option<&'static BuiltInFilterList> {
    BUILT_IN_FILTER_LISTS.iter().find(|list| list.id == id)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserAdblock {
    pub revision: u64,
    pub level: BrowserBlocking,
    pub lists: Vec<BrowserFilterList>,
    /// The owner's own rules, one per line, in Adblock Plus syntax.
    pub rules: String,
    /// Sites set apart from the level: host to on or off.
    pub sites: BTreeMap<String, bool>,
}

impl Default for BrowserAdblock {
    fn default() -> Self {
        Self {
            revision: 0,
            level: BrowserBlocking::Standard,
            lists: BUILT_IN_FILTER_LISTS
                .iter()
                .map(|list| BrowserFilterList {
                    id: list.id.into(),
                    name: list.name.into(),
                    url: list.url.into(),
                    on: list.on,
                })
                .collect(),
            rules: String::new(),
            sites: BTreeMap::new(),
        }
    }
}

impl BrowserAdblock {
    /// Whether a site's ads are blocked: its own setting from the shield, else the level.
    pub fn blocks_on(&self, site: &str) -> bool {
        self.sites
            .get(site)
            .copied()
            .unwrap_or(self.level != BrowserBlocking::Off)
    }

    /// The level the engine uses for a site set on.
    pub fn on_level(&self) -> BrowserBlocking {
        if self.level == BrowserBlocking::Off {
            BrowserBlocking::Standard
        } else {
            self.level
        }
    }

    pub fn lists_on(&self) -> usize {
        self.lists.iter().filter(|list| list.on).count()
    }

    /// The rules the engine takes: no blank lines, comments or list headers.
    pub fn engine_rules(&self) -> Vec<&str> {
        self.rules
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('!') && !line.starts_with('['))
            .collect()
    }

    /// Applies one change. The revision is the caller's to bump.
    pub fn apply(&mut self, change: &BrowserAdblockChange) -> BrowserResult<()> {
        match change {
            BrowserAdblockChange::Level { level } => self.level = *level,
            BrowserAdblockChange::List { id, on } => {
                self.lists
                    .iter_mut()
                    .find(|list| &list.id == id)
                    .ok_or(BrowserError::InvalidRequest)?
                    .on = *on;
            }
            BrowserAdblockChange::AddList { url } => {
                if filter_list_error(url, &self.lists).is_some()
                    || self.lists.len() >= MAX_FILTER_LISTS
                {
                    return Err(BrowserError::InvalidRequest);
                }
                self.lists
                    .push(filter_list(url).ok_or(BrowserError::InvalidRequest)?);
            }
            BrowserAdblockChange::RemoveList { id } => {
                if built_in_list(id).is_some() || !self.lists.iter().any(|list| &list.id == id) {
                    return Err(BrowserError::InvalidRequest);
                }
                self.lists.retain(|list| &list.id != id);
            }
            BrowserAdblockChange::Rules { rules } => {
                if !valid_rules(rules) {
                    return Err(BrowserError::InvalidRequest);
                }
                self.rules = rules.clone();
            }
            BrowserAdblockChange::Site { site, on } => {
                if adblock_site(site).as_deref() != Some(site.as_str()) {
                    return Err(BrowserError::InvalidRequest);
                }
                // A site that ends up matching the level stops being an exception.
                if *on == (self.level != BrowserBlocking::Off) {
                    self.sites.remove(site);
                } else {
                    if !self.sites.contains_key(site) && self.sites.len() >= MAX_ADBLOCK_SITES {
                        return Err(BrowserError::InvalidRequest);
                    }
                    self.sites.insert(site.clone(), *on);
                }
            }
            BrowserAdblockChange::ForgetSite { site } => {
                self.sites.remove(site);
            }
        }
        Ok(())
    }

    /// Bounds a stored or received value.
    pub fn is_valid(&self) -> bool {
        let mut ids = std::collections::BTreeSet::new();
        let mut urls = std::collections::BTreeSet::new();
        self.lists.len() <= MAX_FILTER_LISTS
            && self.sites.len() <= MAX_ADBLOCK_SITES
            && valid_rules(&self.rules)
            && BUILT_IN_FILTER_LISTS
                .iter()
                .all(|built_in| self.lists.iter().any(|list| list.id == built_in.id))
            && self.lists.iter().all(|list| {
                !list.id.is_empty()
                    && list.id.len() <= 64
                    && !list.name.is_empty()
                    && list.name.len() <= MAX_FILTER_LIST_NAME
                    && normalized_list_url(&list.url).as_deref() == Some(list.url.as_str())
                    && ids.insert(list.id.as_str())
                    && urls.insert(list.url.as_str())
            })
            && self
                .sites
                .keys()
                .all(|site| adblock_site(site).as_deref() == Some(site.as_str()))
    }
}

fn valid_rules(rules: &str) -> bool {
    rules.len() <= MAX_ADBLOCK_RULES_TEXT
        && !rules.contains('\0')
        && rules.lines().all(|line| line.len() <= MAX_ADBLOCK_RULE)
        && rules
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('!') && !line.starts_with('['))
            .count()
            <= MAX_ADBLOCK_RULES
}

/// Each change names what it changes, so it applies to the latest settings without a
/// revision check; the reply's revision orders replies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeBrowserAdblock {
    pub change: BrowserAdblockChange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrowserAdblockChange {
    Level { level: BrowserBlocking },
    List { id: String, on: bool },
    AddList { url: String },
    RemoveList { id: String },
    Rules { rules: String },
    Site { site: String, on: bool },
    ForgetSite { site: String },
}

/// The saved settings, and whether a running browser refused the owner's rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserAdblockSaved {
    pub settings: BrowserAdblock,
    #[serde(default)]
    pub rules_rejected: bool,
}

/// What the engine blocked on the page a tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserPageShields {
    pub blocked: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserPageShieldsRequest {
    pub profile: String,
    pub session: u64,
    pub tab: u32,
}

/// An http(s) address with a dotted host, as the engine downloads it.
fn normalized_list_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_FILTER_LIST_URL {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    let host = url.host_str()?;
    (matches!(url.scheme(), "http" | "https")
        && host.contains('.')
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
    .filter(|url| url.len() <= MAX_FILTER_LIST_URL)
}

/// The add-list field's error, if any.
pub fn filter_list_error(url: &str, lists: &[BrowserFilterList]) -> Option<&'static str> {
    let Some(url) = normalized_list_url(url) else {
        return Some(FILTER_LIST_ADDRESS_ERROR);
    };
    lists
        .iter()
        .any(|list| list.url == url)
        .then_some(FILTER_LIST_DUPLICATE_ERROR)
}

/// An added list is named after its file: https://…/adblock/pro.txt is "pro".
pub fn filter_list(url: &str) -> Option<BrowserFilterList> {
    let normalized = normalized_list_url(url)?;
    let parsed = url::Url::parse(&normalized).ok()?;
    let file = parsed
        .path_segments()
        .and_then(|segments| segments.filter(|segment| !segment.is_empty()).next_back())
        .map(|file| {
            let lower = file.to_ascii_lowercase();
            match [".txt", ".list"].iter().find(|ext| lower.ends_with(**ext)) {
                Some(ext) => &file[..file.len() - ext.len()],
                None => file,
            }
        })
        .filter(|name| !name.is_empty());
    let name: String = file
        .unwrap_or(parsed.host_str().unwrap_or_default())
        .chars()
        .take(MAX_FILTER_LIST_NAME)
        .collect();
    // The id only needs to be steady and unique; the address is unique already.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    }
    Some(BrowserFilterList {
        id: format!("list-{hash:016x}"),
        name,
        url: normalized,
        on: true,
    })
}

/// The site a page belongs to: "https://www.GitHub.com/login" or "github.com" is
/// github.com. Anything that isn't a web address has none.
pub fn adblock_site(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 2048 {
        return None;
    }
    let url = if text.contains("://") {
        url::Url::parse(text).ok()?
    } else {
        url::Url::parse(&format!("https://{text}")).ok()?
    };
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if !matches!(url.scheme(), "http" | "https")
        || !(host.contains('.') || host == "localhost")
        || host.len() > 253
    {
        return None;
    }
    let site = host.strip_prefix("www.").unwrap_or(&host);
    (!site.is_empty()).then(|| site.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_follows_the_level_unless_the_shield_set_it_apart() {
        let mut adblock = BrowserAdblock::default();
        assert!(adblock.blocks_on("example.com"));
        let site = |site: &str, on| BrowserAdblockChange::Site {
            site: site.into(),
            on,
        };
        adblock.apply(&site("example.com", false)).unwrap();
        assert!(!adblock.blocks_on("example.com"));
        assert_eq!(adblock.sites.get("example.com"), Some(&false));
        // Back on matches the level, so it stops being an exception.
        adblock.apply(&site("example.com", true)).unwrap();
        assert!(adblock.sites.is_empty());
        adblock
            .apply(&BrowserAdblockChange::Level {
                level: BrowserBlocking::Off,
            })
            .unwrap();
        assert!(!adblock.blocks_on("example.com"));
        adblock.apply(&site("example.com", true)).unwrap();
        assert_eq!(adblock.sites.get("example.com"), Some(&true));
        assert_eq!(adblock.on_level(), BrowserBlocking::Standard);
        assert!(adblock.apply(&site("www.example.com", true)).is_err());
        adblock
            .apply(&BrowserAdblockChange::ForgetSite {
                site: "example.com".into(),
            })
            .unwrap();
        assert!(adblock.sites.is_empty());
    }

    #[test]
    fn lists_are_added_by_address_and_built_ins_stay() {
        let mut adblock = BrowserAdblock::default();
        assert_eq!(adblock.lists_on(), 3);
        assert_eq!(
            filter_list_error("pro.txt", &adblock.lists),
            Some(FILTER_LIST_ADDRESS_ERROR)
        );
        assert_eq!(
            filter_list_error("ftp://example.com/a.txt", &adblock.lists),
            Some(FILTER_LIST_ADDRESS_ERROR)
        );
        assert_eq!(
            filter_list_error("https://localhost/a.txt", &adblock.lists),
            Some(FILTER_LIST_ADDRESS_ERROR)
        );
        assert_eq!(
            filter_list_error(
                " https://easylist.to/easylist/easylist.txt ",
                &adblock.lists
            ),
            Some(FILTER_LIST_DUPLICATE_ERROR)
        );
        let url = "https://raw.githubusercontent.com/hagezi/dns-blocklists/main/adblock/pro.txt";
        adblock
            .apply(&BrowserAdblockChange::AddList { url: url.into() })
            .unwrap();
        let added = adblock.lists.last().unwrap().clone();
        assert_eq!((added.name.as_str(), added.on), ("pro", true));
        assert_eq!(
            filter_list("https://Example.COM").unwrap().name,
            "example.com"
        );
        assert_eq!(
            filter_list("https://example.com/lists/annoy.LIST")
                .unwrap()
                .name,
            "annoy"
        );
        assert!(adblock
            .apply(&BrowserAdblockChange::AddList { url: url.into() })
            .is_err());
        assert!(adblock
            .apply(&BrowserAdblockChange::RemoveList {
                id: "easylist".into()
            })
            .is_err());
        adblock
            .apply(&BrowserAdblockChange::List {
                id: "easylist".into(),
                on: false,
            })
            .unwrap();
        assert_eq!(adblock.lists_on(), 3);
        adblock
            .apply(&BrowserAdblockChange::RemoveList { id: added.id })
            .unwrap();
        assert_eq!(adblock.lists_on(), 2);
        assert!(adblock.is_valid());
    }

    #[test]
    fn rules_drop_comments_and_are_bounded() {
        let mut adblock = BrowserAdblock::default();
        let rules =
            "! The docs site breaks\n@@||docs.example.com^$script\n\n  example.com##.popup  ";
        adblock
            .apply(&BrowserAdblockChange::Rules {
                rules: rules.into(),
            })
            .unwrap();
        assert_eq!(
            adblock.engine_rules(),
            ["@@||docs.example.com^$script", "example.com##.popup"]
        );
        let too_many = "||a.example^\n".repeat(MAX_ADBLOCK_RULES + 1);
        assert!(adblock
            .apply(&BrowserAdblockChange::Rules { rules: too_many })
            .is_err());
        assert_eq!(BrowserBlocking::Strict.engine_level(), "aggressive");
    }

    #[test]
    fn sites_are_plain_hosts() {
        assert_eq!(
            adblock_site("https://www.GitHub.com/login").as_deref(),
            Some("github.com")
        );
        assert_eq!(adblock_site("github.com").as_deref(), Some("github.com"));
        assert_eq!(
            adblock_site("http://localhost:5173/").as_deref(),
            Some("localhost")
        );
        assert_eq!(adblock_site("about:blank"), None);
        assert_eq!(adblock_site("file:///etc/passwd"), None);
        assert_eq!(adblock_site(""), None);
    }
}
