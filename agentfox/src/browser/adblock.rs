//! Daemon-side compilation, integrity metadata, account state, and BiDi adapter.
//! No request is intercepted here; the browser owns all filtering decisions.

use super::*;
use ::adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::time::SystemTime;

#[path = "../../engine/adblock/src/frame.rs"]
mod frame;
use frame::{version as engine_version, Frame, MAX_ENGINE};
const MAX_LIST: usize = 8 * 1024 * 1024;
const MAX_RULES_BYTES: usize = 64 * 1024;
const ACCOUNT_FILE: &str = "agentfox-adblock.json";
const STANDARD: &[(&str, &str)] = &[
    ("EasyList", "https://easylist.to/easylist/easylist.txt"),
    (
        "EasyPrivacy",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
];
const AGGRESSIVE: &[(&str, &str)] = &[
    (
        "uBlock filters",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt",
    ),
    (
        "uBlock privacy",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt",
    ),
];
const ANNOYANCES: &[(&str, &str)] = &[
    (
        "Fanboy Annoyance",
        "https://easylist.to/easylist/fanboy-annoyance.txt",
    ),
    (
        "EasyList Cookie",
        "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt",
    ),
];
static CACHE_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Level {
    #[default]
    Off,
    Standard,
    Aggressive,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct AccountShields {
    pub(super) level: Level,
    rules: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CacheMeta {
    format: String,
    sha256: String,
    bytes: usize,
    updated_at: u64,
    tier: Tier,
    missing: Vec<String>,
    /// Which list set the frame holds: empty for the built-in tiers, else a digest of
    /// the chosen lists, so a changed choice recompiles.
    #[serde(default)]
    lists: String,
}

/// One filter list an embedder chose. With a chosen set, every level uses these
/// lists; the level still decides how strictly the browser applies them.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FilterSource {
    pub name: String,
    pub url: String,
    /// Counted as trackers rather than ads.
    #[serde(default)]
    pub tracker: bool,
}

/// The most lists an embedder may choose.
pub const MAX_FILTER_SOURCES: usize = 32;

struct Entry {
    file: String,
    name: String,
    url: String,
    tracker: bool,
}

#[derive(Clone)]
pub(super) struct Cache {
    dir: PathBuf,
    /// None uses the built-in lists of each tier.
    chosen: Arc<StdMutex<Option<Arc<Vec<FilterSource>>>>>,
    /// Tiers this cache has sent to a browser, so a changed list set reloads them.
    sent: Arc<StdMutex<std::collections::BTreeSet<u8>>>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(try_from = "u8", into = "u8")]
enum Tier {
    Standard = 1,
    Aggressive = 2,
    StandardAnnoyances = 3,
    AggressiveAnnoyances = 4,
}

impl TryFrom<u8> for Tier {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Standard),
            2 => Ok(Self::Aggressive),
            3 => Ok(Self::StandardAnnoyances),
            4 => Ok(Self::AggressiveAnnoyances),
            _ => Err("unknown filter tier"),
        }
    }
}

impl From<Tier> for u8 {
    fn from(tier: Tier) -> Self {
        tier as Self
    }
}

impl Tier {
    const ALL: [Self; 4] = [
        Self::Standard,
        Self::Aggressive,
        Self::StandardAnnoyances,
        Self::AggressiveAnnoyances,
    ];

    fn includes(self, index: usize) -> bool {
        match index {
            0 | 1 => true,
            2 | 3 => matches!(self, Self::Aggressive | Self::AggressiveAnnoyances),
            _ => matches!(self, Self::StandardAnnoyances | Self::AggressiveAnnoyances),
        }
    }

    fn path(self, dir: &Path, suffix: &str) -> PathBuf {
        dir.join(format!("engine-{}.{suffix}", u8::from(self)))
    }
}

impl Cache {
    pub(super) fn for_profiles(profiles: &Path) -> Self {
        Self::at(profiles.with_file_name("adblock"))
    }

