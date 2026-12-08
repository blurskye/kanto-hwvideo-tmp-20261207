//! Browser session vocabulary shared by the runtime, API and clients. A session is
//! one managed browser per owner and profile. Views and stream events carry only
//! bounded data: no process handles or protocol objects. Only owner settings show profile paths.
use serde::{Deserialize, Serialize};
use std::fmt;

mod adblock;
pub use adblock::*;

/// The login-free profile an agent starts with. Other profiles are explicit.
pub const DEFAULT_PROFILE: &str = "sandbox";
pub const MAX_PROFILE_NAME: usize = 32;
pub const BROWSER_PROFILE_ADMISSION: std::time::Duration = std::time::Duration::from_secs(50);
/// Leave room for SQLite's 30-second busy timeout at commit and for the reply.
pub const BROWSER_PROFILE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(90);
pub const MAX_URL: usize = 2048;
pub const MAX_SELECTOR: usize = 512;
pub const MAX_TEXT: usize = 4096;
pub const MAX_KEY: usize = 64;
/// Tabs one session may hold, including tabs opened by the page itself.
pub const MAX_TABS: usize = 8;
/// Largest accepted pointer or scroll offset, in viewport pixels.
pub const MAX_COORDINATE: f64 = 10_000.0;
pub const MAX_SCROLL: i64 = 10_000;
/// One wheel line in CSS pixels: a notch of three lines is the engine's one wheel step.
pub const WHEEL_LINE_PIXELS: f64 = 19.0;
pub const MIN_VIEWPORT_WIDTH: u32 = 320;
pub const MIN_VIEWPORT_HEIGHT: u32 = 240;
pub const MAX_VIEWPORT_WIDTH: u32 = 2560;
pub const MAX_VIEWPORT_HEIGHT: u32 = 1600;
/// Maximum dimension in actual frame pixels, including device scaling.
pub const MAX_FRAME_DIMENSION: u32 = 4096;
/// Base64 bytes of one JPEG frame on the wire. Larger frames are reported as a gap.
pub const MAX_FRAME_DATA: usize = 2 * 1024 * 1024;
/// Largest base64 part of the live picture; a sharp 4K key picture fits.
pub const MAX_VIDEO_DATA: usize = 3 * 1024 * 1024;
/// Largest base64 layer message of the live page: the engine sends tiles in bands
/// of at most 1 MiB of pixels, compressed.
pub const MAX_LAYER_DATA: usize = 2 * 1024 * 1024;
/// Largest base64 piece of live sound.
pub const MAX_SOUND_DATA: usize = 64 * 1024;
/// Text returned from a snapshot to a caller, after truncation.
pub const MAX_SNAPSHOT_TEXT: usize = 32 * 1024;
/// Attachments one `choose_files` command may send to a file chooser.
pub const MAX_CHOSEN_FILES: usize = 16;
/// Longest attachment or chooser identifier in a browser command.
pub const MAX_REFERENCE: usize = 80;
/// Downloads an owner may hold unsaved (downloading or ready) for one profile.
pub const MAX_UNSAVED_DOWNLOADS: usize = 8;

/// Profile names are short lowercase words, so they are safe in paths and logs.
pub fn valid_profile(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROFILE_NAME
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBrowserProfile {
    pub id: String,
    pub name: String,
    pub agent_grant: BrowserGrant,
    /// Managed AgentFox profile folder on the selected machine, for display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserProfiles {
    pub revision: u64,
    pub profiles: Vec<SavedBrowserProfile>,
    pub default_profile: String,
    pub agent_profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeBrowserProfiles {
    pub expected_revision: u64,
    pub change: BrowserProfileChange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrowserProfileChange {
    Create { name: String },
    Rename { id: String, name: String },
    Delete { id: String },
    SetDefault { id: String },
    SetAgent { id: Option<String> },
}

/// A validated, trimmed display name, distinct from the profile's storage ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserProfileName<'a>(&'a str);

impl<'a> BrowserProfileName<'a> {
    pub fn parse(name: &'a str) -> BrowserResult<Self> {
        let name = name.trim();
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err(BrowserError::InvalidRequest);
        }
        Ok(Self(name))
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// Download ids are `dl_` and 32 lowercase hex digits, chosen by the runtime.
pub fn valid_download_id(id: &str) -> bool {
    id.len() == 35
        && id.starts_with("dl_")
        && id[3..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// How far an agent may use one profile. Observation and input are separate
/// grants, so reading a page never implies the agent may act on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserGrant {
    None,
    ReadOnly,
    Full,
}

impl BrowserGrant {
    pub fn allows_observation(self) -> bool {
        self != BrowserGrant::None
    }
    pub fn allows_input(self) -> bool {
        self == BrowserGrant::Full
    }
    pub fn as_str(self) -> &'static str {
        match self {
            BrowserGrant::None => "none",
            BrowserGrant::ReadOnly => "read_only",
            BrowserGrant::Full => "full",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(BrowserGrant::None),
            "read_only" => Some(BrowserGrant::ReadOnly),
            "full" => Some(BrowserGrant::Full),
            _ => None,
        }
    }
}

/// Who may send input right now. `Agent` is the default: the agent may act within
/// its grant. `Person` holds input exclusively until release or idle expiry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserInputOwner {
    Agent,
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserPhase {
    Running,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserTab {
    pub id: u32,
    pub url: String,
    pub title: String,
    pub active: bool,
    /// Session history for the active tab, when reported by the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_go_back: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_go_forward: Option<bool>,
    /// The tab that opened this popup, if any.
    #[serde(default)]
    pub opener: Option<u32>,
    /// The site icon as a small `data:image/` URL, once the helper has fetched it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// True while the tab's main frame is loading.
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub audible: bool,
    #[serde(default)]
    pub muted: bool,
}

/// A file chooser the page opened and no one has answered yet. `id` identifies it:
/// a choice names the id it was made for, so a newer chooser is never answered by mistake.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserFileChooser {
    pub id: String,
    pub tab: u32,
    pub multiple: bool,
}

/// Where a download stands. Saved downloads keep their attachment; the rest are unsaved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserDownloadState {
    Downloading,
    Ready,
    Failed,
    Saved,
}

impl BrowserDownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            BrowserDownloadState::Downloading => "downloading",
            BrowserDownloadState::Ready => "ready",
            BrowserDownloadState::Failed => "failed",
            BrowserDownloadState::Saved => "saved",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "downloading" => Some(BrowserDownloadState::Downloading),
            "ready" => Some(BrowserDownloadState::Ready),
            "failed" => Some(BrowserDownloadState::Failed),
            "saved" => Some(BrowserDownloadState::Saved),
            _ => None,
        }
    }
}

