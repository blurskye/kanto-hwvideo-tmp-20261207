//! Projection state for one browser viewer. The runtime owns sessions, grants and
//! input leases. This keeps only the last accepted view, the newest picture and the
//! local stream/audio status, so older replies and events can be recognised and dropped.
use kanto_contracts::browser::{
    BrowserGrant, BrowserInputLease, BrowserInputOwner, BrowserPhase, BrowserSessionView,
};

pub(super) fn profile_name(profile: &str) -> String {
    let mut chars = profile.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Newest JPEG frame, kept as the base64 text the runtime sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub tab: u32,
    pub sequence: u64,
    pub width: u32,
    pub height: u32,
    pub data: String,
}

impl Frame {
    /// Pixel size of the still that pointer input is measured against.
    pub(super) fn size(&self) -> (f64, f64) {
        (f64::from(self.width), f64::from(self.height))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Link {
    /// Not viewing: the scope changed or no run is active.
    #[default]
    Idle,
    Connecting,
    /// The picture and events are arriving. Take control needs this state.
    Live,
    /// The stream ended or failed. Retry starts a new viewer; the runtime keeps running.
    Lost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Audio {
    /// Silent until the person presses Unmute, which is a user gesture.
    #[default]
    Off,
    Starting,
    Playing,
    /// Focus loss, a hidden tab or a device error stopped output. Nothing resumes by itself.
    Stopped,
    /// This platform or the stream format has no output we can play faithfully.
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SavedUpload {
    pub scope: crate::features::workspace::Scope,
    pub owner: crate::features::session::OwnerIdentity,
    pub profile: String,
    pub chooser: String,
    pub attachment_ids: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct State {
    pub profile: String,
    pub view: Option<BrowserSessionView>,
    /// The workspace tab this viewer follows; None for the standalone tab list.
    pub target: Option<u32>,
    pub link: Link,
    pub audio: Audio,
    /// The lease this client received from Take. It is only ever echoed back.
    pub held: Option<BrowserInputLease>,
    /// Leases this page received, newest last and kept across runs: a view still showing
    /// one after a reconnect or an overlapping Take is this page's own, not another page's.
    pub own_leases: Vec<BrowserInputLease>,
    pub address: String,
    /// Set after the person edits the address, so runtime URL updates do not overwrite it.
    pub address_edited: bool,
    pub error: Option<crate::features::errors::Error>,
    /// A control or input request is in flight.
    pub busy: bool,
    /// A grant write and its projection refresh are still in flight.
    pub saving_grant: bool,
    /// The chooser and saved IDs until the matching page command is acknowledged.
    pub uploaded_files: Option<SavedUpload>,
    pub loading: bool,
    /// A passive request failed. Do not retry it every time the view reacts.
    pub auto_open_failed: bool,
    pub auto_take_failed: bool,
    pub sync_failed: Option<kanto_contracts::browser::BrowserCommand>,
    /// A successful lookup or an explicit end, not a lost connection.
    pub session_missing: bool,
}

impl State {
    pub(super) fn for_profile(profile: String) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }

    pub(super) fn same_session(&self, view: &BrowserSessionView) -> bool {
        view.profile == self.profile
            && self
                .view
                .as_ref()
                .is_some_and(|shown| shown.session == view.session)
    }

    pub(super) fn active_page(&self) -> Option<(u64, u32)> {
        let view = self.view.as_ref()?;
        let tab = view.tabs.iter().find(|tab| tab.active)?;
        Some((view.session, tab.id))
    }

    /// Ordinary replies cannot replace the session established by View or Open.
    pub(super) fn apply_current_view(
        &mut self,
        view: BrowserSessionView,
        picture: &mut Option<Frame>,
    ) -> bool {
        self.same_session(&view) && self.apply_view(view, picture)
    }

    /// Accepts a view only for the selected profile and never an older revision.
    pub(super) fn apply_view(
        &mut self,
        view: BrowserSessionView,
        picture: &mut Option<Frame>,
    ) -> bool {
        if view.profile != self.profile
            || self.view.as_ref().is_some_and(|shown| {
                view.session == shown.session && view.revision < shown.revision
            })
        {
            return false;
        }
        if self
            .view
            .as_ref()
            .is_some_and(|shown| shown.session != view.session)
        {
            *picture = None;
            self.held = None;
        }
        self.session_missing = view.phase == BrowserPhase::Ended;
        if !self.address_edited {
            let mut address = self
                .target
                .and_then(|id| view.tabs.iter().find(|tab| tab.id == id))
                .map(|tab| tab.url.clone())
                .unwrap_or_else(|| {
                    if self.target.is_some() {
                        String::new()
                    } else {
                        view.url.clone()
                    }
                });
            if address == "about:blank" {
                address.clear();
            }
            // A blank tab reports its old address until the asked page arrives, so the
            // address sent keeps showing meanwhile.
            if !(self.loading && address.is_empty()) {
                self.address = address;
            }
        }
        if picture.as_ref().is_some_and(|frame| {
            !view
                .tabs
                .iter()
                .any(|tab| tab.id == frame.tab && self.target.map_or(tab.active, |id| tab.id == id))
        }) {
            *picture = None;
        }
        // A lease stays held only while the runtime still shows that exact lease.
        self.held = self.held.filter(|lease| view.input_lease == Some(*lease));
        self.view = Some(view);
        true
    }

    /// Accepts a newer picture. Frames from a replaced run are dropped by the caller.
    pub(super) fn apply_frame(&self, picture: &mut Option<Frame>, frame: Frame) -> bool {
        if !self.view.as_ref().is_some_and(|view| {
            view.tabs
                .iter()
                .any(|tab| tab.id == frame.tab && self.target.map_or(tab.active, |id| tab.id == id))
        }) {
            return false;
        }
        if picture
            .as_ref()
            .is_some_and(|shown| frame.sequence <= shown.sequence)
        {
            return false;
        }
        *picture = Some(frame);
        true
    }

    /// Old-size pictures may remain visible during resize, but must not send clicks
    /// into the new viewport until its matching frame arrives.
    pub(super) fn picture_current(&self, size: (f64, f64)) -> bool {
        self.view.as_ref().is_some_and(|view| {
            size == (
                f64::from(view.viewport_width),
                f64::from(view.viewport_height),
            )
        })
    }

    /// Input may use only the lease this client holds, and only while it is current.
    pub(super) fn input_lease(&self) -> Option<BrowserInputLease> {
        let held = self.held?;
        let view = self.view.as_ref()?;
        (self.link == Link::Live
            && view.phase == BrowserPhase::Running
            && view.input_lease == Some(held))
        .then_some(held)
    }

    /// Take replaces any other tab's control, but needs a live running session.
    pub(super) fn can_take(&self) -> bool {
        !self.busy && self.link == Link::Live && self.running() && self.input_lease().is_none()
    }

    /// Another client (or the agent's own flow) holds input; this client only observes.
    pub(super) fn held_elsewhere(&self) -> bool {
        self.input_lease().is_none()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.input_owner == BrowserInputOwner::Person)
    }

    /// Another page or device holds this browser. This page's own earlier lease does not count,
    /// nor does a new lease seen while this page's Take is still waiting for its reply.
    pub(super) fn used_elsewhere(&self) -> bool {
        !self.busy
            && self.held_elsewhere()
            && self.view.as_ref().is_some_and(|view| {
                view.input_lease
                    .is_none_or(|lease| !self.own_leases.contains(&lease))
            })
    }

    /// Records a lease the runtime returned to this page's Take.
    pub(super) fn hold(&mut self, lease: Option<BrowserInputLease>) {
        self.held = lease;
        if let Some(lease) = lease.filter(|lease| !self.own_leases.contains(lease)) {
            if self.own_leases.len() == 8 {
                self.own_leases.remove(0);
            }
            self.own_leases.push(lease);
        }
    }

    /// Page gestures never replace another person's control or the agent's Use grant.
    pub(super) fn can_auto_take(&self) -> bool {
        self.can_take()
            && !self.held_elsewhere()
            && self
                .view
                .as_ref()
                .is_some_and(|view| view.agent_grant != BrowserGrant::Full)
    }

    pub(super) fn running(&self) -> bool {
        self.view
            .as_ref()
            .is_some_and(|view| view.phase == BrowserPhase::Running)
    }

    pub(super) fn grant(&self) -> Option<BrowserGrant> {
        self.view.as_ref().map(|view| view.agent_grant)
    }

    /// Drops what the runtime last showed. The next run reads the session again, so a
    /// view from another machine or profile can never be mistaken for the current one.
    pub(super) fn reset_projection(&mut self, picture: &mut Option<Frame>) {
        self.view = None;
        self.session_missing = false;
        self.auto_open_failed = false;
        self.auto_take_failed = false;
        self.sync_failed = None;
        *picture = None;
        self.link = Link::Idle;
        self.held = None;
        self.busy = false;
        self.saving_grant = false;
        self.loading = false;
        self.error = None;
    }

    /// A new profile does not inherit the old profile's address draft.
    pub(super) fn reset_run(&mut self, picture: &mut Option<Frame>) {
        self.reset_projection(picture);
        self.uploaded_files = None;
        self.address.clear();
        self.address_edited = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::browser::BrowserTab;

    /// Leases are opaque. Fixtures only ever receive one through the wire shape.
    fn lease(byte: u8) -> BrowserInputLease {
        serde_json::from_value(serde_json::json!(vec![byte; 16])).expect("lease fixture")
    }

    fn view(profile: &str, revision: u64) -> BrowserSessionView {
        BrowserSessionView {
            agent_busy: false,
            waiting_for_you: None,
            profile: profile.into(),
            session: 1,
            revision,
            phase: BrowserPhase::Running,
            detail: None,
            agent_grant: BrowserGrant::ReadOnly,
            input_owner: BrowserInputOwner::Agent,
            input_lease: None,
            holds_input: false,
            file_chooser: None,
            url: "https://example.com/".into(),
            title: "Example".into(),
            created_tab: None,
            tabs: vec![BrowserTab {
                id: 1,
                url: "https://example.com/".into(),
                title: "Example".into(),
                active: true,
                can_go_back: None,
                can_go_forward: None,
                audible: false,
                muted: false,
                opener: None,
                icon: None,
                loading: false,
            }],
            viewport_width: 1280,
            viewport_height: 800,
        }
    }

    fn live(profile: &str) -> State {
        State {
            link: Link::Live,
            ..State::for_profile(profile.into())
        }
    }

    #[test]
    fn blank_tabs_have_empty_addresses_and_pending_tabs_never_show_another_tabs_url() {
        let mut state = live("sandbox");
        let mut picture = None;
        state.target = Some(2);
        state.apply_view(view("sandbox", 1), &mut picture);
        assert_eq!(state.address, "");
        let mut blank = view("sandbox", 2);
        blank.tabs[0].id = 2;
        blank.tabs[0].url = "about:blank".into();
        state.apply_view(blank, &mut picture);
        assert_eq!(state.address, "");
    }

    #[test]
    fn a_blank_tab_keeps_the_address_sent_until_the_page_arrives() {
        let mut state = live("sandbox");
        let mut picture = None;
        state.target = Some(1);
        state.address = "youtube.com".into();
        state.loading = true;
        let mut leaving = view("sandbox", 1);
        leaving.tabs[0].url = "about:blank".into();
        leaving.tabs[0].loading = true;
        state.apply_view(leaving, &mut picture);
        assert_eq!(state.address, "youtube.com");
        state.apply_view(view("sandbox", 2), &mut picture);
        assert_eq!(state.address, "https://example.com/");
    }

    #[test]
    fn views_for_another_profile_or_an_older_revision_are_dropped() {
        let mut state = live("sandbox");
        let mut picture = None;
        assert!(state.apply_view(view("sandbox", 4), &mut picture));
        assert!(!state.apply_view(view("work", 9), &mut picture));
        assert!(!state.apply_view(view("sandbox", 3), &mut picture));
        assert!(state.apply_view(view("sandbox", 4), &mut picture));
        assert_eq!(state.view.as_ref().map(|v| v.revision), Some(4));
    }

    #[test]
    fn a_person_edit_of_the_address_survives_runtime_url_updates() {
        let mut state = live("sandbox");
        let mut picture = None;
        state.apply_view(view("sandbox", 1), &mut picture);
        assert_eq!(state.address, "https://example.com/");
        state.address = "https://draft.example/".into();
        state.address_edited = true;
        let mut next = view("sandbox", 2);
        next.url = "https://moved.example/".into();
        state.apply_view(next, &mut picture);
        assert_eq!(state.address, "https://draft.example/");
    }

    #[test]
    fn input_needs_the_lease_this_client_took_and_the_runtime_still_shows() {
        let first = lease(7);
        let mut state = live("sandbox");
        let mut picture = None;
        state.apply_view(view("sandbox", 1), &mut picture);
        assert!(state.can_take());
        assert_eq!(state.input_lease(), None);

        let mut taken = view("sandbox", 2);
        taken.input_owner = BrowserInputOwner::Person;
        taken.input_lease = Some(first);
        state.apply_view(taken.clone(), &mut picture);
        assert_eq!(
            state.input_lease(),
            None,
            "a lease without a Take is not ours"
        );

        assert!(state.can_take(), "another tab's control can be replaced");
        // A successful Take records the lease the runtime returned.
        state.held = taken.input_lease;
        assert_eq!(state.input_lease(), Some(first));
        assert!(!state.can_take());

        // The runtime moved control to another lease: the held one stops authorizing input.
        let mut moved = taken.clone();
        moved.revision = 3;
        moved.input_lease = Some(lease(8));
        state.apply_view(moved, &mut picture);
        assert_eq!(state.held, None);
        assert_eq!(state.input_lease(), None);
        assert!(state.held_elsewhere());
        assert!(
            state.can_take(),
            "the previous holder can take control back"
        );
    }

    #[test]
    fn take_is_refused_without_an_open_stream() {
        let mut state = State::for_profile("sandbox".into());
        let mut picture = None;
        state.apply_view(view("sandbox", 1), &mut picture);
        assert!(!state.can_take(), "Take requires the stream to be open");
        state.link = Link::Live;
        assert!(state.can_take());
    }

    #[test]
    fn a_reset_forgets_the_lease_and_picture() {
        let mut state = live("sandbox");
        let mut held = view("sandbox", 1);
        held.input_lease = Some(lease(1));
        let mut picture = None;
        state.apply_view(held.clone(), &mut picture);
        state.held = held.input_lease;
        picture = Some(Frame {
            tab: 1,
            sequence: 3,
            width: 1280,
            height: 800,
            data: "AA==".into(),
        });
        state.reset_run(&mut picture);
        assert_eq!(state.held, None);
        assert!(picture.is_none());
        assert_eq!(state.link, Link::Idle);
        assert!(state.view.is_none());
    }

    #[test]
    fn clicks_wait_for_a_picture_matching_the_resized_viewport() {
        let mut state = live("sandbox");
        let mut picture = None;
        let mut current = view("sandbox", 1);
        state.apply_view(current.clone(), &mut picture);
        assert!(state.picture_current((1280.0, 800.0)));
        current.revision = 2;
        current.viewport_width = 812;
        current.viewport_height = 600;
        state.apply_view(current, &mut picture);
        assert!(!state.picture_current((1280.0, 800.0)));
        assert!(state.picture_current((812.0, 600.0)));
    }

    #[test]
    fn workspace_frames_stay_on_the_selected_tab_and_session() {
        let mut state = live("sandbox");
        let mut picture = None;
        state.target = Some(1);
        let mut current = view("sandbox", 1);
        current.tabs[0].active = false;
        let mut other = current.tabs[0].clone();
        other.id = 2;
        other.active = true;
        current.tabs.push(other);
        state.apply_view(current.clone(), &mut picture);
        let frame = Frame {
            tab: 1,
            sequence: 1,
            width: 1280,
            height: 800,
            data: String::new(),
        };
        let mut wrong = frame.clone();
        wrong.tab = 2;
        assert!(!state.apply_frame(&mut picture, wrong));
        assert!(state.apply_frame(&mut picture, frame));
        current.session += 1;
        state.apply_view(current, &mut picture);
        assert!(picture.is_none(), "a reused tab id is not the old page");
    }

    #[test]
    fn ordinary_gestures_take_only_unclaimed_control() {
        let mut state = live("sandbox");
        let mut picture = None;
        let mut current = view("sandbox", 1);
        state.apply_view(current.clone(), &mut picture);
        assert!(state.can_auto_take());
        current.input_owner = BrowserInputOwner::Person;
        current.input_lease = Some(lease(1));
        state.apply_view(current.clone(), &mut picture);
        assert!(!state.can_auto_take());
        assert!(state.can_take(), "explicit takeover remains available");
        current.input_owner = BrowserInputOwner::Agent;
        current.input_lease = None;
        current.agent_grant = BrowserGrant::Full;
        state.apply_view(current, &mut picture);
        assert!(!state.can_auto_take());
        assert!(state.can_take());
    }

    #[test]
    fn only_another_pages_lease_means_the_browser_is_used_elsewhere() {
        let mut state = live("sandbox");
        let mut picture = None;
        let mut current = view("sandbox", 1);
        current.input_owner = BrowserInputOwner::Person;
        current.input_lease = Some(lease(1));
        state.apply_view(current.clone(), &mut picture);
        assert!(state.used_elsewhere());
        // The stream can show this page's new lease before its Take replies.
        state.busy = true;
        assert!(!state.used_elsewhere(), "this page's Take is in flight");
        state.busy = false;
        state.hold(Some(lease(1)));
        assert!(!state.used_elsewhere());
        // A reconnect forgets the held lease, but the runtime may still show it until the
        // old run's release arrives.
        state.reset_projection(&mut picture);
        state.link = Link::Live;
        current.revision += 1;
        state.apply_view(current.clone(), &mut picture);
        assert!(!state.used_elsewhere(), "this page's own lease");
        // Two overlapping Takes: the runtime keeps the later one, the page may record the other.
        state.hold(Some(lease(3)));
        state.held = None;
        current.revision += 1;
        current.input_lease = Some(lease(1));
        state.apply_view(current.clone(), &mut picture);
        assert!(!state.used_elsewhere(), "an earlier lease of this page");
        current.revision += 1;
        current.input_lease = Some(lease(2));
        state.apply_view(current, &mut picture);
        assert!(state.used_elsewhere(), "another page took it");
    }

    #[test]
    fn frames_must_advance() {
        let mut state = live("sandbox");
        let mut picture = None;
        state.apply_view(view("sandbox", 1), &mut picture);
        let frame = |sequence| Frame {
            tab: 1,
            sequence,
            width: 1280,
            height: 800,
            data: String::new(),
        };
        assert!(state.apply_frame(&mut picture, frame(2)));
        assert!(!state.apply_frame(&mut picture, frame(2)));
        assert!(!state.apply_frame(&mut picture, frame(1)));
        assert!(state.apply_frame(&mut picture, frame(3)));
        let mut wrong_tab = frame(4);
        wrong_tab.tab = 2;
        assert!(!state.apply_frame(&mut picture, wrong_tab));
        let mut switched = view("sandbox", 2);
        switched.tabs[0].id = 2;
        state.apply_view(switched, &mut picture);
        assert!(picture.is_none());
        assert!(!state.apply_frame(&mut picture, frame(5)));
    }

    #[test]
    fn older_grant_refresh_cannot_replace_newer_streamed_permission() {
        let mut state = live("sandbox");
        let mut picture = None;
        let mut newer = view("sandbox", 3);
        newer.agent_grant = BrowserGrant::None;
        state.apply_view(newer, &mut picture);
        let mut older = view("sandbox", 2);
        older.agent_grant = BrowserGrant::Full;
        assert!(!state.apply_current_view(older, &mut picture));
        let mut previous_session = view("sandbox", 10);
        previous_session.session += 1;
        previous_session.agent_grant = BrowserGrant::Full;
        assert!(!state.apply_current_view(previous_session, &mut picture));
        assert_eq!(state.grant(), Some(BrowserGrant::None));
    }
}