    pub(super) fn at(dir: PathBuf) -> Self {
        Self {
            dir,
            chosen: Arc::default(),
            sent: Arc::default(),
        }
    }

    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Chooses the lists every tier compiles. Returns whether the set changed.
    pub(super) fn choose(&self, lists: Vec<FilterSource>) -> Result<bool, DaemonError> {
        if lists.len() > MAX_FILTER_SOURCES
            || lists.iter().any(|list| {
                list.name.is_empty()
                    || list.name.len() > 128
                    || list.url.len() > 2048
                    || !(list.url.starts_with("https://") || list.url.starts_with("http://"))
            })
        {
            return Err(bad_request("invalid filter list choice"));
        }
        let mut chosen = self
            .chosen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if chosen.as_deref() == Some(&lists) {
            return Ok(false);
        }
        *chosen = Some(Arc::new(lists));
        Ok(true)
    }

    fn entries(&self, tier: Tier) -> (Vec<Entry>, String) {
        let chosen = self
            .chosen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        entries_for(chosen.as_deref().map(Vec::as_slice), tier)
    }

    /// Recompiles every tier already sent to the browser with the chosen lists.
    /// Returns the names of lists that could not be downloaded.
    pub(super) async fn reload(&self, conn: &BidiConnection) -> Vec<String> {
        let tiers: Vec<u8> = self
            .sent
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .iter()
            .copied()
            .collect();
        let mut unavailable = Vec::new();
        for tier in tiers
            .into_iter()
            .filter_map(|tier| Tier::try_from(tier).ok())
        {
            match self.load(conn, tier, false).await {
                Ok(value) => {
                    for name in value["cache"]["missing"].as_array().into_iter().flatten() {
                        if let Some(name) = name.as_str() {
                            unavailable.push(name.to_owned());
                        }
                    }
                }
                Err(error) => {
                    eprintln!("AgentFox Shields: {error}");
                    let (entries, _) = self.entries(tier);
                    unavailable.extend(entries.into_iter().map(|entry| entry.name));
                }
            }
        }
        unavailable.sort();
        unavailable.dedup();
        unavailable
    }

    async fn load(
        &self,
        conn: &BidiConnection,
        tier: Tier,
        refresh: bool,
    ) -> Result<Value, DaemonError> {
        let _lock = CACHE_LOCK.lock().await;
        let runtime = conn
            .call("agentfox:adblock.engineFormat", json!({}))
            .await
            .map_err(browser_error)?;
        if runtime["format"] != engine_version() {
            return Err(internal(format!(
                "Shields engine/cache format mismatch; expected {} (rebuild browser and daemon together)",
                engine_version()
            )));
        }
        let dir = self.dir.clone();
        let (entries, key) = self.entries(tier);
        let (meta, cached) = tokio::task::spawn_blocking(move || {
            let cached = if refresh {
                None
            } else {
                verify_cache(&dir, tier, &key)
                    .ok()
                    .filter(|meta| meta.missing.is_empty())
            };
            if let Some(meta) = cached {
                return Ok((meta, true));
            }
            compile_cache(&dir, tier, refresh, &entries, &key).map(|meta| (meta, false))
        })
        .await
        .map_err(|error| internal(format!("filter list task: {error}")))?
        .map_err(internal)?;

        match self.send_engine(conn, &meta, refresh).await {
            Ok(()) => Ok(json!({"loaded":true,"cache":meta})),
            Err(error) if cached && error.message.contains("Incompatible serialized engine") => {
                // Integrity-valid but unusable: discard this tier and try once.
                let dir = self.dir.clone();
                let (entries, key) = self.entries(tier);
                let meta = tokio::task::spawn_blocking(move || {
                    for suffix in ["bin", "json"] {
                        fs::remove_file(tier.path(&dir, suffix)).map_err(|e| e.to_string())?;
                    }
                    compile_cache(&dir, tier, false, &entries, &key)
                })
                .await
                .map_err(|error| internal(format!("filter list task: {error}")))?
                .map_err(internal)?;
                self.send_engine(conn, &meta, false).await?;
                Ok(json!({"loaded":true,"cache":meta,"recompiled":true}))
            }
            Err(error) => Err(error),
        }
    }