/// One file the browser downloaded for an owner's profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDownload {
    pub id: String,
    /// Profile to use when saving or discarding this download.
    pub profile: String,
    pub name: String,
    pub state: BrowserDownloadState,
    pub size: Option<u64>,
    /// Why a download failed. Never includes host paths.
    pub detail: Option<String>,
    /// Present exactly when the download is saved.
    pub attachment_id: Option<String>,
}

/// Server-issued identity of one person's input lease. Clients only echo it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInputLease(pub [u8; 16]);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSessionView {
    pub profile: String,
    /// Random per browser start. Tab ids restart with each start, so a client that kept
    /// tab ids from an older start knows they no longer name the same tabs.
    #[serde(default)]
    pub session: u64,
    /// Increases on every visible change, so a reply older than a stream event
    /// cannot overwrite a newer state.
    pub revision: u64,
    pub phase: BrowserPhase,
    /// Why an ended session stopped. Never includes profile paths or secrets.
    pub detail: Option<String>,
    pub agent_grant: BrowserGrant,
    pub input_owner: BrowserInputOwner,
    /// Present exactly while a person owns input. Release names this lease, so a late
    /// release cannot end a newer one.
    pub input_lease: Option<BrowserInputLease>,
    /// Whether the requesting client can use the published lease for input.
    #[serde(default)]
    pub holds_input: bool,
    /// A command from an agent is currently executing in this session.
    #[serde(default)]
    pub agent_busy: bool,
    /// The active tab has a takeover request and no person holds input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for_you: Option<BrowserTakeoverRequest>,
    /// The file chooser waiting for files, if the page opened one.
    pub file_chooser: Option<BrowserFileChooser>,
    pub url: String,
    pub title: String,
    pub tabs: Vec<BrowserTab>,
    /// Present only in the reply to NewTab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_tab: Option<u32>,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

/// Identifies the agent (or bot) waiting on the active tab without exposing its reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserTakeoverRequest {
    pub chat_id: i64,
    pub bot_id: Option<String>,
}

/// Identifies a tab within one browser session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserPage {
    pub session: u64,
    pub tab: u32,
}

/// How much the browser blocks on a page. Standard uses Brave's filter engine with
/// EasyList and EasyPrivacy; aggressive adds uBlock's lists. `Inherit` drops a tab's
/// or site's own level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserAdblockLevel {
    Off,
    Standard,
    Aggressive,
    Inherit,
}

/// Whether an ad blocking change is for one tab or for every page of its site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserAdblockScope {
    #[default]
    Tab,
    Site,
}

/// One user or agent action. Pointer coordinates and scroll offsets use the
/// viewport pixels of the live frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrowserCommand {
    Navigate {
        url: String,
        /// When omitted, navigate the active tab.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<BrowserPage>,
    },
    ReadSelection {
        session: u64,
        tab: u32,
    },
    TraverseHistory {
        session: u64,
        tab: u32,
        forward: bool,
    },
    Snapshot,
    Tabs,
    Screenshot,
    ClickAt {
        #[serde(deserialize_with = "crate::decimal::required")]
        x: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        y: f64,
    },
    ClickAtTab {
        session: u64,
        tab: u32,
        #[serde(deserialize_with = "crate::decimal::required")]
        x: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        y: f64,
    },
    Click {
        selector: String,
    },
    Fill {
        selector: String,
        text: String,
    },
    Type {
        text: String,
    },
    Press {
        key: String,
    },
    Wheel {
        dx: i64,
        dy: i64,
    },
    WheelOnTab {
        session: u64,
        tab: u32,
        dx: i64,
        dy: i64,
    },
    SelectTab {
        tab: u32,
    },
    NewTab {
        url: Option<String>,
    },
    CloseTab {
        tab: u32,
    },
    MuteTab {
        tab: u32,
        muted: bool,
    },
    /// Reads ad blocking on a tab (the active one when `tab` is omitted) or, with a
    /// `level`, changes it for that tab or its site.
    Adblock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<BrowserAdblockLevel>,
        #[serde(default)]
        scope: BrowserAdblockScope,
    },
    /// Whether the person's view of the page has the keyboard. Without it the page
    /// shows no caret, as a browser page does when its window loses focus.
    Focus {
        focused: bool,
    },
    /// Sizes the page to the viewer's picture area, so the page fills it.
    Resize {
        width: u32,
        height: u32,
        #[serde(deserialize_with = "crate::decimal::required")]
        device_scale_factor: f64,
    },
    /// Answers the open file chooser `chooser` with these attachments from
    /// `project_directory_id`. Each file is copied in; no host path is ever sent.
    ChooseFiles {
        project_directory_id: String,
        attachment_ids: Vec<String>,
        chooser: String,
    },
}

impl BrowserCommand {
    /// Input changes the page, its focus or the shared active tab. Observation never does.
    pub fn is_input(&self) -> bool {
        !matches!(
            self,
            BrowserCommand::Snapshot
                | BrowserCommand::Tabs
                | BrowserCommand::Screenshot
                | BrowserCommand::Adblock { level: None, .. }
        )
    }

