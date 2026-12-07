//! One viewer run owns its event stream and its daemon input peer. While the peer is
//! connected, the stream carries the live picture and sound. Stopping the run closes the
//! peer and releases its input lease. Builds without a live receiver use the silent
//! picture stream instead.
use super::{
    input,
    operations::{self, Client, Outcome, Ticket},
    state::{Audio, Frame, Link, State},
    view::WorkspaceCommand,
};
use crate::{
    features::{
        errors::{self, Error},
        workspace::{BrowserPage as DraftPage, PageDraft, Tool},
    },
    platform::browser_video::{self, LiveVideo, VideoEvent},
};
use dioxus::{core::Task, prelude::*};
use futures_channel::mpsc::{Receiver, Sender};
use futures_util::StreamExt;
use kanto_client::{browser_sessions::BrowserEvents, connection::ClientError};
use kanto_contracts::browser::{
    BrowserCommand, BrowserControl, BrowserError, BrowserInput, BrowserInputEvent,
    BrowserInputLease, BrowserPage, BrowserPhase, BrowserSessionAction, BrowserStreamEvent,
    BrowserVideoRequest,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

const INPUT_QUEUE_LIMIT: usize = 64;

/// Copy handles to everything a run reads or writes.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Handles {
    pub state: Signal<State>,
    pub frame: Signal<Option<Frame>>,
    pub visible: Signal<bool>,
    pub generation: Signal<u64>,
    pub run: Signal<Option<Run>>,
    /// The picture area. The page follows its size without taking input.
    pub surface: Signal<Option<Rc<MountedData>>>,
    /// Text composed for the page, cleared only after acceptance.
    pub draft: PageText,
    /// Live video, once connected.
    pub video: Signal<Option<Rc<LiveVideo>>>,
    /// The `canvas` element live video is drawn in.
    pub video_element: Signal<Option<Rc<MountedData>>>,
    /// Live video can replace the still stream once it shows a picture and accepts input.
    pub video_ready: Signal<bool>,
    /// The page (session, tab) the canvas last drew. The canvas keeps that picture while
    /// the decoder waits for its next key picture, so the page never blanks or flashes.
    pub painted: Signal<Option<(u64, u32)>>,
    /// The last picture of each page left, shown at once when it is shown again.
    pub snapshots: Signal<std::collections::HashMap<(u64, u32), String>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PageText {
    pub app: Signal<crate::models::AppState>,
    pub pane: u64,
    pub tab: u64,
}
impl PageText {
    pub fn get(self, app: &crate::models::AppState) -> Option<&PageDraft> {
        app.workspace
            .entries
            .iter()
            .find(|entry| entry.id == self.pane)
            .and_then(|entry| entry.tab(self.tab))
            .and_then(|tab| tab.page_text.as_ref())
    }

    pub fn edit(self, shown: &State, text: String) {
        let (target, url) = match self.get(&self.app.peek()) {
            Some(draft) if draft_matches_active_page(shown, draft) => {
                (draft.target.clone(), draft.url.clone())
            }
            Some(_) => return,
            None => {
                let Some(view) = shown.view.as_ref().filter(|_| shown.running()) else {
                    return;
                };
                let Some(tab) = view.tabs.iter().find(|tab| tab.active) else {
                    return;
                };
                let target = DraftPage {
                    profile: view.profile.clone(),
                    session: view.session,
                    tab: tab.id,
                };
                (target, tab.url.clone())
            }
        };
        self.set((!text.is_empty()).then_some(PageDraft { target, url, text }));
    }

    pub fn clear(self) {
        self.set(None);
    }

    fn set(mut self, draft: Option<PageDraft>) {
        let mut app = self.app.write();
        if let Some(tab) = app
            .workspace
            .entries
            .iter_mut()
            .find(|entry| entry.id == self.pane)
            .and_then(|entry| entry.tabs.iter_mut().find(|tab| tab.id == self.tab))
            .filter(|tab| tab.tool == Tool::Browser)
        {
            tab.page_text = draft;
        }
    }
}

/// A draft belongs to the URL it was composed for, not just to the tab.
pub(super) fn draft_matches_active_page(shown: &State, draft: &PageDraft) -> bool {
    let target = &draft.target;
    shown.view.as_ref().is_some_and(|view| {
        shown.profile == target.profile
            && view.profile == target.profile
            && view.session == target.session
            && view.phase == BrowserPhase::Running
            && view
                .tabs
                .iter()
                .any(|tab| tab.id == target.tab && tab.active && tab.url == draft.url)
    })
}

/// A client session compared by identity, so a new machine, account or sign-in restarts the run.
#[derive(Clone)]
pub(super) struct Live(pub Rc<Client>);

impl PartialEq for Live {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Human input and control, executed in order. Each lease is the one captured when the
/// person acted, and is only echoed back to the runtime.
pub(super) enum Job {
    Input {
        lease: BrowserInputLease,
        command: BrowserCommand,
    },
    Navigate {
        lease: BrowserInputLease,
        url: String,
        page: Option<(u64, u32)>,
    },
    Workspace(WorkspaceCommand),
    PageText {
        lease: BrowserInputLease,
        draft: PageDraft,
    },
    /// A pointer position in the picture surface, mapped against the surface's size
    /// when the job runs, so a resize between press and send cannot shift the click.
    Click {
        lease: Option<BrowserInputLease>,
        point: (f64, f64),
        page: (u64, u32),
        size: (f64, f64),
        surface: Rc<MountedData>,
    },
    /// Sizes the page to the picture area, measured when the job runs.
    Fit {
        lease: BrowserInputLease,
        surface: Rc<MountedData>,
    },
    Take,
    AutoTake,
    /// Gives the lease this page holds back, so the agent can use the browser again.
    HandBack,
    Live(BrowserInputEvent),
    AutoInput(BrowserCommand),
    Resize {
        width: u32,
        height: u32,
    },
}

/// The tasks and identity of the active run.
pub(super) struct Run {
    tasks: Vec<Task>,
    ticket: Ticket,
    profile: String,
    queue: Rc<InputQueue>,
}

pub(super) struct InputQueue {
    closed: std::cell::Cell<bool>,
    pending: RefCell<VecDeque<Job>>,
    wake: RefCell<Sender<()>>,
}
impl InputQueue {
    pub(super) fn is_live(&self) -> bool {
        !self.closed.get()
    }

    fn close(&self) {
        self.closed.set(true);
        self.pending.borrow_mut().clear();
        let _ = self.wake.borrow_mut().try_send(());
    }
    fn push(&self, job: Job) -> bool {
        if self.closed.get() {
            return false;
        }
        let mut pending = self.pending.borrow_mut();
        if matches!(&job, Job::Fit { .. })
            && pending
                .iter()
                .any(|queued| matches!(queued, Job::Fit { .. }))
        {
            // One queued fit measures the latest size, so a resize drag sends one request.
            return true;
        } else if pending.len() >= INPUT_QUEUE_LIMIT {
            // Leave one extra slot for the release of a press already queued.
            if pending.len() > INPUT_QUEUE_LIMIT
                || !matches!(
                    &job,
                    Job::Live(BrowserInputEvent::Button { down: false, .. })
                )
            {
                return false;
            }
        }
        pending.push_back(job);
        let _ = self.wake.borrow_mut().try_send(());
        true
    }
}

pub(super) fn is_current(handles: Handles, generation: u64) -> bool {
    handles
        .generation
        .try_peek()
        .is_ok_and(|current| *current == generation)
}

/// Whether this projection belongs to the exact currently authorized client and profile.
pub(super) fn follows(handles: Handles, live: &Live, profile: &str) -> bool {
    handles
        .run
        .read()
        .as_ref()
        .is_some_and(|run| Rc::ptr_eq(&run.ticket.client, &live.0) && run.profile == profile)
}

pub(super) fn input_queue(handles: Handles, ticket: &Ticket) -> Option<Rc<InputQueue>> {
    if handles.state.peek().link != Link::Live || !is_current(handles, ticket.generation) {
        return None;
    }
    handles
        .run
        .peek()
        .as_ref()
        .filter(|run| Rc::ptr_eq(&run.ticket.client, &ticket.client) && run.queue.is_live())
        .map(|run| run.queue.clone())
}

/// A ticket for a direct request. It is valid only while the current run is.
pub(super) fn ticket(handles: Handles, live: &Live) -> Ticket {
    Ticket {
        client: live.0.clone(),
        generation: *handles.generation.peek(),
    }
}

/// Starts a run for `profile` on `client`. The caller stopped any previous run first.
pub(super) fn start(
    mut handles: Handles,
    client: Rc<Client>,
    profile: String,
    target: Option<u32>,
    workspace: bool,
) {
    let mut generation = handles.generation;
    let next = handles.generation.peek().saturating_add(1);
    generation.set(next);
    // Every run re-reads the session, so the previous projection is never shown again.
    let mut state = handles.state;
    state.write().reset_projection(&mut handles.frame.write());
    state.write().target = target;
    let ticket = Ticket {
        client,
        generation: next,
    };
    let (wake, jobs) = futures_channel::mpsc::channel(1);
    let queue = Rc::new(InputQueue {
        closed: std::cell::Cell::new(false),
        pending: RefCell::new(VecDeque::new()),
        wake: RefCell::new(wake),
    });
    let tasks = vec![spawn(run_stream(
        handles,
        ticket.clone(),
        profile.clone(),
        queue.clone(),
        workspace,
    ))];
    // A dispatched Take must settle even if the pane is disposed, so its returned
    // lease can be released. The closed queue prevents any further input.
    dioxus::core::spawn_forever(run_jobs(
        handles,
        queue.clone(),
        jobs,
        ticket.clone(),
        profile.clone(),
    ));
    let mut run = handles.run;
    run.set(Some(Run {
        tasks,
        ticket,
        profile,
        queue,
    }));
}

/// Ends the active run: cancels its tasks, releases a lease this client holds, and
/// drops the audio device. The browser itself keeps running in the runtime.
pub(super) fn stop(handles: Handles, audio: Audio) {
    let mut run_slot = handles.run;
    let previous = run_slot.write().take();
    let mut generation = handles.generation;
    let next = handles.generation.peek().saturating_add(1);
    generation.set(next);
    let held = handles.state.peek().held;
    if let Some(run) = previous {
        run.queue.close();
        for task in run.tasks {
            task.cancel();
        }
        if let Some(lease) = held {
            dioxus::core::spawn_forever(release(run.ticket, run.profile, lease));
        }
    }
    stop_audio(handles, audio);
    end_video(handles);
    let mut state_slot = handles.state;
    let mut state = state_slot.write();
    state.link = Link::Idle;
    state.held = None;
    state.busy = false;
    state.saving_grant = false;
}

/// Hands one human input or control to the active run. False when no run is live.
pub(super) fn send(handles: Handles, job: Job) -> bool {
    let automatic = matches!(&job, Job::Fit { .. } | Job::Resize { .. } | Job::AutoTake)
        || matches!(&job, Job::Workspace(job) if !job.requested());
    let sent = handles
        .run
        .peek()
        .as_ref()
        .is_some_and(|run| run.queue.push(job));
    if !sent && !automatic {
        let mut state = handles.state;
        state.write().error = Some(
            "Browser input is busy. Wait for the pending action before sending more input.".into(),
        );
    }
    sent
}

/// Applies a direct request's reply (view or refusal) to the state of the current run.
pub(super) fn request_view(
    mut handles: Handles,
    generation: u64,
    outcome: Outcome<kanto_contracts::browser::BrowserSessionView>,
    requested: bool,
) {
    if !is_current(handles, generation) {
        return;
    }
    let mut state = handles.state;
    match outcome {
        Ok(Ok(view)) => {
            let mut shown = state.write();
            if shown.apply_current_view(view, &mut handles.frame.write()) && requested {
                shown.error = None;
            }
        }
        Ok(Err(error)) if requested => state.write().error = refusal(&error),
        Err(error) if requested => state.write().error = client_error(&error),
        _ => {}
    }
}

/// Refusals that describe a normal state are not errors: nothing is running yet.
pub(super) fn refusal(error: &BrowserError) -> Option<Error> {
    match error {
        BrowserError::NotRunning => None,
        BrowserError::Unauthorized if errors::session(&ClientError::Unauthorized) => None,
        other => Some(Error::browser(other)),
    }
}

pub(super) fn client_error(error: &ClientError) -> Option<Error> {
    if errors::session(error) {
        None
    } else {
        Some(Error::client(error))
    }
}

pub(super) async fn release(ticket: Ticket, profile: String, lease: BrowserInputLease) {
    let request = operations::session(
        &ticket,
        profile,
        BrowserSessionAction::Control {
            control: BrowserControl::Release { lease },
        },
    );
    futures_util::pin_mut!(request);
    let _ =
        futures_util::future::select(request, futures_timer::Delay::new(Duration::from_secs(10)))
            .await;
}

async fn run_stream(
    mut handles: Handles,
    ticket: Ticket,
    profile: String,
    queue: Rc<InputQueue>,
    _workspace: bool,
) {
    let mut state = handles.state;
    let generation = ticket.generation;
    let outcome = operations::session(&ticket, profile.clone(), BrowserSessionAction::View).await;
    if !is_current(handles, generation) {
        return;
    }
    match outcome {
        Ok(Ok(view)) => {
            let running = view.phase == BrowserPhase::Running;
            state.write().apply_view(view, &mut handles.frame.write());
            if !running || !is_current(handles, generation) {
                state.write().link = Link::Idle;
                return;
            }
        }
        Ok(Err(BrowserError::NotRunning)) => {
            let mut shown = state.write();
            shown.view = None;
            shown.session_missing = true;
            shown.link = Link::Idle;
            return;
        }
        _ => {
            state.write().link = Link::Idle;
            return;
        }
    }
    state.write().link = Link::Connecting;
    let events = operations::events(&ticket, profile.clone()).await;
    if !is_current(handles, generation) {
        return;
    }
    let mut events = match events {
        Ok(events) => events,
        Err(_) => {
            state.write().link = Link::Lost;
            queue.close();
            return;
        }
    };
    state.write().link = Link::Live;
    loop {
        let next = BrowserEvents::next(&mut events).await;
        if !is_current(handles, generation) {
            return;
        }
        match next {
            Ok(Some(event)) => {
                let live_viewer = match &event {
                    BrowserStreamEvent::Status {
                        view,
                        viewer: Some(viewer),
                    } if view.phase == BrowserPhase::Running && browser_video::supported() => {
                        Some((view.session, *viewer))
                    }
                    _ => None,
                };
                if let Some((session, viewer)) = live_viewer {
                    let video = spawn(run_video(
                        handles,
                        ticket.clone(),
                        profile.clone(),
                        session,
                        viewer,
                    ));
                    let mut run = handles.run;
                    let mut slot = run.write();
                    match slot.as_mut() {
                        Some(run) => run.tasks.push(video),
                        None => video.cancel(),
                    }
                }
                if !apply_event(handles, event) {
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    // Let the in-flight action settle, but never send its queued successors.
    queue.close();
    let held = state.write().held.take();
    if let Some(lease) = held {
        dioxus::core::spawn_forever(release(ticket, profile, lease));
    }
    stop_audio(handles, Audio::Off);
    end_video(handles);
    let mut shown = state.write();
    shown.link = Link::Lost;
    shown.loading = false;
    shown.busy = false;
    if let Some(view) = shown.view.as_mut() {
        view.phase = BrowserPhase::Ended;
    }
    handles.frame.set(None);
}

/// Returns false when the stream has ended.
fn apply_event(mut handles: Handles, event: BrowserStreamEvent) -> bool {
    let mut state = handles.state;
    match event {
        BrowserStreamEvent::Status { view, .. } => {
            let running = view.phase == BrowserPhase::Running;
            let accepted = state.write().apply_view(view, &mut handles.frame.write());
            if accepted && !running {
                return false;
            }
        }
        BrowserStreamEvent::Frame {
            sequence,
            tab,
            width,
            height,
            fallback,
            data,
            ..
        } => {
            state.peek().apply_frame(
                &mut handles.frame.write(),
                Frame {
                    tab,
                    sequence,
                    width,
                    height,
                    data,
                },
            );
        }
        BrowserStreamEvent::Video {
            part,
            hidden,
            data,
            scroll,
            timing,
            ..
        } => {
            if let Some(video) = handles.video.peek().as_ref() {
                video.picture(part, hidden, &data, scroll, timing);
            }
        }
        BrowserStreamEvent::Wheel(_) => {}
        BrowserStreamEvent::Layer { hidden, data } => {
            if let Some(video) = handles.video.peek().as_ref() {
                video.layer(hidden, &data);
            }
        }
        BrowserStreamEvent::Sound { data } => {
            if let Some(video) = handles.video.peek().as_ref() {
                video.sound(&data);
            }
        }
        BrowserStreamEvent::Gap { .. } => {
            if let Some(video) = handles.video.peek().as_ref() {
                video.gap();
            }
        }
        BrowserStreamEvent::Ended { .. } => {
            let mut shown = state.write();
            shown.session_missing = true;
            if let Some(view) = shown.view.as_mut() {
                view.phase = BrowserPhase::Ended;
            }
            shown.link = Link::Lost;
            return false;
        }
    }
    true
}

/// Connects live video for this subscription, backing off if it is refused or drops.
async fn run_video(handles: Handles, ticket: Ticket, profile: String, session: u64, viewer: u64) {
    let mut wait = VIDEO_RETRY;
    loop {
        let shown = connect_video(handles, &ticket, profile.clone(), session, viewer).await;
        if !is_current(handles, ticket.generation) || handles.state.peek().link != Link::Live {
            return;
        }
        end_video(handles);
        wait = if shown {
            VIDEO_RETRY
        } else {
            (wait * 2).min(VIDEO_RETRY_MAX)
        };
        futures_timer::Delay::new(wait).await;
        if !is_current(handles, ticket.generation) {
            return;
        }
    }
}

const VIDEO_RETRY: Duration = Duration::from_millis(500);
const VIDEO_RETRY_MAX: Duration = Duration::from_secs(8);

/// One live video connection. True once it showed the page.
async fn connect_video(
    handles: Handles,
    ticket: &Ticket,
    profile: String,
    session: u64,
    viewer: u64,
) -> bool {
    let generation = ticket.generation;
    let Ok((video, input_offer)) = LiveVideo::offer().await else {
        return false;
    };
    // The runtime starts recording as it answers, and decoding needs the first parts, so
    // the receiver is in place before the request.
    let video = Rc::new(video);
    video.set_visible(*handles.visible.peek());
    if let Some(element) = handles.video_element.peek().as_ref() {
        video.attach(element);
    }
    let mut slot = handles.video;
    slot.set(Some(video.clone()));
    let answer = operations::video(
        ticket,
        BrowserVideoRequest {
            profile,
            session,
            viewer,
            input_offer,
        },
    )
    .await;
    if !is_current(handles, generation) {
        return false;
    }
    let connected = match answer {
        Ok(Ok(answer)) => video.accept(&answer).await.is_ok(),
        _ => false,
    };
    if !connected || !is_current(handles, generation) {
        return false;
    }
    // Like a normal browser, page sound plays; pages are muted one by one from their tabs.
    let mut state = handles.state;
    state.write().audio = Audio::Playing;
    let mut shown = false;
    let mut ready = handles.video_ready;
    while let Some(event) = video.next_event().await {
        if !is_current(handles, generation) || state.peek().link != Link::Live {
            break;
        }
        match event {
            VideoEvent::Shown => {
                if video.picture_shown() {
                    shown = true;
                    ready.set(video.input_open());
                    mark_painted(handles);
                }
            }
            VideoEvent::WaitingForPicture => ready.set(false),
            VideoEvent::InputOpened => ready.set(video.picture_shown()),
            VideoEvent::Closed => break,
        }
    }
    shown
}

/// Drops live video, so the picture stream shows again.
fn end_video(mut handles: Handles) {
    let mut video = handles.video;
    let mut ready = handles.video_ready;
    let had_video = video.write().take().is_some();
    if *ready.peek() {
        // The page may have navigated while still updates were ignored.
        handles.frame.set(None);
    }
    ready.set(false);
    // Sound that came from the video stopped with it.
    if had_video && handles.state.peek().audio == Audio::Playing {
        let mut state = handles.state;
        state.write().audio = Audio::Off;
    }
}

/// A hidden panel keeps its sound and stops drawing.
pub(super) fn set_visible(handles: Handles, visible: bool) {
    let mut slot = handles.visible;
    slot.set(visible);
    if let Some(video) = handles.video.peek().as_ref() {
        video.set_visible(visible);
    }
}

/// The page now drawn in the canvas, as (session, tab).
fn mark_painted(handles: Handles) {
    let page = shown_page(&handles.state.peek());
    let mut painted = handles.painted;
    if *painted.peek() != page {
        painted.set(page);
    }
}

/// The page this panel shows: its target, or the session's active tab.
pub(super) fn shown_page(shown: &State) -> Option<(u64, u32)> {
    let view = shown.view.as_ref()?;
    let id = shown
        .target
        .or_else(|| view.tabs.iter().find(|tab| tab.active).map(|tab| tab.id))?;
    Some((view.session, id))
}

/// Most pages a panel keeps a last picture of.
const SNAPSHOT_LIMIT: usize = 16;

pub(super) fn set_target(handles: Handles, target: u32) {
    // Keep the page being left as a picture, so going back to it shows it at once.
    let leaving = *handles.painted.peek();
    if let Some(page) = leaving.filter(|page| {
        handles.state.peek().target.is_some_and(|id| id != target)
            && Some(*page) == shown_page(&handles.state.peek())
    }) {
        if let Some(picture) = handles
            .video
            .peek()
            .as_ref()
            .and_then(|video| video.snapshot())
        {
            let mut snapshots = handles.snapshots;
            let mut kept = snapshots.write();
            if kept.len() >= SNAPSHOT_LIMIT && !kept.contains_key(&page) {
                kept.clear();
            }
            kept.insert(page, picture);
        }
    }
    let mut state = handles.state;
    let mut shown = state.write();
    // An address typed on one page is not carried to another.
    if shown.target != Some(target) {
        shown.address.clear();
        shown.address_edited = false;
    }
    shown.target = Some(target);
}

/// Sends one pointer or key event over live video under the lease held right now.
pub(super) fn send_live(handles: Handles, event: BrowserInputEvent) -> bool {
    send_live_input(handles, event)
}

pub(super) fn wheel_live(
    handles: Handles,
    x: f64,
    y: f64,
    delta: dioxus::html::geometry::WheelDelta,
) -> bool {
    send_live_input(handles, super::input::live_wheel((x, y), delta))
}

/// Without a lease, the first gesture queues behind an automatic Take.
fn send_live_input(handles: Handles, event: BrowserInputEvent) -> bool {
    if handles.state.peek().input_lease().is_none() {
        let gesture = matches!(
            event,
            BrowserInputEvent::Button { down: true, .. } | BrowserInputEvent::Wheel { .. }
        );
        if gesture && handles.state.peek().can_auto_take() {
            let mut state = handles.state;
            state.write().busy = true;
            if !send(handles, Job::Take) {
                return false;
            }
        } else if !handles.state.peek().busy {
            return false;
        }
        return send(handles, Job::Live(event));
    }
    send_live_held(handles, event)
}

/// Queue the first gesture behind an automatic Take, without replacing another holder.
pub(super) fn auto_control(handles: Handles) -> bool {
    if handles.state.peek().input_lease().is_some() {
        return true;
    }
    if !handles.state.peek().can_auto_take() {
        return false;
    }
    let mut state = handles.state;
    state.write().busy = true;
    send(handles, Job::Take)
}

/// Gives the browser back to the agent: the lease this page holds is released.
pub(super) fn hand_back(handles: Handles) -> bool {
    if handles.state.peek().busy || handles.state.peek().input_lease().is_none() {
        return false;
    }
    let mut state = handles.state;
    state.write().busy = true;
    if send(handles, Job::HandBack) {
        return true;
    }
    state.write().busy = false;
    false
}

fn send_live_held(handles: Handles, event: BrowserInputEvent) -> bool {
    let Some(lease) = handles.state.peek().input_lease() else {
        return false;
    };
    let Some(video) = handles.video.peek().clone() else {
        return false;
    };
    if event.validate().is_err() {
        return false;
    }
    video.send(BrowserInput {
        lease,
        event,
        trace: None,
    })
}

pub(super) fn stop_audio(handles: Handles, status: Audio) {
    if let Some(video) = handles.video.peek().as_ref() {
        video.set_muted(true);
    }
    let mut state = handles.state;
    state.write().audio = status;
}

async fn run_jobs(
    mut handles: Handles,
    queue: Rc<InputQueue>,
    mut wake: Receiver<()>,
    ticket: Ticket,
    profile: String,
) {
    let mut state = handles.state;
    loop {
        if queue.closed.get() {
            return;
        }
        let pending = queue.pending.borrow_mut().pop_front();
        let job = match pending {
            Some(job) => job,
            None => {
                if wake.next().await.is_none() {
                    return;
                } else {
                    continue;
                }
            }
        };
        if !is_current(handles, ticket.generation) {
            return;
        }
        let taken = matches!(&job, Job::Take | Job::AutoTake);
        let handing = matches!(&job, Job::HandBack);
        let sent = if let Job::PageText { lease, draft } = &job {
            let ready = {
                let shown = state.peek();
                draft.target.profile == profile
                    && draft_matches_active_page(&shown, draft)
                    && shown.input_lease() == Some(*lease)
                    && *handles.visible.peek()
                    && handles.draft.get(&handles.draft.app.peek()) == Some(draft)
            };
            if !ready {
                state.write().busy = false;
                continue;
            }
            Some(draft.clone())
        } else {
            None
        };
        let uploaded_files = if let Job::Input {
            command:
                BrowserCommand::ChooseFiles {
                    project_directory_id,
                    attachment_ids,
                    chooser,
                },
            ..
        } = &job
        {
            state
                .peek()
                .uploaded_files
                .as_ref()
                .filter(|saved| {
                    saved.profile == profile
                        && saved.scope.project_directory_id.as_ref() == Some(project_directory_id)
                        && &saved.chooser == chooser
                        && &saved.attachment_ids == attachment_ids
                })
                .cloned()
        } else {
            None
        };
        let address = matches!(&job, Job::Navigate { .. });
        let navigation =
            address || matches!(&job, Job::Input { command, .. } if input::navigates(command));
        let auto_take = matches!(&job, Job::AutoTake);
        let automatic = auto_take || matches!(&job, Job::Fit { .. } | Job::Resize { .. });
        let outcome = match job {
            Job::AutoInput(command) => {
                let Some(lease) = state.peek().input_lease() else {
                    continue;
                };
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input { lease, command },
                )
                .await
            }
            Job::Live(event) => {
                send_live_held(handles, event);
                continue;
            }
            Job::Resize { width, height } => {
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Resize {
                        width,
                        height,
                        device_scale_factor: browser_video::device_scale_factor(),
                    },
                )
                .await
            }
            Job::Workspace(job) => {
                job.run(handles, &ticket, &queue).await;
                continue;
            }
            Job::Navigate { lease, url, page } => {
                let matches_page = page.is_none_or(|page| state.peek().active_page() == Some(page));
                if !matches_page || state.peek().input_lease() != Some(lease) {
                    let mut shown = state.write();
                    shown.loading = false;
                    shown.busy = false;
                    continue;
                }
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input {
                        lease,
                        command: BrowserCommand::Navigate {
                            url,
                            target: page.map(|(session, tab)| BrowserPage { session, tab }),
                        },
                    },
                )
                .await
            }
            Job::Input { lease, command } => {
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input { lease, command },
                )
                .await
            }
            Job::PageText { lease, draft } => {
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input {
                        lease,
                        command: BrowserCommand::Type { text: draft.text },
                    },
                )
                .await
            }
            Job::Click {
                lease,
                point,
                page,
                size,
                surface,
            } => {
                let Some(lease) = lease.or_else(|| state.peek().input_lease()) else {
                    continue;
                };
                let current = || {
                    let shown = state.peek();
                    !*handles.video_ready.peek()
                        && shown.active_page() == Some(page)
                        && shown.picture_current(size)
                        && handles
                            .frame
                            .peek()
                            .as_ref()
                            .is_some_and(|frame| frame.tab == page.1 && frame.size() == size)
                };
                if !current() {
                    continue;
                }
                let rect = surface.get_client_rect().await;
                if queue.closed.get() {
                    return;
                }
                if !current() {
                    continue;
                }
                let Ok(rect) = rect else {
                    state.write().error = Some("The picture is not on screen.".into());
                    continue;
                };
                let surface_size = (rect.size.width, rect.size.height);
                let Some((x, y)) = input::frame_point(point, surface_size, size) else {
                    // A click in the letterbox is not part of the page.
                    continue;
                };
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input {
                        lease,
                        command: BrowserCommand::ClickAt { x, y },
                    },
                )
                .await
            }
            Job::Fit { lease, surface } => {
                let rect = surface.get_client_rect().await;
                if !queue.is_live() || !is_current(handles, ticket.generation) {
                    return;
                }
                if state.peek().input_lease() != Some(lease) {
                    continue;
                }
                let Ok(rect) = rect else {
                    continue;
                };
                let Some((width, height)) = input::viewport_size(rect.size.width, rect.size.height)
                else {
                    continue;
                };
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Input {
                        lease,
                        command: BrowserCommand::Resize {
                            width,
                            height,
                            device_scale_factor: browser_video::device_scale_factor(),
                        },
                    },
                )
                .await
            }
            Job::AutoTake | Job::Take => {
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Control {
                        control: BrowserControl::Take,
                    },
                )
                .await
            }
            Job::HandBack => {
                let Some(lease) = state.peek().input_lease() else {
                    state.write().busy = false;
                    continue;
                };
                operations::session(
                    &ticket,
                    profile.clone(),
                    BrowserSessionAction::Control {
                        control: BrowserControl::Release { lease },
                    },
                )
                .await
            }
        };
        // Stream loss also closes the queue, but the mounted pane can still
        // receive the acknowledgement for a command already sent.
        if let Some(upload) = uploaded_files {
            if matches!(&outcome, Ok(Ok(_))) && is_current(handles, ticket.generation) {
                if let Ok(mut shown) = state.try_write() {
                    if shown.uploaded_files.as_ref() == Some(&upload) {
                        shown.uploaded_files = None;
                    }
                }
            }
        }
        if queue.closed.get() {
            if taken {
                if let Ok(Ok(view)) = outcome {
                    if let Some(lease) = view.input_lease {
                        release(ticket, profile, lease).await;
                    }
                }
            }
            return;
        }
        if !is_current(handles, ticket.generation) {
            return;
        }
        match outcome {
            Ok(Ok(view)) => {
                let lease = view.input_lease;
                let same_session = state.peek().same_session(&view);
                state
                    .write()
                    .apply_current_view(view, &mut handles.frame.write());
                if taken {
                    let current = state.peek().view.as_ref().and_then(|view| view.input_lease);
                    if same_session && current == lease {
                        state.write().hold(lease);
                        let surface = handles.surface.peek().clone();
                        if let (Some(lease), Some(surface)) = (lease, surface) {
                            queue.push(Job::Fit { lease, surface });
                        }
                    } else if let Some(lease) = lease {
                        release(ticket.clone(), profile.clone(), lease).await;
                        if !queue.is_live() || !is_current(handles, ticket.generation) {
                            return;
                        }
                    }
                }
                if !automatic {
                    state.write().error = None;
                }
                if let Some(sent) = &sent {
                    let draft = handles.draft;
                    let matching = draft.get(&draft.app.peek()) == Some(sent);
                    if matching {
                        draft.clear();
                    }
                }
            }
            Ok(Err(error)) if !automatic => {
                state.write().error = refusal(&error);
            }
            Err(error) if !automatic => {
                state.write().error = client_error(&error);
            }
            _ if auto_take => state.write().auto_take_failed = true,
            _ => {}
        }
        if navigation {
            state.write().loading = false;
        }
        if taken || handing || sent.is_some() || address {
            state.write().busy = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease() -> BrowserInputLease {
        serde_json::from_value(serde_json::json!(vec![7_u8; 16])).expect("lease fixture")
    }

    #[test]
    fn page_text_needs_the_original_profile_session_tab_and_url() {
        let mut shown = State::for_profile("sandbox".into());
        shown.view = Some(
            serde_json::from_value(serde_json::json!({
                "profile": "sandbox", "session": 7, "revision": 1, "phase": "running", "detail": null,
                "agent_grant": "read_only", "input_owner": "agent", "input_lease": null,
                "file_chooser": null,
                "url": "about:blank", "title": "", "viewport_width": 1280, "viewport_height": 800,
                "tabs": [
                    {"id": 1, "url": "about:blank", "title": "", "active": true},
                    {"id": 2, "url": "about:blank", "title": "", "active": false}
                ]
            }))
            .expect("browser view fixture"),
        );
        let draft = PageDraft {
            target: DraftPage {
                profile: "sandbox".into(),
                session: 7,
                tab: 1,
            },
            url: "about:blank".into(),
            text: "unsent".into(),
        };
        assert!(draft_matches_active_page(&shown, &draft));
        for target in [
            DraftPage {
                profile: "default".into(),
                ..draft.target.clone()
            },
            DraftPage {
                session: 8,
                ..draft.target.clone()
            },
            DraftPage {
                tab: 2,
                ..draft.target.clone()
            },
        ] {
            let other = PageDraft {
                target,
                ..draft.clone()
            };
            assert!(!draft_matches_active_page(&shown, &other));
        }

        let view = shown.view.as_mut().expect("browser view fixture");
        view.url = "https://example.com/".into();
        view.tabs[0].url = view.url.clone();
        assert!(!draft_matches_active_page(&shown, &draft));
    }

    fn wheel_job() -> Job {
        Job::Input {
            lease: lease(),
            command: BrowserCommand::Wheel { dx: 0, dy: 1 },
        }
    }

    #[test]
    fn closing_a_viewer_discards_input_and_refuses_new_jobs() {
        let (wake, _jobs) = futures_channel::mpsc::channel(1);
        let queue = InputQueue {
            closed: std::cell::Cell::new(false),
            pending: RefCell::new(VecDeque::new()),
            wake: RefCell::new(wake),
        };
        assert!(queue.push(wheel_job()));
        queue.close();
        assert!(queue.pending.borrow().is_empty());
        assert!(!queue.push(wheel_job()));
    }

    #[test]
    fn a_full_queue_refuses_input() {
        let (wake, _jobs) = futures_channel::mpsc::channel(1);
        let queue = InputQueue {
            closed: std::cell::Cell::new(false),
            pending: RefCell::new(VecDeque::new()),
            wake: RefCell::new(wake),
        };
        for _ in 0..INPUT_QUEUE_LIMIT {
            assert!(queue.push(wheel_job()));
        }
        assert!(
            !queue.push(wheel_job()),
            "input beyond the bound is refused"
        );
        assert_eq!(queue.pending.borrow().len(), INPUT_QUEUE_LIMIT);
    }
}