    async fn send_engine(
        &self,
        conn: &BidiConnection,
        meta: &CacheMeta,
        refresh: bool,
    ) -> Result<(), DaemonError> {
        let path = fs::canonicalize(meta.tier.path(&self.dir, "bin"))
            .map_err(|error| internal(format!("resolve serialized adblock engine: {error}")))?;
        let method = if refresh {
            "agentfox:adblock.updateLists"
        } else {
            "agentfox:adblock.loadEngine"
        };
        conn.call(method, json!({"path":path,"sha256":meta.sha256,"tier":meta.tier,"partial":!meta.missing.is_empty()}))
            .await.map_err(browser_error)?;
        self.sent
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(u8::from(meta.tier));
        Ok(())
    }

    pub(super) async fn initialize(
        conn: &BidiConnection,
        account: &AccountShields,
        session: Option<Level>,
    ) -> Result<(), DaemonError> {
        // Never delay session open for remote lists. watchListRequests subsequently
        // asks the daemon to load a cached tier or acquire it in the background.
        if !account.rules.is_empty() {
            conn.call(
                "agentfox:adblock.addCustomRules",
                json!({"rules":account.rules,"replace":true}),
            )
            .await
            .map_err(browser_error)?;
        }
        if session.is_some() || !matches!(account.level, Level::Off) {
            conn.call(
                "agentfox:adblock.setPolicy",
                json!({"scope":"session","accountLevel":account.level,"level":session}),
            )
            .await
            .map_err(browser_error)?;
        }
        Ok(())
    }

    pub(super) async fn handle_list_request(&self, conn: &BidiConnection, requested: &Value) {
        let Some(tier) = requested
            .as_u64()
            .and_then(|value| u8::try_from(value).ok())
            .and_then(|value| Tier::try_from(value).ok())
        else {
            return;
        };
        if let Err(error) = self.load(conn, tier, false).await {
            eprintln!("AgentFox Shields: {error}");
            let _ = conn
                .call("agentfox:adblock.listsUnavailable", json!({"tier":tier}))
                .await;
        }
    }
}

impl AccountShields {
    pub(super) fn read(profile: &Path) -> Result<Self, DaemonError> {
        match read_private(&profile.join(ACCOUNT_FILE), MAX_RULES_BYTES * 6 + 16 * 1024) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| internal("invalid account Shields settings")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(internal(format!("read account Shields settings: {error}"))),
        }
    }

    pub(super) fn write(&self, profile: &Path) -> Result<(), DaemonError> {
        let bytes = serde_json::to_vec(self).map_err(|error| internal(error.to_string()))?;
        atomic_write(&profile.join(ACCOUNT_FILE), &bytes)
            .map_err(|error| internal(format!("write account Shields settings: {error}")))
    }
}