    /// Bounds every field before any browser effect is attempted.
    pub fn validate(&self) -> BrowserResult<()> {
        let text_ok = |value: &str, max: usize| !value.is_empty() && value.len() <= max;
        let point_ok =
            |x, y| (0.0..=MAX_COORDINATE).contains(x) && (0.0..=MAX_COORDINATE).contains(y);
        let scroll_ok = |dx, dy| {
            (-MAX_SCROLL..=MAX_SCROLL).contains(dx) && (-MAX_SCROLL..=MAX_SCROLL).contains(dy)
        };
        let valid = match self {
            BrowserCommand::Navigate { url, target } => {
                text_ok(url, MAX_URL) && target.is_none_or(|page| page.tab >= 1)
            }
            BrowserCommand::TraverseHistory { tab, .. }
            | BrowserCommand::ReadSelection { tab, .. } => *tab >= 1,
            BrowserCommand::Snapshot
            | BrowserCommand::Tabs
            | BrowserCommand::Screenshot
            | BrowserCommand::Focus { .. } => true,
            BrowserCommand::ClickAt { x, y } => point_ok(x, y),
            BrowserCommand::ClickAtTab { tab, x, y, .. } => *tab >= 1 && point_ok(x, y),
            BrowserCommand::Click { selector } => text_ok(selector, MAX_SELECTOR),
            BrowserCommand::Fill { selector, text } => {
                text_ok(selector, MAX_SELECTOR) && text.len() <= MAX_TEXT
            }
            BrowserCommand::Type { text } => text_ok(text, MAX_TEXT),
            BrowserCommand::Press { key } => {
                text_ok(key, MAX_KEY)
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'_' | b'-'))
            }
            BrowserCommand::Wheel { dx, dy } => scroll_ok(dx, dy),
            BrowserCommand::WheelOnTab { tab, dx, dy, .. } => *tab >= 1 && scroll_ok(dx, dy),
            BrowserCommand::SelectTab { tab }
            | BrowserCommand::CloseTab { tab }
            | BrowserCommand::MuteTab { tab, .. } => *tab >= 1,
            // A scope without a level changes nothing, so it is refused rather than ignored.
            BrowserCommand::Adblock { tab, level, scope } => {
                tab.is_none_or(|tab| tab >= 1)
                    && (level.is_some() || *scope == BrowserAdblockScope::Tab)
            }
            BrowserCommand::Resize {
                width,
                height,
                device_scale_factor,
            } => {
                (MIN_VIEWPORT_WIDTH..=MAX_VIEWPORT_WIDTH).contains(width)
                    && (MIN_VIEWPORT_HEIGHT..=MAX_VIEWPORT_HEIGHT).contains(height)
                    && (1.0..=4.0).contains(device_scale_factor)
            }
            BrowserCommand::NewTab { url } => url.as_ref().is_none_or(|url| text_ok(url, MAX_URL)),
            BrowserCommand::ChooseFiles {
                project_directory_id,
                attachment_ids,
                chooser,
            } => text_ok(project_directory_id, 256) && valid_file_choice(attachment_ids, chooser),
        };
        if valid {
            Ok(())
        } else {
            Err(BrowserError::InvalidRequest)
        }
    }
}

/// Bounds the user-supplied part of a file choice before looking up attachments.
pub fn valid_file_choice(attachment_ids: &[String], chooser: &str) -> bool {
    let reference = |text: &str| !text.is_empty() && text.len() <= MAX_REFERENCE;
    (1..=MAX_CHOSEN_FILES).contains(&attachment_ids.len())
        && attachment_ids.iter().all(|id| reference(id))
        && reference(chooser)
}

/// Session status, the live picture and sound, and silent JPEG pictures for clients
/// that cannot decode the live picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BrowserStreamEvent {
    Status {
        view: BrowserSessionView,
        /// Only the initial status names this subscription.
        #[serde(skip_serializing_if = "Option::is_none")]
        viewer: Option<u64>,
    },
    Frame {
        sequence: u64,
        /// A cached picture sent with the subscription snapshot, for display only.
        replayed: bool,
        tab: u32,
        width: u32,
        height: u32,
        /// The JPEG is the primary picture because live recording is off.
        fallback: bool,
        data: String,
    },
    /// One base64 H.264 part of the live picture, `width` x `height` device pixels.
    /// Hidden pictures are decoded but not shown: the page is still laying out.
    Video {
        width: u32,
        height: u32,
        part: BrowserVideoPart,
        hidden: bool,
        data: String,
        /// The rows around the page and where it was scrolled in this picture.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scroll: Option<BrowserVideoScroll>,
        /// When this picture passed each stage on the runtime's machine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timing: Option<BrowserVideoTiming>,
        /// The engine's encoder, named on configuration parts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoder: Option<BrowserVideoEncoder>,
    },
    /// What a new wheel at the pointer does, worked out by the browser's own scrolling
    /// code. Sent when it changes and when a viewer starts watching.
    Wheel(BrowserWheelVerdict),
    /// One base64 message of the live page as layers (tiles, and per frame the
    /// surfaces and scroll frames), instead of H.264 when the runtime streams layers.
    /// A hidden frame updates the layers but is not shown yet.
    Layer {
        hidden: bool,
        data: String,
    },
    /// 20 ms of page sound: base64 48 kHz stereo signed 16-bit little-endian samples.
    Sound {
        data: String,
    },
    Gap {
        missed: u64,
    },
    Ended {
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrowserError {
    Unauthorized,
    InvalidRequest,
    SelectionTooLarge,
    /// The owner has not granted the agent this level of use for the profile.
    NoGrant,
    /// A person holds exclusive input; the agent may still observe.
    PersonHoldsInput,
    /// Input from a person requires taking control first.
    ControlRequired,
    /// Taking control needs the client to be viewing the browser right now.
    ViewRequired,
    NotRunning,
    Busy,
    Unavailable {
        detail: String,
    },
    Failed {
        detail: String,
    },
    /// No usable reply was received after dispatch. The browser is stopped;
    /// the action may have acted and must not be blindly replayed.
    UnknownOutcome {
        detail: String,
    },
}

impl fmt::Display for BrowserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BrowserError::Unauthorized => write!(f, "Sign in to Kanto to use the browser."),
            BrowserError::InvalidRequest => write!(f, "Check what you entered, then try again."),
            BrowserError::SelectionTooLarge => write!(f, "Select less text and try again."),
            BrowserError::NoGrant => write!(
                f,
                "The agent doesn't have permission to use this browser profile."
            ),
            BrowserError::PersonHoldsInput => write!(
                f,
                "Someone is controlling this browser, so the agent can only watch."
            ),
            BrowserError::ControlRequired => {
                write!(f, "Take control of this browser before sending input.")
            }
            BrowserError::ViewRequired => {
                write!(f, "Open the browser view before taking control.")
            }
            BrowserError::NotRunning => {
                write!(f, "Start the browser to continue.")
            }
            BrowserError::Busy => write!(f, "The browser is busy; try again shortly."),
            BrowserError::Unavailable { .. } => write!(f, "The browser couldn't start."),
            BrowserError::Failed { .. } => write!(f, "The browser couldn't do that."),
            BrowserError::UnknownOutcome { .. } => {
                write!(
                    f,
                    "Check the page before trying again because your last action may have worked."
                )
            }
        }
    }
}

impl std::error::Error for BrowserError {}

impl BrowserError {
    /// Use only for operations whose detail is written for the person taking the action,
    /// not for operations that can return raw helper diagnostics.
    pub fn message_with_details(&self) -> String {
        let detail: String = self
            .details()
            .unwrap_or_default()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(400)
            .collect();
        if detail.trim().is_empty() {
            self.to_string()
        } else {
            detail
        }
    }

    pub fn details(&self) -> Option<&str> {
        match self {
            Self::Unavailable { detail }
            | Self::Failed { detail }
            | Self::UnknownOutcome { detail } => Some(detail),
            _ => None,
        }
    }
}

pub type BrowserResult<T> = Result<T, BrowserError>;

/// Number of saved profiles whose browsing data is now cleared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearedBrowsingData {
    pub profiles: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserProfileRef {
    pub profile: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowserSessionRequest {
    /// Omitted only when opening the saved human default.
    #[serde(default)]
    pub profile: String,
    pub action: BrowserSessionAction,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrowserSessionAction {
    Open,
    View,
    Close,
    Input {
        /// Captured when the input was issued, never borrowed from a later takeover.
        lease: BrowserInputLease,
        command: BrowserCommand,
    },
    Control {
        control: BrowserControl,
    },
    /// Fit the watched page without taking keyboard or pointer control.
    Resize {
        width: u32,
        height: u32,
        #[serde(deserialize_with = "crate::decimal::required")]
        device_scale_factor: f64,
    },
    /// The viewer's decoder lost its place and needs a key picture: asked over HTTP when
    /// the live video's data channel is not open. Only a client viewing the session may ask;
    /// the runtime takes at most one every 250 ms from each viewer.
    KeyPicture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserControl {
    /// Takes input for the requesting client, which must be viewing the browser.
    Take,
    /// Returns input to the agent, but only while `lease` is the current lease.
    Release { lease: BrowserInputLease },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserGrantRequest {
    pub profile: String,
    pub grant: BrowserGrant,
}

pub const MAX_BROWSER_SELECTION: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSelectionRequest {
    pub profile: String,
    pub session: u64,
    pub tab: u32,
    pub lease: BrowserInputLease,
}

/// One download in the owner's profile, named by its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDownloadRef {
    pub profile: String,
    pub id: String,
}

/// Saves a ready download as an attachment in one project, and in one chat when given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDownloadSaveRequest {
    pub profile: String,
    pub id: String,
    pub project_directory_id: String,
    pub chat_id: Option<i64>,
}

/// Largest SDP offer or answer for a live video connection.
pub const MAX_SDP: usize = 16 * 1024;
/// Largest input message on the live video's data channel.
pub const MAX_INPUT_MESSAGE: usize = 512;
/// Longest committed text in one live input event, in bytes; longer text goes in several.
/// The longest message it makes, every byte a quote JSON doubles, still fits in
/// [`MAX_INPUT_MESSAGE`].
pub const MAX_INPUT_TEXT: usize = 160;

/// The decoder configuration (avcC) comes first; every later part needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserVideoPart {
    Config,
    Key,
    Delta,
}

/// When a live picture passed each stage, in CLOCK_MONOTONIC microseconds of the
/// runtime's machine, so a viewer there can tell where its input waited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserVideoTiming {
    /// The engine captured the page.
    pub captured: u64,
    /// The engine finished encoding it.
    pub encoded: u64,
    /// The runtime put it on the session stream.
    pub relayed: u64,
}

/// The longest encoder name a configuration part carries.
pub const MAX_ENCODER_NAME: usize = 64;

/// The encoder the engine records the live picture with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserVideoEncoder {
    /// Its name, such as FFmpeg's "h264_vaapi" or "libopenh264" on Linux; at most
    /// [`MAX_ENCODER_NAME`] bytes.
    pub name: String,
    /// It encodes on the video hardware.
    pub hardware: bool,
    /// How the picture gets from the painted frame to the encoder; None when the
    /// engine did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies: Option<FrameCopies>,
}

/// How many times a picture is copied on one leg of its way from paint to screen: the
/// engine's, from its painted frame to the encoder, or a viewer's, from the decoder to
/// the window. The codec itself and the final draw onto the window are not counted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameCopies {
    /// Short name of the path, such as "dmabuf", "iosurface", "d3d11" or "readback"; at
    /// most [`MAX_ENCODER_NAME`] bytes.
    pub path: String,
    /// GPU passes that write a whole new picture: a blit, a scale, a colour conversion.
    pub gpu_passes: u8,
    /// Whole-picture copies that touch the CPU: a read back from the GPU, an upload to
    /// it, or a copy in memory.
    pub cpu_copies: u8,
    /// The CPU converts the picture's colours (RGB to YUV or back) for every picture.
    pub cpu_convert: bool,
}