fn read_private(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = crate::sys::open_no_follow(fs::OpenOptions::new().read(true), path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || !crate::sys::file_owned_by_me(&file)?
        || crate::sys::mode(&meta).is_some_and(|mode| mode != 0o600)
        || meta.len() > limit as u64
    {
        return Err(io::Error::other(
            "expected a bounded, user-owned mode-0600 file",
        ));
    }
    read_bounded(file, limit)
}

fn read_bounded(reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take((limit + 1) as u64).read_to_end(&mut buf)?;
    if buf.len() > limit {
        return Err(io::Error::other("size limit exceeded"));
    }
    Ok(buf)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = path.with_extension(format!("tmp-{}-{stamp}", std::process::id()));
    let mut file =
        crate::sys::open_no_follow(fs::OpenOptions::new().write(true).create_new(true), &tmp)?;
    let result = (|| -> io::Result<()> {
        crate::sys::set_file_private(&file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("missing parent"))?;
        // Windows opens no folder as a file; its rename is already durable.
        if cfg!(unix) {
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn verify_cache(dir: &Path, tier: Tier, lists: &str) -> Result<CacheMeta, String> {
    prepare_private_directory(dir)?;
    let bytes = read_private(&tier.path(dir, "json"), 4096).map_err(|error| error.to_string())?;
    let meta: CacheMeta = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let bytes =
        read_private(&tier.path(dir, "bin"), MAX_ENGINE).map_err(|error| error.to_string())?;
    if meta.format != engine_version()
        || meta.lists != lists
        || u8::from(meta.tier) != u8::from(tier)
        || meta.bytes != bytes.len()
        || meta.sha256 != format!("{:x}", Sha256::digest(&bytes))
        || !Frame::read(&bytes).is_some_and(|frame| frame.tier == u8::from(tier))
    {
        return Err("serialized engine cache integrity check failed".into());
    }
    Ok(meta)
}

fn sources() -> impl Iterator<Item = (&'static str, &'static str)> {
    STANDARD.iter().chain(AGGRESSIVE).chain(ANNOYANCES).copied()
}

/// What a tier compiles, and the key its cache is checked against. Built-in tiers keep
/// their own source files; a chosen list's file is named after a digest of its address.
fn entries_for(chosen: Option<&[FilterSource]>, tier: Tier) -> (Vec<Entry>, String) {
    match chosen {
        None => (
            sources()
                .enumerate()
                .filter(|(index, _)| tier.includes(*index))
                .map(|(index, (name, url))| Entry {
                    file: format!("source-{index}.txt"),
                    name: name.into(),
                    url: url.into(),
                    tracker: matches!(index, 1 | 3),
                })
                .collect(),
            String::new(),
        ),
        Some(lists) => {
            let mut set = Sha256::new();
            let entries = lists
                .iter()
                .map(|list| {
                    set.update(format!(
                        "{}	{}	{}
",
                        list.name, list.url, list.tracker
                    ));
                    let digest = format!("{:x}", Sha256::digest(list.url.as_bytes()));
                    Entry {
                        file: format!("list-{}.txt", &digest[..24]),
                        name: list.name.clone(),
                        url: list.url.clone(),
                        tracker: list.tracker,
                    }
                })
                .collect();
            (entries, format!("{:x}", set.finalize())[..32].to_owned())
        }
    }
}

fn validated_list(reader: impl Read) -> Result<String, String> {
    let bytes = read_bounded(reader, MAX_LIST).map_err(|error| error.to_string())?;
    let contents = String::from_utf8(bytes).map_err(|_| "filter list is not UTF-8".to_string())?;
    if !contents
        .lines()
        .take(16)
        .any(|line| line.starts_with('!') || line.starts_with("[Adblock"))
    {
        return Err("not a recognized filter list".into());
    }
    Ok(contents)
}

fn compile_cache(
    dir: &Path,
    tier: Tier,
    refresh: bool,
    entries: &[Entry],
    key: &str,
) -> Result<CacheMeta, String> {
    prepare_private_directory(dir)?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(18))
        .user_agent("AgentFox/filter-lists")
        .build()
        .map_err(|error| error.to_string())?;
    let mut available = Vec::new();
    let mut missing = Vec::new();
    // Fetch separately and retain validated siblings even if one provider fails.
    for Entry {
        file,
        name,
        url,
        tracker,
    } in entries
    {
        let path = dir.join(file);
        let old = read_private(&path, MAX_LIST)
            .ok()
            .and_then(|bytes| validated_list(&bytes[..]).ok());
        let contents = if !refresh && old.is_some() {
            old
        } else {
            let downloaded = client
                .get(url)
                .send()
                .and_then(reqwest::blocking::Response::error_for_status)
                .map_err(|error| error.to_string())
                .and_then(validated_list);
            match downloaded {
                Ok(contents) => {
                    atomic_write(&path, contents.as_bytes()).map_err(|error| error.to_string())?;
                    Some(contents)
                }
                Err(error) => {
                    eprintln!("AgentFox Shields: download {name}: {error}");
                    missing.push(name.to_string());
                    old
                }
            }
        };
        if let Some(contents) = contents {
            available.push((*tracker, contents));
        }
    }
    // A chosen set may be empty: then only the owner's own rules block.
    if available.is_empty() && !entries.is_empty() {
        return Err("no adblock filter list could be loaded".into());
    }
    let bytes = compile_frame(tier, &available)?;
    let meta = CacheMeta {
        format: engine_version().into(),
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes: bytes.len(),
        updated_at: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        tier,
        missing,
        lists: key.to_owned(),
    };
    atomic_write(&tier.path(dir, "bin"), &bytes).map_err(|error| error.to_string())?;
    atomic_write(
        &tier.path(dir, "json"),
        &serde_json::to_vec(&meta).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(meta)
}

fn compile_frame(tier: Tier, lists: &[(bool, String)]) -> Result<Vec<u8>, String> {
    let mut matcher = FilterSet::new(false);
    let mut tracker = FilterSet::new(false);
    for (is_tracker, list) in lists {
        matcher.add_filter_list(list, ParseOptions::default());
        if *is_tracker {
            tracker.add_filter_list(
                list,
                ParseOptions {
                    rule_types: RuleTypes::NetworkOnly,
                    ..ParseOptions::default()
                },
            );
        }
    }
    let matcher = ::adblock::Engine::from_filter_set(matcher, true).serialize();
    let trackers = ::adblock::Engine::from_filter_set(tracker, true).serialize();
    Frame {
        tier: tier.into(),
        matcher: &matcher,
        trackers: &trackers,
    }
    .write()
    .ok_or_else(|| "compiled engine exceeded the 64 MiB bound".into())
}

fn parse_level(value: &Value) -> Result<Level, DaemonError> {
    serde_json::from_value(value.clone())
        .map_err(|_| bad_request("Shields level must be off, standard, or aggressive"))
}

fn validation(options: &Value) -> Result<&str, DaemonError> {
    let action = options["op"].as_str().unwrap_or("status");
    let allowed = match action {
        "status" | "lists" | "update" | "rules" | "clear-rules" => &[][..],
        "set" => &[
            "scope",
            "level",
            "site",
            "cosmetic",
            "scriptlets",
            "annoyances",
        ],
        "blocked" => &["cursor", "limit"],
        "add-rules" => &["rules"],
        _ => return Err(bad_request("unknown adblock operation")),
    };
    if options.as_object().is_some_and(|object| {
        object
            .keys()
            .any(|key| key != "op" && !allowed.contains(&key.as_str()))
    }) {
        return Err(bad_request("unexpected field for this adblock operation"));
    }
    Ok(action)
}

impl BrowserSession {
    pub(super) async fn adblock(
        &self,
        context: &str,
        options: &Value,
    ) -> Result<Value, DaemonError> {
        let action = validation(options)?;
        let conn = &self.debug_connection;
        let policy = match action {
            "lists" => {
                let dir = self.adblock_cache.dir().to_path_buf();
                let keyed: Vec<_> = Tier::ALL.into_iter().map(|tier| (tier, self.adblock_cache.entries(tier).1)).collect();
                let cache = {
                    let _lock = CACHE_LOCK.lock().await;
                    tokio::task::spawn_blocking(move || keyed.into_iter()
                        .filter_map(|(tier, key)| verify_cache(&dir, tier, &key).ok()).collect::<Vec<_>>())
                        .await.map_err(|error| internal(error.to_string()))?
                };
                let lists: Vec<_> = Tier::ALL.into_iter().flat_map(|tier| self.adblock_cache.entries(tier).0)
                    .map(|entry| (entry.name, entry.url)).collect::<std::collections::BTreeMap<_, _>>()
                    .into_iter().map(|(name, url)| json!({"name":name,"url":url})).collect();
                return Ok(json!({"success":true,"lists":lists,"cache":cache,"downloadRoute":"daemon-direct"}));
            }
            "update" => {
                let policy = conn.call("agentfox:adblock.getPolicy", json!({"context":context})).await.map_err(browser_error)?;
                let tier = match (policy["level"].as_str(), policy["annoyances"].as_bool()) {
                    (Some("aggressive"), Some(false)) => Tier::Aggressive,
                    (Some("aggressive"), _) => Tier::AggressiveAnnoyances,
                    (Some("standard"), Some(true)) => Tier::StandardAnnoyances,
                    _ => Tier::Standard,
                };
                self.adblock_cache.load(conn, tier, true).await?
            },
            "status" => conn.call("agentfox:adblock.status", json!({"context":context})).await.map_err(browser_error)?,
            "blocked" => conn.call("agentfox:adblock.blockedRequests", json!({
                "context":context, "cursor":crate::capabilities::json_u64(&options["cursor"]).unwrap_or(0),
                "limit":crate::capabilities::json_u64(&options["limit"]).unwrap_or(64)
            })).await.map_err(browser_error)?,
            "rules" => conn.call("agentfox:adblock.getCustomRules", json!({})).await.map_err(browser_error)?,
            "add-rules" | "clear-rules" => self.update_rules(action, options).await?,
            "set" => self.set_shields(context, options).await?,
            _ => unreachable!("validated action"),
        };
        let mut value = policy;
        value["success"] = json!(true);
        Ok(value)
    }

    async fn update_rules(&self, action: &str, options: &Value) -> Result<Value, DaemonError> {
        let conn = &self.debug_connection;
        let old = conn
            .call("agentfox:adblock.getCustomRules", json!({}))
            .await
            .map_err(browser_error)?;
        let result = if action == "clear-rules" {
            conn.call("agentfox:adblock.clearCustomRules", json!({}))
                .await
        } else {
            let rules = options["rules"]
                .as_array()
                .filter(|rules| !rules.is_empty())
                .ok_or_else(|| bad_request("adblock add-rules requires rules"))?;
            conn.call("agentfox:adblock.addCustomRules", json!({"rules":rules}))
                .await
        }
        .map_err(browser_error)?;
        if self.account.is_some() {
            let persist = async {
                let new = conn
                    .call("agentfox:adblock.getCustomRules", json!({}))
                    .await
                    .map_err(browser_error)?;
                let mut settings = AccountShields::read(&self.profile)?;
                settings.rules = serde_json::from_value(new["rules"].clone())
                    .map_err(|_| internal("browser returned invalid Shields rules"))?;
                settings.write(&self.profile)
            }
            .await;
            if let Err(error) = persist {
                let _ = conn
                    .call(
                        "agentfox:adblock.addCustomRules",
                        json!({"rules":old["rules"],"replace":true}),
                    )
                    .await;
                return Err(error);
            }
        }
        Ok(result)
    }

    async fn set_shields(&self, context: &str, options: &Value) -> Result<Value, DaemonError> {
        let conn = &self.debug_connection;
        let scope = options["scope"].as_str().unwrap_or("session");
        let level = options.get("level");
        let mut params = json!({"context":context,"scope":scope});
        let mut account_change = None;
        if options.get("site").is_some() && scope != "site" {
            return Err(bad_request("site is only valid with scope=site"));
        }
        if let Some(site) = options.get("site") {
            params["site"] = site.clone();
        }
        if scope == "account" {
            if self.account.is_none() {
                return Err(bad_request(
                    "account Shields settings require a named account",
                ));
            }
            let default =
                parse_level(level.ok_or_else(|| bad_request("account scope needs a level"))?)?;
            params["scope"] = json!("session");
            params["accountLevel"] = json!(default);
            account_change = Some(default);
        } else if let Some(level) = level {
            params["level"] = if level == "inherit" {
                Value::Null
            } else {
                json!(parse_level(level)?)
            };
        }
        if let Some(annoyances) = options.get("annoyances") {
            params["annoyances"] = annoyances.clone();
        }
        let cosmetic = options.get("cosmetic");
        let scriptlets = options.get("scriptlets");
        if level.is_none()
            && cosmetic.is_none()
            && scriptlets.is_none()
            && options.get("annoyances").is_none()
        {
            return Err(bad_request("specify a Shields level or option to change"));
        }
        if level.is_some() || options.get("annoyances").is_some() {
            conn.call("agentfox:adblock.setPolicy", params)
                .await
                .map_err(browser_error)?;
        }
        if let Some(default) = account_change {
            let mut settings = AccountShields::read(&self.profile)?;
            let account_level = settings.level;
            settings.level = default;
            if let Err(error) = settings.write(&self.profile) {
                let _ = conn
                    .call(
                        "agentfox:adblock.setPolicy",
                        json!({"scope":"session","accountLevel":account_level}),
                    )
                    .await;
                return Err(error);
            }
        }
        for (method, flag) in [
            ("agentfox:adblock.setCosmetic", cosmetic),
            ("agentfox:adblock.setScriptlets", scriptlets),
        ] {
            if let Some(flag) = flag {
                conn.call(method, json!({"enabled":flag}))
                    .await
                    .map_err(browser_error)?;
            }
        }
        conn.call("agentfox:adblock.status", json!({"context":context}))
            .await
            .map_err(browser_error)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn test_frame() -> Vec<u8> {
        compile_frame(
            Tier::Standard,
            &[
                (false, "||ads.example^".into()),
                (true, "||tracker.example^".into()),
            ],
        )
        .unwrap()
    }

    #[test]
    fn compiler_frame_matches_engine_wire_format() {
        let bytes = test_frame();
        let frame = Frame::read(&bytes).unwrap();
        assert_eq!(frame.tier, 1);
        let mut tracker = ::adblock::Engine::default();
        tracker.deserialize(frame.trackers).unwrap();
        let request = ::adblock::request::Request::new(
            "https://tracker.example/path",
            "https://page.example",
            "script",
        )
        .unwrap();
        assert!(tracker.check_network_request(&request).matched);
        assert!(Frame::read(&bytes[..bytes.len() - 1]).is_none());
    }

    #[test]
    fn parses_frame_authored_by_engine_core() {
        let Some(path) = std::env::var_os("AFAB_TEST_FRAME") else {
            return;
        };
        let bytes =
            fs::read(path).expect("the agentfox-adblock tests should write a tier fixture first");
        let frame = Frame::read(&bytes).expect("daemon should accept the core-authored frame");
        assert_eq!(frame.tier, 1);
        let mut engine = ::adblock::Engine::default();
        engine.deserialize(frame.matcher).unwrap();
        let request = ::adblock::request::Request::new(
            "https://tracker.example/path",
            "https://page.example",
            "script",
        )
        .unwrap();
        assert!(engine.check_network_request(&request).matched);
    }

    #[test]
    fn download_limits_and_sources_are_tier_specific() {
        assert!(read_bounded(&[0, 1, 2][..], 2).is_err());
        assert!(validated_list(io::repeat(b'!').take((MAX_LIST + 1) as u64)).is_err());
        assert!(validated_list(&b"<!doctype html>"[..]).is_err());
        assert!(validated_list(&b"! list\n||ads.example^"[..]).is_ok());
        assert_eq!(
            (0..6)
                .filter(|i| Tier::Standard.includes(*i))
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(
            (0..6)
                .filter(|i| Tier::AggressiveAnnoyances.includes(*i))
                .count(),
            6
        );
    }

    #[test]
    fn verify_cache_rejects_hash_mode_and_symlink_tampering() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = Temp(
            std::env::temp_dir().join(format!("agentfox-adblock-{}-{stamp}", std::process::id())),
        );
        prepare_private_directory(&dir.0).unwrap();
        let tier = Tier::Standard;
        let engine = tier.path(&dir.0, "bin");
        let metadata = tier.path(&dir.0, "json");
        let frame = test_frame();
        atomic_write(&engine, &frame).unwrap();
        let meta = CacheMeta {
            format: engine_version().into(),
            sha256: format!("{:x}", Sha256::digest(&frame)),
            bytes: frame.len(),
            updated_at: 0,
            tier,
            missing: Vec::new(),
            lists: String::new(),
        };
        atomic_write(&metadata, &serde_json::to_vec(&meta).unwrap()).unwrap();
        assert!(verify_cache(&dir.0, tier, "").is_ok());
        // A cache of another list set is recompiled.
        assert!(verify_cache(&dir.0, tier, "chosen").is_err());
        let mut changed = frame.clone();
        *changed.last_mut().unwrap() ^= 1;
        atomic_write(&engine, &changed).unwrap();
        assert!(verify_cache(&dir.0, tier, "").is_err());
        atomic_write(&engine, &frame).unwrap();
        fs::set_permissions(&engine, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(verify_cache(&dir.0, tier, "").is_err());
        let target = dir.0.join("target");
        atomic_write(&target, &frame).unwrap();
        fs::remove_file(&engine).unwrap();
        std::os::unix::fs::symlink(&target, &engine).unwrap();
        assert!(verify_cache(&dir.0, tier, "").is_err());
        atomic_write(&engine, &frame).unwrap();
        assert!(verify_cache(&dir.0, tier, "").is_ok());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    }

    #[test]
    fn chosen_lists_replace_every_tier_and_key_the_cache() {
        let (built_in, key) = entries_for(None, Tier::Standard);
        assert_eq!(key, "");
        assert_eq!(
            built_in
                .iter()
                .map(|entry| entry.file.as_str())
                .collect::<Vec<_>>(),
            ["source-0.txt", "source-1.txt"]
        );
        assert!(built_in[1].tracker && !built_in[0].tracker);
        let lists = vec![
            FilterSource {
                name: "EasyList".into(),
                url: "https://easylist.to/easylist/easylist.txt".into(),
                tracker: false,
            },
            FilterSource {
                name: "EasyPrivacy".into(),
                url: "https://easylist.to/easylist/easyprivacy.txt".into(),
                tracker: true,
            },
        ];
        let (chosen, key) = entries_for(Some(&lists), Tier::Aggressive);
        assert_eq!(chosen.len(), 2);
        assert_eq!(key.len(), 32);
        assert!(chosen[0].file.starts_with("list-") && chosen[0].file != chosen[1].file);
        assert!(chosen[1].tracker);
        let (_, same) = entries_for(Some(&lists), Tier::Standard);
        assert_eq!(key, same);
        let (_, fewer) = entries_for(Some(&lists[..1]), Tier::Standard);
        assert_ne!(key, fewer);
        let cache = Cache::at(PathBuf::from("/nonexistent"));
        assert!(cache.choose(lists.clone()).unwrap());
        assert!(!cache.choose(lists).unwrap());
        assert!(cache
            .choose(vec![FilterSource {
                name: "x".into(),
                url: "file:///etc/passwd".into(),
                tracker: false
            }])
            .is_err());
        // Caches written before list choice still read as the built-in set.
        let old = r#"{"format":"x","sha256":"y","bytes":1,"updated_at":0,"tier":1,"missing":[]}"#;
        assert_eq!(serde_json::from_str::<CacheMeta>(old).unwrap().lists, "");
    }

    #[test]
    fn operation_rejects_irrelevant_options() {
        assert!(validation(&json!({"op":"blocked","site":"example.test"})).is_err());
        assert_eq!(
            validation(&json!({"op":"blocked","limit":4})).unwrap(),
            "blocked"
        );
    }
}