/// The rows of a live picture around the page's viewport, and where the page was
/// scrolled in it, in that picture's pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowserVideoScroll {
    /// Rows above and below the viewport. They show the page past its edges only when
    /// `overscan`; otherwise a viewer never shows them.
    pub above: u32,
    pub below: u32,
    pub overscan: bool,
    /// None when the browser could not say exactly where the page was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<BrowserPageScroll>,
}

/// Where the page was scrolled in one picture, in that picture's pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowserPageScroll {
    pub x: f64,
    pub y: f64,
    /// Where a smooth scroll still running ends; `x`, `y` when none is.
    pub to_x: f64,
    pub to_y: f64,
    /// How far the page scrolls.
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
    /// The page snaps its scroll position.
    pub snap: bool,
    /// The page hides overflow on that axis, so it does not scroll there (a modal often does).
    pub locked_x: bool,
    pub locked_y: bool,
}

/// What a new wheel at the pointer does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowserWheelVerdict {
    /// The pointer it was worked out for, as fractions of the page.
    pub x: f64,
    pub y: f64,
    /// Directions in which a new wheel there scrolls the page itself, not something in it.
    pub down: bool,
    pub up: bool,
    pub right: bool,
    pub left: bool,
    /// The page listens for wheels there and may cancel them.
    pub cancelable: bool,
    pub run: BrowserWheelRun,
    /// Picture pixels one mouse-wheel notch scrolls the page; 0 before the first wheel.
    pub notch_x: f64,
    pub notch_y: f64,
    /// The browser glides wheels the way viewers predict them.
    pub predictable: bool,
    /// Boxes that stay put while the page scrolls, in picture pixels from the
    /// viewport's top left. Sticky ones stay put only while stuck to an edge.
    pub fixed: Vec<BrowserBox>,
    pub sticky: Vec<BrowserBox>,
}

/// The wheel run going on now: later wheels in it go where its first one went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserWheelRun {
    None,
    /// The page itself scrolls, and the page did not cancel it.
    Page,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserBox {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A complete offer for the daemon's input-only peer. While it is connected the
/// session stream carries the live picture and sound.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserVideoRequest {
    pub profile: String,
    pub session: u64,
    pub viewer: u64,
    pub input_offer: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserVideoAnswer {
    pub input_answer: String,
}

/// One input event sent on the live video's data channel, under the lease the
/// sender holds. The runtime drops events whose lease is not the current one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowserInput {
    pub lease: BrowserInputLease,
    pub event: BrowserInputEvent,
    /// Set only by latency checks: when the sender sent this event, in its
    /// CLOCK_MONOTONIC microseconds. The runtime notes when the event reached it and the
    /// display in the file `KANTO_BROWSER_INPUT_TRACE` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<u64>,
}

/// A message on the live video's data channel that is not input. The runtime reads a
/// message as [`BrowserInput`] first, then as this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum BrowserChannelRequest {
    /// The viewer's decoder lost its place: send a key picture soon. The runtime takes at
    /// most one every 250 ms from each peer.
    KeyPicture,
}

/// Pointer positions are fractions of the picture (0 to 1), so a click stays on
/// target while the page is being resized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrowserInputEvent {
    Move {
        #[serde(deserialize_with = "crate::decimal::required")]
        x: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        y: f64,
    },
    /// `button` is the DOM button: 0 main, 1 middle, 2 secondary, 3 back, 4 forward.
    Button {
        #[serde(deserialize_with = "crate::decimal::required")]
        x: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        y: f64,
        button: u8,
        down: bool,
    },
    /// Scroll in CSS pixels. `notch` marks a mouse wheel that moves in steps: the browser
    /// animates it as it does its own wheel, at [`WHEEL_LINE_PIXELS`] per line. Otherwise it
    /// is a touchpad pan and the page follows the pixels exactly.
    Wheel {
        #[serde(deserialize_with = "crate::decimal::required")]
        x: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        y: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        dx: f64,
        #[serde(deserialize_with = "crate::decimal::required")]
        dy: f64,
        notch: bool,
    },
    /// `code` is the DOM physical key and `key` the DOM key value it produced.
    Key {
        code: String,
        key: String,
        down: bool,
    },
    /// Text the viewer committed: an input method's result, a dead key's letter, or a
    /// character another keyboard layout types. The page gets exactly this text; keys held
    /// with it stay held. At most [`MAX_INPUT_TEXT`] bytes and no control characters
    /// (Enter and Tab are keys).
    Text { text: String },
}

// Canonical Display values of the viewer's keyboard-types 0.7.0 Code, excluding
// Unidentified, which the viewer does not send. Do not accept FromStr aliases.
fn physical_key(code: &str) -> bool {
    match code.as_bytes() {
        [b'K', b'e', b'y', b'A'..=b'Z']
        | [b'D', b'i', b'g', b'i', b't', b'0'..=b'9']
        | [b'N', b'u', b'm', b'p', b'a', b'd', b'0'..=b'9'] => return true,
        _ => {}
    }
    if code.strip_prefix('F').is_some_and(|suffix| {
        matches!(
            suffix.as_bytes(),
            [b'1'..=b'9'] | [b'1'..=b'2', b'0'..=b'9'] | [b'3', b'0'..=b'5']
        )
    }) {
        return true;
    }
    matches!(
        code,
        "Backquote"
            | "Backslash"
            | "Backspace"
            | "BracketLeft"
            | "BracketRight"
            | "Comma"
            | "Equal"
            | "IntlBackslash"
            | "IntlRo"
            | "IntlYen"
            | "Minus"
            | "Period"
            | "Quote"
            | "Semicolon"
            | "Slash"
            | "AltLeft"
            | "AltRight"
            | "CapsLock"
            | "ContextMenu"
            | "ControlLeft"
            | "ControlRight"
            | "Enter"
            | "MetaLeft"
            | "MetaRight"
            | "ShiftLeft"
            | "ShiftRight"
            | "Space"
            | "Tab"
            | "Convert"
            | "KanaMode"
            | "Lang1"
            | "Lang2"
            | "Lang3"
            | "Lang4"
            | "Lang5"
            | "NonConvert"
            | "Delete"
            | "End"
            | "Help"
            | "Home"
            | "Insert"
            | "PageDown"
            | "PageUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "ArrowUp"
            | "NumLock"
            | "NumpadAdd"
            | "NumpadBackspace"
            | "NumpadClear"
            | "NumpadClearEntry"
            | "NumpadComma"
            | "NumpadDecimal"
            | "NumpadDivide"
            | "NumpadEnter"
            | "NumpadEqual"
            | "NumpadHash"
            | "NumpadMemoryAdd"
            | "NumpadMemoryClear"
            | "NumpadMemoryRecall"
            | "NumpadMemoryStore"
            | "NumpadMemorySubtract"
            | "NumpadMultiply"
            | "NumpadParenLeft"
            | "NumpadParenRight"
            | "NumpadStar"
            | "NumpadSubtract"
            | "Escape"
            | "Fn"
            | "FnLock"
            | "PrintScreen"
            | "ScrollLock"
            | "Pause"
            | "BrowserBack"
            | "BrowserFavorites"
            | "BrowserForward"
            | "BrowserHome"
            | "BrowserRefresh"
            | "BrowserSearch"
            | "BrowserStop"
            | "Eject"
            | "LaunchApp1"
            | "LaunchApp2"
            | "LaunchMail"
            | "MediaPlayPause"
            | "MediaSelect"
            | "MediaStop"
            | "MediaTrackNext"
            | "MediaTrackPrevious"
            | "Power"
            | "Sleep"
            | "AudioVolumeDown"
            | "AudioVolumeMute"
            | "AudioVolumeUp"
            | "WakeUp"
            | "Hyper"
            | "Super"
            | "Turbo"
            | "Abort"
            | "Resume"
            | "Suspend"
            | "Again"
            | "Copy"
            | "Cut"
            | "Find"
            | "Open"
            | "Paste"
            | "Props"
            | "Select"
            | "Undo"
            | "Hiragana"
            | "Katakana"
            | "BrightnessDown"
            | "BrightnessUp"
            | "DisplayToggleIntExt"
            | "KeyboardLayoutSelect"
            | "LaunchAssistant"
            | "LaunchControlPanel"
            | "LaunchScreenSaver"
            | "MailForward"
            | "MailReply"
            | "MailSend"
            | "MediaFastForward"
            | "MediaPause"
            | "MediaPlay"
            | "MediaRecord"
            | "MediaRewind"
            | "MicrophoneMuteToggle"
            | "PrivacyScreenToggle"
            | "SelectTask"
            | "ShowAllWindows"
            | "ZoomToggle"
    )
}

impl BrowserInputEvent {
    pub fn validate(&self) -> BrowserResult<()> {
        let fraction = |value: f64| (0.0..=1.0).contains(&value);
        let scroll = |value: f64| value.is_finite() && value.abs() <= MAX_SCROLL as f64;
        let valid = match self {
            BrowserInputEvent::Move { x, y } => fraction(*x) && fraction(*y),
            BrowserInputEvent::Button { x, y, button, .. } => {
                fraction(*x) && fraction(*y) && *button <= 4
            }
            BrowserInputEvent::Wheel { x, y, dx, dy, .. } => {
                fraction(*x) && fraction(*y) && scroll(*dx) && scroll(*dy)
            }
            BrowserInputEvent::Key { code, key, .. } => {
                physical_key(code) && !key.is_empty() && key.len() <= MAX_KEY
            }
            BrowserInputEvent::Text { text } => {
                !text.is_empty()
                    && text.len() <= MAX_INPUT_TEXT
                    && !text.chars().any(char::is_control)
            }
        };
        if valid {
            Ok(())
        } else {
            Err(BrowserError::InvalidRequest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_browser_numbers_decode_from_daemon_json() {
        let request = serde_json::from_str::<BrowserSessionRequest>(
            r#"{"action":{"action":"resize","width":599,"height":763,"device_scale_factor":1.0}}"#,
        )
        .unwrap();
        assert_eq!(
            request.action,
            BrowserSessionAction::Resize {
                width: 599,
                height: 763,
                device_scale_factor: 1.0
            }
        );
        let command = serde_json::from_str::<BrowserCommand>(
            r#"{"action":"resize","width":599,"height":763,"device_scale_factor":1.25}"#,
        )
        .unwrap();
        assert_eq!(
            command,
            BrowserCommand::Resize {
                width: 599,
                height: 763,
                device_scale_factor: 1.25
            }
        );
        assert!(command.validate().is_ok());
        assert_eq!(
            serde_json::from_str::<BrowserCommand>(r#"{"action":"click_at","x":7.5,"y":0}"#)
                .unwrap(),
            BrowserCommand::ClickAt { x: 7.5, y: 0.0 }
        );
        assert_eq!(
            serde_json::from_str::<BrowserInputEvent>(r#"{"kind":"move","x":0.5,"y":0.25}"#)
                .unwrap(),
            BrowserInputEvent::Move { x: 0.5, y: 0.25 }
        );
        assert!(
            serde_json::from_str::<BrowserCommand>(r#"{"action":"click_at","x":"7.5","y":0}"#)
                .is_err()
        );
    }

    #[test]
    fn viewport_resize_is_bounded_input() {
        for (width, height) in [(320, 240), (812, 600), (2560, 1600)] {
            let command = BrowserCommand::Resize {
                width,
                height,
                device_scale_factor: 1.0,
            };
            assert!(command.is_input());
            assert!(command.validate().is_ok());
            assert_eq!(
                serde_json::from_value::<BrowserCommand>(serde_json::to_value(&command).unwrap())
                    .unwrap(),
                command
            );
        }
        for (width, height) in [(0, 600), (319, 600), (800, 239), (2561, 600), (800, 1601)] {
            assert_eq!(
                BrowserCommand::Resize {
                    width,
                    height,
                    device_scale_factor: 1.0
                }
                .validate(),
                Err(BrowserError::InvalidRequest)
            );
        }
    }

    #[test]
    fn technical_browser_failures_are_details_not_messages() {
        for error in [
            BrowserError::Unavailable {
                detail: "AgentFox: no display".into(),
            },
            BrowserError::Failed {
                detail: "helper traceback".into(),
            },
            BrowserError::UnknownOutcome {
                detail: "helper timeout".into(),
            },
        ] {
            assert!(!error.to_string().contains(error.details().unwrap()));
            assert!(error.details().is_some());
        }
        assert_eq!(
            BrowserError::Unavailable {
                detail: "raw".into()
            }
            .to_string(),
            "The browser couldn't start."
        );
    }

    #[test]
    fn video_input_is_bounded_to_the_picture() {
        let inside = BrowserInputEvent::Button {
            x: 0.5,
            y: 1.0,
            button: 2,
            down: true,
        };
        assert!(inside.validate().is_ok());
        for code in ["MediaPlay", "MediaPause", "MediaFastForward", "MailReply"] {
            for down in [true, false] {
                let event = BrowserInputEvent::Key {
                    code: code.into(),
                    key: code.into(),
                    down,
                };
                assert!(event.validate().is_ok(), "{code}");
            }
        }
        for outside in [
            BrowserInputEvent::Move { x: 1.5, y: 0.2 },
            BrowserInputEvent::Move {
                x: f64::NAN,
                y: 0.2,
            },
            BrowserInputEvent::Button {
                x: 0.1,
                y: 0.1,
                button: 9,
                down: true,
            },
            BrowserInputEvent::Wheel {
                x: 0.1,
                y: 0.1,
                dx: 0.0,
                dy: f64::INFINITY,
                notch: false,
            },
            BrowserInputEvent::Key {
                code: "KeyA".into(),
                key: String::new(),
                down: true,
            },
            BrowserInputEvent::Key {
                code: "VolumeUp".into(),
                key: "AudioVolumeUp".into(),
                down: true,
            },
        ] {
            assert_eq!(outside.validate(), Err(BrowserError::InvalidRequest));
        }
        let message = BrowserInput {
            lease: BrowserInputLease([1; 16]),
            event: BrowserInputEvent::Key {
                code: "KeyA".into(),
                key: "a".into(),
                down: false,
            },
            trace: Some(u64::MAX),
        };
        let text = serde_json::to_string(&message).unwrap();
        assert!(text.len() < MAX_INPUT_MESSAGE);
        let untraced = r#"{"lease":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1],"event":{"kind":"move","x":0.5,"y":0.5}}"#;
        assert_eq!(
            serde_json::from_str::<BrowserInput>(untraced)
                .unwrap()
                .trace,
            None
        );
        assert_eq!(
            serde_json::from_str::<BrowserInput>(&text).unwrap(),
            message
        );
    }

    #[test]
    fn text_input_is_bounded_and_has_no_control_characters() {
        let text = |text: &str| BrowserInputEvent::Text { text: text.into() };
        for good in ["é", "日本", "ж", "🙂", " ", "e\u{301}", "é ñ ж 日本 ü"] {
            assert!(text(good).validate().is_ok(), "{good:?}");
        }
        for bad in ["", "a\nb", "\t", "a\r", "\u{7f}", "\u{85}", "\u{1b}[A"] {
            assert_eq!(
                text(bad).validate(),
                Err(BrowserError::InvalidRequest),
                "{bad:?}"
            );
        }
        assert!(text(&"é".repeat(MAX_INPUT_TEXT / 2)).validate().is_ok());
        assert!(text(&"a".repeat(MAX_INPUT_TEXT + 1)).validate().is_err());
        // The longest text, all quotes JSON doubles, with the largest lease and trace.
        let message = BrowserInput {
            lease: BrowserInputLease([255; 16]),
            event: text(&"\"".repeat(MAX_INPUT_TEXT)),
            trace: Some(u64::MAX),
        };
        assert!(message.event.validate().is_ok());
        let json = serde_json::to_string(&message).unwrap();
        assert!(json.len() <= MAX_INPUT_MESSAGE, "{}", json.len());
        assert_eq!(
            serde_json::from_str::<BrowserInput>(&json).unwrap(),
            message
        );
        assert_eq!(
            serde_json::to_string(&text("日本")).unwrap(),
            r#"{"kind":"text","text":"日本"}"#
        );
    }

    #[test]
    fn session_actions_round_trip_with_their_input_control() {
        let lease = BrowserInputLease([7; 16]);
        for action in [
            BrowserSessionAction::Open,
            BrowserSessionAction::View,
            BrowserSessionAction::Close,
            BrowserSessionAction::Input {
                lease,
                command: BrowserCommand::Type {
                    text: "hello".into(),
                },
            },
            BrowserSessionAction::Control {
                control: BrowserControl::Take,
            },
            BrowserSessionAction::Control {
                control: BrowserControl::Release { lease },
            },
            BrowserSessionAction::KeyPicture,
        ] {
            let request = BrowserSessionRequest {
                profile: DEFAULT_PROFILE.into(),
                action,
            };
            let json = serde_json::to_value(&request).unwrap();
            assert_eq!(
                serde_json::from_value::<BrowserSessionRequest>(json).unwrap(),
                request
            );
        }
    }

    #[test]
    fn key_picture_requests_and_encoders_have_their_wire_shape() {
        assert_eq!(
            serde_json::to_string(&BrowserChannelRequest::KeyPicture).unwrap(),
            r#"{"request":"key_picture"}"#
        );
        assert_eq!(
            serde_json::to_value(BrowserSessionAction::KeyPicture).unwrap(),
            serde_json::json!({ "action": "key_picture" })
        );
        // Input and requests share the channel and never read as each other.
        let request = br#"{"request":"key_picture"}"#;
        assert!(serde_json::from_slice::<BrowserInput>(request).is_err());
        let input = r#"{"lease":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1],"event":{"kind":"move","x":0.5,"y":0.5}}"#;
        assert!(serde_json::from_str::<BrowserChannelRequest>(input).is_err());

        let config = BrowserStreamEvent::Video {
            width: 1280,
            height: 800,
            part: BrowserVideoPart::Config,
            hidden: false,
            data: "AQ==".into(),
            scroll: None,
            timing: None,
            encoder: Some(BrowserVideoEncoder {
                name: "h264_vaapi".into(),
                hardware: true,
                copies: None,
            }),
        };
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(
            json["encoder"],
            serde_json::json!({ "name": "h264_vaapi", "hardware": true })
        );
        assert_eq!(
            serde_json::from_value::<BrowserStreamEvent>(json).unwrap(),
            config
        );
        // Pictures carry no encoder, and a stream from before encoders reads as none.
        let picture =
            r#"{"event":"video","width":2,"height":2,"part":"key","hidden":false,"data":"AQ=="}"#;
        let parsed = serde_json::from_str::<BrowserStreamEvent>(picture).unwrap();
        let BrowserStreamEvent::Video { encoder, .. } = &parsed else {
            panic!("not video");
        };
        assert_eq!(*encoder, None);
        assert!(!serde_json::to_string(&parsed).unwrap().contains("encoder"));
    }

    #[test]
    fn download_ids_are_runtime_chosen_identifiers() {
        assert!(valid_download_id("dl_0123456789abcdef0123456789abcdef"));
        assert!(!valid_download_id("dl_0123456789ABCDEF0123456789ABCDEF"));
        assert!(!valid_download_id("dl_../../etc/passwd"));
        assert!(!valid_download_id("0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn choose_files_takes_one_to_sixteen_references() {
        let choose = |ids: Vec<String>| BrowserCommand::ChooseFiles {
            project_directory_id: "dir-a".into(),
            attachment_ids: ids,
            chooser: "c".repeat(32),
        };
        assert!(choose(vec!["att_1".into()]).validate().is_ok());
        assert!(choose(Vec::new()).validate().is_err());
        assert!(choose(vec!["x".repeat(MAX_REFERENCE + 1)])
            .validate()
            .is_err());
        assert!(choose(vec!["att_1".into(); MAX_CHOSEN_FILES + 1])
            .validate()
            .is_err());
        assert!(choose(vec!["att_1".into()]).is_input());
    }

    #[test]
    fn profile_names_are_short_lowercase_words() {
        assert!(valid_profile(DEFAULT_PROFILE));
        assert!(valid_profile("work-2"));
        assert!(!valid_profile(""));
        assert!(!valid_profile("-lead"));
        assert!(!valid_profile("Work"));
        assert!(!valid_profile("../etc"));
        assert!(!valid_profile(&"a".repeat(MAX_PROFILE_NAME + 1)));
    }

    #[test]
    fn grants_separate_observation_from_input() {
        assert!(!BrowserGrant::None.allows_observation());
        assert!(BrowserGrant::ReadOnly.allows_observation());
        assert!(!BrowserGrant::ReadOnly.allows_input());
        assert!(BrowserGrant::Full.allows_input());
        for grant in [
            BrowserGrant::None,
            BrowserGrant::ReadOnly,
            BrowserGrant::Full,
        ] {
            assert_eq!(BrowserGrant::parse(grant.as_str()), Some(grant));
        }
        assert_eq!(BrowserGrant::parse("admin"), None);
    }

    #[test]
    fn commands_are_bounded_before_any_effect() {
        assert!(BrowserCommand::Navigate {
            url: "https://example.com".into(),
            target: Some(BrowserPage { session: 1, tab: 2 }),
        }
        .validate()
        .is_ok());
        assert_eq!(
            BrowserCommand::Navigate {
                url: String::new(),
                target: None,
            }
            .validate(),
            Err(BrowserError::InvalidRequest)
        );
        assert_eq!(
            BrowserCommand::ClickAt {
                x: f64::NAN,
                y: 1.0
            }
            .validate(),
            Err(BrowserError::InvalidRequest)
        );
        assert_eq!(
            BrowserCommand::Wheel {
                dx: 0,
                dy: MAX_SCROLL + 1
            }
            .validate(),
            Err(BrowserError::InvalidRequest)
        );
        assert_eq!(
            BrowserCommand::Wheel {
                dx: i64::MIN,
                dy: 0
            }
            .validate(),
            Err(BrowserError::InvalidRequest)
        );
        assert_eq!(
            BrowserCommand::Press {
                key: "Control+Shift+KeyA".into()
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            BrowserCommand::Press { key: "a;rm".into() }.validate(),
            Err(BrowserError::InvalidRequest)
        );
        assert!(!BrowserCommand::Snapshot.is_input());
        assert!(!BrowserCommand::Screenshot.is_input());
        assert!(BrowserCommand::SelectTab { tab: 2 }.is_input());
        assert!(BrowserCommand::Type { text: "x".into() }.is_input());
        let adblock = |tab, level, scope| BrowserCommand::Adblock { tab, level, scope };
        let read = adblock(None, None, BrowserAdblockScope::Tab);
        assert!(!read.is_input());
        assert!(read.validate().is_ok());
        let site_off = adblock(
            Some(2),
            Some(BrowserAdblockLevel::Off),
            BrowserAdblockScope::Site,
        );
        assert!(site_off.is_input());
        assert!(site_off.validate().is_ok());
        assert!(adblock(None, None, BrowserAdblockScope::Site)
            .validate()
            .is_err());
        assert!(adblock(Some(0), None, BrowserAdblockScope::Tab)
            .validate()
            .is_err());
        assert!(BrowserCommand::Resize {
            width: 900,
            height: 700,
            device_scale_factor: 2.0
        }
        .validate()
        .is_ok());
        assert!(BrowserCommand::Resize {
            width: 10,
            height: 700,
            device_scale_factor: 1.0
        }
        .validate()
        .is_err());
    }
}
