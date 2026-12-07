//! Browser navigation, local start page and the runtime's live picture.
use super::{
    input,
    operations::{self, Identity, Sessions},
    state::{profile_name, Audio, Link, State},
    viewer::{self, Handles, Job, Live},
};
use crate::{
    features::workspace::{PhoneWebAction, PhoneWebMenu, Scope},
    models::AppState,
    platform::browser_video::{self, LiveVideo},
    primitives::controls::{Div, Input, Textarea},
};
use dioxus::prelude::*;
use kanto_client::browser_sessions::BrowserSessionConnection;
use kanto_contracts::browser::{
    BrowserCommand, BrowserControl, BrowserGrant, BrowserInputEvent, BrowserProfiles,
    BrowserSessionAction, BrowserTakeoverRequest, DEFAULT_PROFILE, MAX_URL,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

mod recent;
pub(super) use recent::Store as RecentPages;
pub(crate) use recent::{page_url as external_page_url, provide as provide_recent};

/// Keys a person can send without a physical keyboard: label and Press name.
const KEYS: [(&str, &str); 8] = [
    ("Esc", "Escape"),
    ("Tab", "Tab"),
    ("Enter", "Enter"),
    ("Backspace", "Backspace"),
    ("←", "ArrowLeft"),
    ("↑", "ArrowUp"),
    ("↓", "ArrowDown"),
    ("→", "ArrowRight"),
];
/// One scroll-button step, in viewport pixels.
const SCROLL_STEP: i64 = 600;

/// Sends one human input under the lease held right now. Refused when none is held.
fn act(handles: Handles, command: BrowserCommand) -> bool {
    let lease = handles.state.peek().input_lease();
    let navigation = input::navigates(&command);
    let sent = lease.is_some_and(|lease| {
        command.validate().is_ok() && viewer::send(handles, Job::Input { lease, command })
    });
    if sent && navigation {
        let mut state = handles.state;
        state.write().loading = true;
    }
    sent
}

/// Workspace tab gestures take control and use the same runtime input checks as the page.
fn workspace_command(
    app: Signal<AppState>,
    scope: Scope,
    handles: Handles,
    live: Live,
    session: u64,
    command: BrowserCommand,
) {
    let mut state = handles.state;
    if state.peek().busy || viewer::input_queue(handles, &viewer::ticket(handles, &live)).is_none()
    {
        return;
    }
    let page = app
        .peek()
        .workspace
        .get(&scope)
        .and_then(|entry| entry.pending_browser());
    let job = WorkspaceCommand {
        app,
        scope,
        page,
        session,
        command,
    };
    if viewer::send(handles, Job::Workspace(job)) {
        state.write().busy = true;
    }
}

pub(super) struct WorkspaceCommand {
    app: Signal<AppState>,
    scope: Scope,
    page: Option<u64>,
    session: u64,
    command: BrowserCommand,
}

impl WorkspaceCommand {
    pub(super) fn requested(&self) -> bool {
        // Selecting a tab is also part of restoring a workspace.
        !matches!(self.command, BrowserCommand::SelectTab { .. })
    }

    pub(super) async fn run(
        self,
        handles: Handles,
        ticket: &operations::Ticket,
        queue: &viewer::InputQueue,
    ) {
        let requested = self.requested();
        let Self {
            mut app,
            scope,
            page,
            session,
            command,
        } = self;
        let mut state = handles.state;
        let mut frame = handles.frame;
        let profile = state.peek().profile.clone();
        let current = || {
            queue.is_live()
                && viewer::is_current(handles, ticket.generation)
                && scope.current(&app.peek())
        };
        if !current() {
            if queue.is_live() && viewer::is_current(handles, ticket.generation) {
                state.write().busy = false;
            }
            return;
        }
        let result = async {
            let held = {
                let current = state.peek();
                if current
                    .view
                    .as_ref()
                    .is_none_or(|view| view.session != session)
                {
                    return Err(kanto_client::connection::ClientError::StaleContext);
                }
                current.input_lease()
            };
            let lease = match held {
                Some(lease) => lease,
                None => {
                    let view = match operations::session(
                        ticket,
                        profile.clone(),
                        BrowserSessionAction::Control {
                            control: BrowserControl::Take,
                        },
                    )
                    .await?
                    {
                        Ok(view) => view,
                        Err(error) => return Ok(Err(error)),
                    };
                    if !current() || view.session != session {
                        if let Some(lease) = view.input_lease {
                            let _ = operations::session(
                                &ticket,
                                profile.clone(),
                                BrowserSessionAction::Control {
                                    control: BrowserControl::Release { lease },
                                },
                            )
                            .await;
                        }
                        return Err(kanto_client::connection::ClientError::StaleContext);
                    }
                    let lease = view
                        .input_lease
                        .ok_or(kanto_client::connection::ClientError::InvalidResponse)?;
                    let accepted = current() && {
                        let mut shown = state.write();
                        let same_session = shown.same_session(&view);
                        shown.apply_current_view(view, &mut frame.write());
                        same_session
                            && shown.view.as_ref().and_then(|view| view.input_lease) == Some(lease)
                    };
                    if !accepted {
                        viewer::release((*ticket).clone(), profile.clone(), lease).await;
                        return Err(kanto_client::connection::ClientError::StaleContext);
                    }
                    state.write().hold(Some(lease));
                    lease
                }
            };
            operations::session(
                ticket,
                profile.clone(),
                BrowserSessionAction::Input {
                    lease,
                    command: command.clone(),
                },
            )
            .await
        }
        .await;
        if !current() {
            if queue.is_live() && viewer::is_current(handles, ticket.generation) {
                state.write().busy = false;
            }
            return;
        }
        if let Ok(Ok(view)) = &result {
            if !state.peek().same_session(view) {
                state.write().busy = false;
                return;
            }
            if matches!(command, BrowserCommand::NewTab { .. }) {
                if let Some(page) = page {
                    crate::features::workspace::browser_created(
                        &mut app.write(),
                        &scope,
                        page,
                        view,
                    );
                }
            }
            if let BrowserCommand::CloseTab { tab } = command {
                crate::features::workspace::browser_closed(
                    &mut app.write(),
                    &scope,
                    &profile,
                    session,
                    tab,
                );
            }
        }
        if !requested && !matches!(result, Ok(Ok(_))) {
            state.write().sync_failed = Some(command);
        }
        viewer::request_view(handles, ticket.generation, result, requested);
        state.write().busy = false;
    }
}

/// "Ana is waiting for you", or "An agent is waiting for you" when no bot asked.
pub(super) fn waiting_for(bot: Option<&str>) -> String {
    format!("{} is waiting for you", bot.unwrap_or("An agent"))
}

fn take_control(handles: Handles, requested: bool) {
    let mut state = handles.state;
    if !state.peek().can_take() {
        return;
    }
    state.write().busy = true;
    let job = if requested { Job::Take } else { Job::AutoTake };
    if !viewer::send(handles, job) {
        let mut shown = state.write();
        shown.busy = false;
        shown.auto_take_failed |= !requested;
    }
}

fn open_browser(handles: Handles, live: Option<Live>, retry: Signal<u64>) {
    start_browser(handles, live, retry, true);
}

/// A restored tab may start a session, but only an explicit action reports a failure.
fn start_browser(mut handles: Handles, live: Option<Live>, retry: Signal<u64>, requested: bool) {
    let Some(live) = live else {
        return;
    };
    let mut state = handles.state;
    if state.peek().busy {
        return;
    }
    state.write().busy = true;
    let ticket = viewer::ticket(handles, &live);
    let generation = ticket.generation;
    let profile = state.peek().profile.clone();
    spawn(async move {
        let outcome = operations::session(&ticket, profile, BrowserSessionAction::Open).await;
        if !viewer::is_current(handles, generation) {
            return;
        }
        match outcome {
            Ok(Ok(view)) => {
                // Retire old unary reads and their queue before showing the new session.
                viewer::stop(handles, Audio::Off);
                let mut shown = state.write();
                shown.apply_view(view, &mut handles.frame.write());
                shown.auto_open_failed = false;
                if requested {
                    shown.error = None;
                }
                drop(shown);
                // Read the replacement session and attach its stream.
                let mut retry = retry;
                let next = retry.peek().saturating_add(1);
                retry.set(next);
            }
            failure => {
                viewer::request_view(handles, generation, failure, requested);
                let mut shown = state.write();
                shown.auto_open_failed = true;
                shown.busy = false;
            }
        }
    });
}

const GRANT_FAILURE: &str = "Couldn't change agent access";

fn set_grant(mut handles: Handles, live: Option<Live>, grant: BrowserGrant) {
    let Some(live) = live else {
        return;
    };
    let mut state = handles.state;
    {
        let shown = state.peek();
        if shown.busy || shown.saving_grant {
            return;
        }
    }
    {
        let mut shown = state.write();
        shown.busy = true;
        shown.saving_grant = true;
    }
    let ticket = viewer::ticket(handles, &live);
    let generation = ticket.generation;
    let profile = state.peek().profile.clone();
    let app = handles.draft.app;
    spawn(async move {
        let outcome = operations::grant(&ticket, profile.clone(), grant).await;
        if !viewer::is_current(handles, generation) {
            return;
        }
        {
            let mut state = state.write();
            // Workspace commands can resume now that the grant write has settled.
            state.busy = false;
            match outcome {
                Ok(Ok(accepted)) => {
                    if let Some(view) = &mut state.view {
                        view.agent_grant = accepted;
                    }
                    state.error = None;
                }
                Ok(Err(error)) => {
                    state.saving_grant = false;
                    drop(state);
                    // An ended session is handled by sign-in; anything else is this click failing.
                    if viewer::refusal(&error).is_some() {
                        crate::features::notice::show(app, GRANT_FAILURE);
                    }
                    return;
                }
                Err(error) => {
                    state.saving_grant = false;
                    drop(state);
                    if viewer::client_error(&error).is_some() {
                        crate::features::notice::show(app, GRANT_FAILURE);
                    }
                    return;
                }
            }
        }
        let read = operations::session(&ticket, profile, BrowserSessionAction::View).await;
        if !viewer::is_current(handles, generation) {
            return;
        }
        state.write().saving_grant = false;
        if matches!(&read, Err(_) | Ok(Err(_))) && state.peek().error.is_none() {
            crate::features::notice::show(app, "Access was saved. Couldn't refresh the browser.");
        } else {
            viewer::request_view(handles, generation, read, false);
        }
    });
}

/// Live video that takes input, even while its next picture is on the way.
fn input_video(handles: Handles) -> Option<Rc<LiveVideo>> {
    handles
        .video
        .peek()
        .clone()
        .filter(|video| video.input_open())
}

/// Live video, once it shows the page.
fn shown_video(handles: Handles) -> Option<Rc<LiveVideo>> {
    handles
        .video
        .peek()
        .clone()
        .filter(|video| *handles.video_ready.peek() && video.input_open())
}

type PressedPointer = Rc<RefCell<Option<Drag>>>;

struct Drag {
    pointer: i32,
    button: u8,
    point: (f64, f64),
    queued: bool,
    video: std::rc::Weak<LiveVideo>,
}

/// Sends a pointer button over live video. The first press can also take control.
fn pointer_down(handles: Handles, pressed: &PressedPointer, event: &PointerEvent) {
    let Some(video) = shown_video(handles) else {
        return;
    };
    event.prevent_default();
    if pressed
        .borrow()
        .as_ref()
        .is_some_and(|drag| drag.matches(&video))
    {
        return;
    }
    let Some(button) = input::pointer_button(event.trigger_button()) else {
        return;
    };
    let client = event.client_coordinates();
    let Some((x, y)) = video.point((client.x, client.y), false) else {
        return;
    };
    let queued = handles.state.peek().input_lease().is_none();
    if viewer::send_live(
        handles,
        BrowserInputEvent::Button {
            x,
            y,
            button,
            down: true,
        },
    ) {
        *pressed.borrow_mut() = Some(Drag {
            pointer: event.pointer_id(),
            button,
            point: (x, y),
            queued,
            video: Rc::downgrade(&video),
        });
        video.capture_pointer(event.pointer_id());
        // A press is a user gesture, so sound the browser refused earlier can start now.
        video.resume_sound();
    }
}

impl Drag {
    fn matches(&self, video: &Rc<LiveVideo>) -> bool {
        self.video
            .upgrade()
            .is_some_and(|held| Rc::ptr_eq(&held, video))
    }
}

fn pointer_release(
    handles: Handles,
    pressed: &PressedPointer,
    pointer: i32,
    client: Option<(f64, f64)>,
) {
    let mut pressed = pressed.borrow_mut();
    if pressed.as_ref().is_none_or(|drag| drag.pointer != pointer) {
        return;
    }
    let Some(drag) = pressed.take() else {
        return;
    };
    let Some(video) = handles
        .video
        .peek()
        .clone()
        .filter(|video| drag.matches(video))
    else {
        return;
    };
    // A release outside the picture still ends the drag at its edge.
    let (x, y) = client
        .and_then(|client| video.point(client, true))
        .unwrap_or(drag.point);
    let release = BrowserInputEvent::Button {
        x,
        y,
        button: drag.button,
        down: false,
    };
    if drag.queued {
        // A release must not jump ahead of a press still queued behind Take.
        viewer::send(handles, Job::Live(release));
    } else {
        viewer::send_live(handles, release);
    }
}

/// Keys this window sent down over live video, by code, with the key they produced.
type Pressed = Rc<RefCell<HashMap<String, String>>>;

/// Lets go of every key sent down, as when the keyboard leaves the page.
fn release_keys(handles: Handles, pressed: &Pressed) {
    for (code, key) in pressed.borrow_mut().drain() {
        viewer::send_live(
            handles,
            BrowserInputEvent::Key {
                code,
                key,
                down: false,
            },
        );
    }
}

/// Types committed text into the page: on the live channel, and what did not go there as
/// a command.
fn type_live(handles: Handles, text: &str) {
    let rest = kanto_live::input::send_text(text, |event| viewer::send_live(handles, event));
    if !rest.is_empty() {
        act(
            handles,
            BrowserCommand::Type {
                text: rest.to_owned(),
            },
        );
    }
}

/// Sends what the page's text input took (an input method's or a dead key's text, or a
/// paste) and empties it, so a later event never sends it again.
fn commit_typed(handles: Handles, field: Option<Rc<MountedData>>, live: bool) {
    let text = take_typed(field);
    if text.is_empty() {
        return;
    }
    if live {
        type_live(handles, &text);
    } else {
        act(handles, BrowserCommand::Type { text });
    }
}

/// What the page's text input holds; it is emptied.
fn take_typed(field: Option<Rc<MountedData>>) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let input = field
            .as_ref()
            .and_then(|field| field.downcast::<web_sys::Element>())
            .and_then(|element| element.dyn_ref::<web_sys::HtmlTextAreaElement>());
        if let Some(input) = input {
            let text = input.value();
            input.set_value("");
            return text;
        }
    }
    let _ = field;
    String::new()
}

/// Whether focus moves within the page's view, between the surface and its text input.
fn focus_stays(event: &FocusEvent, surface: Option<Rc<MountedData>>) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let other = event
            .downcast::<web_sys::FocusEvent>()
            .and_then(web_sys::FocusEvent::related_target)
            .and_then(|target| target.dyn_into::<web_sys::Node>().ok());
        let surface = surface
            .as_ref()
            .and_then(|surface| surface.downcast::<web_sys::Element>());
        if let (Some(other), Some(surface)) = (other, surface) {
            return surface.contains(Some(&other));
        }
    }
    let _ = (event, surface);
    false
}

/// Switching profile stops the current viewer first, so its lease and audio end here.
fn select_profile(mut handles: Handles, next: String) {
    if !kanto_contracts::browser::valid_profile(&next) || handles.state.peek().profile == next {
        return;
    }
    viewer::stop(handles, Audio::Off);
    let mut state = handles.state;
    let mut shown = state.write();
    shown.profile = next;
    shown.reset_run(&mut handles.frame.write());
}

/// Addresses open web pages; other text searches Google.
fn normalized_url(address: &str) -> Result<String, String> {
    let text = address.trim();
    if text.is_empty() {
        return Err("Enter an address.".into());
    }
    let too_long = || format!("Address exceeds {MAX_URL} bytes.");
    if text.len() > MAX_URL {
        return Err(too_long());
    }

    // A hostname with a port also looks like a scheme to the URL parser.
    let host = (!text.contains("://") && !text.contains(char::is_whitespace))
        .then(|| url::Url::parse(&format!("https://{text}")).ok())
        .flatten()
        .filter(|url| url.username().is_empty() && url.password().is_none());
    let bare = host.and_then(|url| match url.host()? {
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => url::Url::parse(&format!("http://{text}")).ok(),
        url::Host::Domain(name) if name == "localhost" => {
            url::Url::parse(&format!("http://{text}")).ok()
        }
        url::Host::Domain(name) if name.contains('.') => Some(url),
        _ => None,
    });
    let explicit_address = text.split_once(':').is_some_and(|(prefix, rest)| {
        rest.starts_with("//")
            && prefix.starts_with(|c: char| c.is_ascii_alphabetic())
            && prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c))
    });
    let url = if let Some(url) = bare {
        url.to_string()
    } else {
        match url::Url::parse(text) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => url.to_string(),
            Ok(url) if !url.cannot_be_a_base() || explicit_non_web_address(&url, text) => {
                return Err("Use an http or https address.".into());
            }
            Err(_) if explicit_address => return Err("Enter a valid web address.".into()),
            _ => {
                let query: String = text
                    .bytes()
                    .map(|byte| {
                        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                            char::from(byte).to_string()
                        } else {
                            format!("%{byte:02X}")
                        }
                    })
                    .collect();
                format!("https://www.google.com/search?q={query}")
            }
        }
    };
    if url.len() > MAX_URL {
        return Err(too_long());
    }
    Ok(url)
}

// The URL parser also accepts opaque strings such as "rust: enums".
fn explicit_non_web_address(url: &url::Url, text: &str) -> bool {
    matches!(
        url.scheme(),
        "about"
            | "blob"
            | "data"
            | "file"
            | "javascript"
            | "magnet"
            | "mailto"
            | "sms"
            | "ssh"
            | "tel"
            | "urn"
            | "view-source"
    ) && text
        .split_once(':')
        .is_some_and(|(_, rest)| !rest.is_empty() && !rest.starts_with(char::is_whitespace))
}

fn address_url(
    address: &str,
    mut error: Signal<Option<crate::features::errors::Error>>,
) -> Option<String> {
    match normalized_url(address) {
        Ok(url) => {
            error.set(None);
            Some(url)
        }
        Err(message) => {
            error.set(Some(message.into()));
            None
        }
    }
}

fn navigate(
    handles: Handles,
    address: &str,
    error: Signal<Option<crate::features::errors::Error>>,
) {
    if let Some(url) = address_url(address, error) {
        navigate_url(handles, url, None);
    }
}

fn navigate_url(handles: Handles, url: String, page: Option<(u64, u32)>) {
    let lease = handles.state.peek().input_lease();
    let Some(lease) = lease else {
        crate::features::notice::show(handles.draft.app, "Take control to open an address.");
        return;
    };
    let job = Job::Navigate {
        lease,
        url: url.clone(),
        page,
    };
    if viewer::send(handles, job) {
        let mut state = handles.state;
        let mut shown = state.write();
        shown.loading = true;
        shown.busy = true;
        shown.address_edited = false;
        // A browser that just started cleared the typed address.
        if shown.address.is_empty() {
            shown.address = url;
        }
    }
}

/// True only after this workspace page has its own selected runtime tab.
fn navigation_ready(desktop: bool, selected: Option<u32>, target: Option<u32>, busy: bool) -> bool {
    !busy && (!desktop || selected.is_some_and(|selected| target == Some(selected)))
}

/// Types the composed text into the page's focused field. The draft stays until the runtime
/// accepts exactly this text, so a refusal or a lost lease never discards what was written.
fn send_text(handles: Handles) {
    let mut state = handles.state;
    let draft = handles.draft;
    let Some(draft) = draft.get(&draft.app.peek()).cloned() else {
        return;
    };
    let shown = state.peek();
    if !*handles.visible.peek() || shown.busy || !viewer::draft_matches_active_page(&shown, &draft)
    {
        return;
    }
    let lease = shown.input_lease();
    drop(shown);
    let Some(lease) = lease else {
        crate::features::notice::show(handles.draft.app, "Take control to type into the page.");
        return;
    };
    let command = BrowserCommand::Type {
        text: draft.text.clone(),
    };
    if command.validate().is_err() {
        crate::features::notice::show(handles.draft.app, "The text is too long to send at once.");
        return;
    }
    if viewer::send(handles, Job::PageText { lease, draft }) {
        state.write().busy = true;
    }
}

/// Status is shown only when it changes what the person can do.
fn status_text(shown: &State, connected: bool) -> Option<&'static str> {
    if !connected {
        Some("Not connected.")
    } else if shown.link == Link::Connecting {
        Some("Connecting…")
    } else if shown.link == Link::Lost {
        Some("Connection ended.")
    } else if shown.held.is_some() && shown.input_lease().is_some() {
        None
    } else if shown.held_elsewhere() {
        Some("Control is in another tab or device. Open Browser to take control here.")
    } else if shown.running() && shown.link == Link::Live && !shown.can_auto_take() && !shown.busy {
        Some("The agent can use this browser. Open Browser to take control.")
    } else {
        None
    }
}

/// What the agent may do with this profile's browser, as the owner chooses it.
const GRANTS: [(BrowserGrant, &str); 3] = [
    (BrowserGrant::None, "Off"),
    (BrowserGrant::ReadOnly, "Watch"),
    (BrowserGrant::Full, "Use"),
];

/// Shown where the picture goes while no browser runs. A running page is never covered:
/// its area stays plain until the first picture, as in a browser. When an error already
/// says why the browser is not running, that error is the only message.
fn picture_hint(running: bool, error: bool) -> Option<&'static str> {
    if running {
        None
    } else if error {
        None
    } else {
        Some("Start the browser to see it here.")
    }
}

/// A tab shows its title, or its address while the page has no title yet.
fn tab_label(title: &str, url: &str) -> String {
    if url.is_empty() || url == "about:blank" {
        "New tab".to_owned()
    } else if title.trim().is_empty() {
        url.to_owned()
    } else {
        title.to_owned()
    }
}

#[component]
pub(crate) fn BrowserPane(
    app: Signal<AppState>,
    scope: Scope,
    pane: u64,
    tab: u64,
    active: bool,
    #[props(default)] phone: bool,
    #[props(default)] desktop: bool,
) -> Element {
    let mut controls = use_signal(|| false);
    let mut settings = use_signal(|| false);
    let settings_gate = crate::components::mobile::sheet::use_sheet_gate();
    crate::features::back::use_back_handler(move || {
        if !phone || !active || !controls() {
            return false;
        }
        controls.set(false);
        true
    });
    let mut pending_address = use_signal(|| None::<(u64, String)>);
    let mut address_error = use_signal(|| None::<crate::features::errors::Error>);
    // The phone's address pill: the site and its address at rest; tap it to type.
    let mut editing = use_signal(|| false);
    let mut address_mount = use_signal(|| None::<Rc<MountedData>>);
    let phone_web = try_use_context::<crate::features::workspace::PhoneWeb>().filter(|_| phone);
    let mut control_requested = use_signal(|| false);
    let endpoint = crate::features::session::current_endpoint();
    let sessions = use_hook(|| Rc::new(Sessions::default()));
    let draft = viewer::PageText { app, pane, tab };
    let mut retained_profile = if desktop {
        None
    } else {
        draft
            .get(&app.peek())
            .map(|draft| draft.target.profile.clone())
    };
    let mut restore_page = use_signal(|| retained_profile.is_some());
    retained_profile = retained_profile.or_else(|| {
        app.peek()
            .workspace
            .get(&scope)
            .and_then(|entry| entry.tab(if desktop { entry.active } else { tab }))
            .and_then(|tab| tab.browser.binding.as_ref())
            .map(|binding| binding.profile.clone())
    });
    let mut initial_profile_pending = use_signal(|| retained_profile.is_none());
    let mut roster = use_signal(|| None::<BrowserProfiles>);
    let state = use_signal(|| {
        State::for_profile(retained_profile.unwrap_or_else(|| DEFAULT_PROFILE.to_owned()))
    });
    let frame = use_signal(|| None);
    let generation = use_signal(|| 0_u64);
    let surface_mount = use_signal(|| None::<Rc<MountedData>>);
    let video = use_signal(|| None::<Rc<LiveVideo>>);
    let video_element = use_signal(|| None::<Rc<MountedData>>);
    let video_ready = use_signal(|| false);
    let painted = use_signal(|| None::<(u64, u32)>);
    let snapshots = use_signal(std::collections::HashMap::new);
    let pressed: Pressed = use_hook(Pressed::default);
    let pressed_pointer: PressedPointer = use_hook(PressedPointer::default);
    // The page's text input in the surface, and whether an input method composes in it.
    let mut typed_mount = use_signal(|| None::<Rc<MountedData>>);
    let composing: Rc<Cell<bool>> = use_hook(Rc::default);
    let run = use_signal(|| None::<viewer::Run>);
    let retry = use_signal(|| 0_u64);
    let visible = use_signal(|| active);
    let handles = Handles {
        visible,
        state,
        frame,
        surface: surface_mount,
        video,
        video_element,
        video_ready,
        painted,
        snapshots,
        generation,
        run,
        draft,
    };
    use_drop(move || viewer::stop(handles, Audio::Off));
    // Leader then B, F or R on the website tab the panel shows.
    let panel_keys = crate::features::workspace::panel_keys::use_listener();
    if active {
        panel_keys.listen(move |key| {
            use crate::features::workspace::panel_keys::PanelKey;
            let key = match key {
                PanelKey::Back => "Alt+ArrowLeft",
                PanelKey::Forward => "Alt+ArrowRight",
                PanelKey::Reload => "F5",
                _ => return,
            };
            act(handles, BrowserCommand::Press { key: key.into() });
        });
    }
    // Hiding the pane pauses pictures, not its connection or sound.
    let scope_current = scope.current(&app.read())
        && (!desktop
            || app
                .read()
                .workspace
                .get(&scope)
                .is_some_and(|entry| entry.keeps_browser()));
    use_effect(use_reactive!(|active| viewer::set_visible(handles, active)));
    let live = if scope_current {
        let identity = Identity::capture(&app.read());
        sessions.client(&endpoint, &scope, &identity).ok().map(Live)
    } else {
        None
    };
    let roster_live = live.clone();
    let roster_scope = scope.clone();
    let browser_menu = settings() || controls();
    use_effect(use_reactive!(|roster_live, browser_menu, roster_scope| {
        let _ = browser_menu;
        let Some(live) = roster_live else {
            return;
        };
        let identity = Identity::capture(&app.peek());
        spawn(async move {
            let result = live.0.connection().browser_profiles().await;
            let current = app.peek();
            if !roster_scope.current(&current) || Identity::capture(&current) != identity {
                return;
            }
            drop(current);
            if let Ok(Ok(saved)) = result {
                if *initial_profile_pending.peek() {
                    select_profile(handles, saved.default_profile.clone());
                }
                if roster
                    .peek()
                    .as_ref()
                    .is_none_or(|known| known.revision <= saved.revision)
                {
                    roster.set(Some(saved));
                }
            }
            initial_profile_pending.set(false);
        });
    }));
    let live = live.filter(|_| !initial_profile_pending());
    let profile = state.read().profile.clone();
    let retry_now = retry();
    let effect_live = live.clone();
    let effect_profile = profile.clone();
    let selected_binding = app
        .read()
        .workspace
        .get(&scope)
        .and_then(|entry| entry.tab(entry.active))
        .and_then(|tab| tab.browser.binding.clone());
    let target = if desktop {
        selected_binding
            .as_ref()
            .map(|binding| (binding.session, binding.tab))
    } else {
        None
    };
    use_effect(use_reactive!(|(effect_live, effect_profile, retry_now)| {
        let _ = retry_now;
        viewer::stop(handles, Audio::Off);
        if let Some(effect_live) = effect_live {
            viewer::start(
                handles,
                effect_live.0,
                effect_profile,
                target.map(|(_, id)| id),
                desktop,
            );
        }
    }));

    use_effect(use_reactive!(|target| {
        if let Some((_, id)) = target {
            viewer::set_target(handles, id);
        }
    }));

    // Some(true) once another page took the browser from this one.
    let mut elsewhere = use_signal(|| None::<bool>);
    let mut take_over = use_signal(|| false);
    let mut panel_size = use_signal(|| None::<(u32, u32)>);
    let resize = use_memo(move || {
        let shown = state.read();
        (
            panel_size(),
            shown.link == Link::Live && shown.running(),
            shown
                .view
                .as_ref()
                .map(|view| (view.viewport_width, view.viewport_height)),
        )
    });
    use_resource(move || {
        let (size, running, current) = resize();
        async move {
            if let (Some((width, height)), true) = (size, running) {
                if current == Some((width, height)) {
                    return;
                }
                futures_timer::Delay::new(std::time::Duration::from_millis(250)).await;
                // Only the page using the browser fits it to its panel.
                let shown = handles.state.peek();
                if shown.link != Link::Live || (shown.used_elsewhere() && !*take_over.peek()) {
                    return;
                }
                drop(shown);
                viewer::send(handles, Job::Resize { width, height });
            }
        }
    });

    // Pages of one owner share each browser, and one page uses it at a time. A panel takes
    // a free browser; when another page or device holds it, the panel asks before taking it.
    // A page that loses it stops watching, so it neither steers the browser nor plays sound.
    // A new chat claims nothing until it is created; using the page still takes it.
    let claims = scope.chat_id != 0;
    use_effect(use_reactive!(|claims| {
        let shown = state.read();
        if !desktop || shown.link != Link::Live || !shown.running() {
            return;
        }
        if shown.input_lease().is_some() {
            if *take_over.peek() {
                take_over.set(false);
            }
            if elsewhere.peek().is_some() {
                elsewhere.set(None);
            }
            return;
        }
        if shown.used_elsewhere() && !take_over() {
            let taken = !shown.own_leases.is_empty();
            drop(shown);
            elsewhere.set(Some(taken));
            viewer::stop(handles, Audio::Off);
            return;
        }
        let free = claims && shown.grant() != Some(BrowserGrant::Full) && !shown.used_elsewhere();
        let requested = take_over();
        if shown.can_take()
            && shown.error.is_none()
            && (requested || (free && !shown.auto_take_failed))
        {
            drop(shown);
            take_control(handles, requested);
        }
    }));

    let sync = use_memo(move || {
        let shown = state.read();
        (
            shown.profile.clone(),
            shown.view.clone(),
            shown.busy || shown.saving_grant,
            shown.session_missing,
            shown.error.is_some(),
            shown.auto_open_failed,
            shown.used_elsewhere(),
            shown.link,
            shown.sync_failed.clone(),
        )
    });
    let sync_scope = scope.clone();
    let workspace = use_memo(use_reactive!(|sync_scope| {
        let state = app.read();
        sync_scope
            .current(&state)
            .then(|| state.workspace.get(&sync_scope).cloned())
            .flatten()
    }));
    let sync_live = live.clone();
    use_effect(use_reactive!(|active, desktop, sync_scope, sync_live| {
        let (profile, view, busy, loaded, failed, open_failed, elsewhere, link, sync_failed) =
            sync();
        if !desktop || busy || !sync_scope.current(&app.peek()) {
            return;
        }
        let Some(entry) = workspace() else {
            return;
        };
        if let Some(binding) = entry.browser_closed.first().or_else(|| {
            entry
                .tab(entry.active)
                .and_then(|tab| tab.browser.binding.as_ref())
        }) {
            if binding.profile != profile {
                select_profile(handles, binding.profile.clone());
                return;
            }
        }
        let Some(view) = view
            .as_ref()
            .filter(|view| view.phase == kanto_contracts::browser::BrowserPhase::Running)
        else {
            if loaded {
                crate::features::workspace::browser_missing(app, &sync_scope, &profile);
            }
            if !failed
                && !open_failed
                && loaded
                && entry.tabs.iter().any(|tab| {
                    tab.tool == crate::features::workspace::Tool::Browser
                        && tab.visited
                        && tab.browser.binding.is_none()
                        && tab.page_text.is_none()
                })
            {
                start_browser(handles, sync_live.clone(), retry, false);
            }
            return;
        };
        let command = crate::features::workspace::sync_browser(app, &sync_scope, view, active);
        let mine = !elsewhere || *take_over.peek();
        if mine && link == Link::Live && !failed {
            if let (Some(command), Some(live)) = (command, sync_live) {
                if sync_failed.as_ref() != Some(&command) {
                    workspace_command(app, sync_scope, handles, live, view.session, command);
                }
            }
        }
    }));

    // Restore the page once on remount, after control is available. Later tab
    // changes are intentional and must not be undone by a pending draft.
    use_effect(use_reactive!(|active, desktop| {
        if desktop || !active || !*restore_page.peek() {
            return;
        }
        let app = app.read();
        let Some(draft) = draft.get(&app) else {
            restore_page.set(false);
            return;
        };
        let shown = state.read();
        if shown.busy || shown.input_lease().is_none() {
            return;
        }
        let target = &draft.target;
        let select = shown.view.as_ref().is_some_and(|view| {
            view.profile == target.profile
                && view.session == target.session
                && view
                    .tabs
                    .iter()
                    .any(|tab| tab.id == target.tab && !tab.active && tab.url == draft.url)
        });
        let tab = target.tab;
        drop(shown);
        drop(app);
        if !select || act(handles, BrowserCommand::SelectTab { tab }) {
            restore_page.set(false);
        }
    }));

    let mut surface_mount = surface_mount;
    let mut composer_mount = use_signal(|| None::<Rc<MountedData>>);
    // Who asked you to take over (a CAPTCHA, a sign-in): kept while you hold the
    // browser, so the bar still says who you hand it back to.
    let mut waited = use_signal(|| None::<BrowserTakeoverRequest>);
    use_effect(move || {
        let shown = state.read();
        let asking = shown
            .view
            .as_ref()
            .and_then(|view| view.waiting_for_you.clone());
        let next = match asking {
            Some(asking) => Some(asking),
            None if shown.busy || shown.input_lease().is_some() => waited.peek().clone(),
            None => None,
        };
        drop(shown);
        if *waited.peek() != next {
            waited.set(next);
        }
    });

    let shown = state.read();
    let frame = frame.read();
    let view = shown.view.clone();
    let running = shown.running();
    let start_failed = shown.auto_open_failed;
    let link = shown.link;
    let lease = shown.input_lease();
    let grant = shown.grant();
    let busy = shown.busy || shown.saving_grant;
    // While the agent may drive this browser: a quiet line while it works, and
    // Hand back while you hold it.
    let agent_using = running
        && grant.is_some_and(|grant| grant != BrowserGrant::None)
        && view.as_ref().is_some_and(|view| view.agent_busy);
    let waiting = waited().filter(|_| running);
    let waiting_text = waiting.as_ref().map(|asked| {
        let state = app.read();
        waiting_for(
            asked
                .bot_id
                .as_deref()
                .and_then(|id| state.bots.by_id(id))
                .map(|bot| bot.name.as_str()),
        )
    });
    let hand_back =
        running && lease.is_some() && (grant == Some(BrowserGrant::Full) || waiting.is_some());
    let take_for_them = waiting.is_some() && lease.is_none() && shown.can_take();
    let using_text = agent_using.then(|| {
        let state = app.read();
        crate::features::conversations::botchat::of(&state)
            .and_then(|chat| state.bots.by_id(chat.speaker()).map(|bot| bot.name.clone()))
            .map_or_else(
                || "An agent is using it".to_owned(),
                |name| format!("{name} is using it"),
            )
    });
    let following = !desktop
        || target.is_some_and(|(session, id)| {
            shown.target == Some(id)
                && shown
                    .view
                    .as_ref()
                    .is_some_and(|view| view.session == session)
        });
    let live_video = following && link == Link::Live && video_ready();
    let pending = pending_address().filter(|(owner, _)| *owner == tab);
    let waiting = desktop && (!following || (!live_video && frame.is_none()));
    let loading = shown.error.is_none()
        && (waiting
            || shown.loading
            || view.as_ref().is_some_and(|view| {
                view.tabs
                    .iter()
                    .any(|tab| shown.target.map_or(tab.active, |id| tab.id == id) && tab.loading)
            })
            || pending.is_some()
            || (busy && !running)
            || (running && frame.is_none() && !live_video));
    let validation = address_error();
    let invalid_address = validation.is_some();
    let error = validation.or_else(|| shown.error.clone());
    // The desktop panel reconnects silently; the page area never says it is connecting.
    let status = status_text(&shown, endpoint.is_ok())
        .filter(|_| !desktop || !matches!(shown.link, Link::Connecting | Link::Lost));
    let needs_take = lease.is_none() && !shown.can_auto_take() && shown.can_take();
    let still = frame
        .as_ref()
        .filter(|frame| following && !live_video && (!desktop || shown.target == Some(frame.tab)));
    let frame_src = still.map(|frame| format!("data:image/jpeg;base64,{}", frame.data));
    // The canvas keeps the last picture of its page through decoder resets and loads; it
    // hides only for another page, which shows its own last picture until it draws.
    let page_now = viewer::shown_page(&shown);
    let canvas_current = page_now.is_some() && painted() == page_now;
    let snapshot_src = page_now
        .filter(|_| desktop && !canvas_current && frame_src.is_none())
        .and_then(|page| snapshots.read().get(&page).cloned());
    let tabs: Vec<(u32, String, bool)> = view
        .as_ref()
        .map(|view| {
            view.tabs
                .iter()
                .map(|tab| (tab.id, tab_label(&tab.title, &tab.url), tab.active))
                .collect()
        })
        .unwrap_or_default();
    let has_tabs = !tabs.is_empty();
    // A page asked for replaces the start tiles at once, even while the browser starts.
    let opening = pending.is_some() || shown.loading;
    let selected_tab = selected_binding.as_ref().and_then(|binding| {
        view.as_ref()
            .and_then(|view| view.tabs.iter().find(|tab| tab.id == binding.tab))
    });
    let navigating = opening || selected_tab.is_some_and(|tab| tab.loading);
    // Like a browser's new tab page, the tiles stay until the asked page draws instead of a
    // blank picture or a placeholder; only a browser still starting says so instead.
    let blank_page = desktop
        && (running || !opening)
        && (selected_tab.is_none_or(|tab| tab.url.is_empty() || tab.url == "about:blank")
            || (navigating && !canvas_current && frame_src.is_none() && snapshot_src.is_none()));
    let elsewhere_now = elsewhere();
    let loading = loading && (!blank_page || navigating) && elsewhere_now.is_none();
    // As in a browser, a loading page turns Reload into Stop.
    let page_loading = elsewhere_now.is_none()
        && shown.error.is_none()
        && (opening
            || view.as_ref().is_some_and(|view| {
                view.tabs
                    .iter()
                    .any(|tab| shown.target.map_or(tab.active, |id| tab.id == id) && tab.loading)
            }));
    // A new page has no address yet; never show the previous page's. Starting the browser
    // clears the typed address, so the one asked for shows until its tab reports one.
    let address = if let Some((_, asked)) = pending
        .as_ref()
        .filter(|_| shown.address.is_empty() || shown.address == "about:blank")
    {
        asked.clone()
    } else if shown.address == "about:blank" || (blank_page && !navigating && !shown.address_edited)
    {
        String::new()
    } else {
        shown.address.clone()
    };
    let keyboard = desktop && (frame_src.is_some() || live_video || canvas_current) && !blank_page;
    let draft_state = app.read();
    let page_draft = draft.get(&draft_state);
    let draft_text = if desktop {
        String::new()
    } else {
        page_draft.map_or_else(String::new, |draft| draft.text.clone())
    };
    let has_draft = page_draft.is_some();
    let draft_matches =
        page_draft.is_some_and(|draft| viewer::draft_matches_active_page(&shown, draft));
    let can_edit = active
        && !busy
        && !draft_state.chat.conversation_pending
        && if has_draft {
            draft_matches
        } else {
            running
                && view
                    .as_ref()
                    .is_some_and(|view| view.tabs.iter().any(|tab| tab.active))
        };
    drop(draft_state);
    let keyboard_available = running || has_draft;
    let can_act = lease.is_some();
    let can_send = active && can_act && !busy && draft_matches;
    let picture_hint = picture_hint(running, shown.error.is_some());
    let still_click = if !blank_page && elsewhere_now.is_none() {
        still.and_then(|frame| {
            let page = shown.active_page()?;
            (page.1 == frame.tab).then(|| (page, frame.size()))
        })
    } else {
        None
    };
    drop(frame);
    drop(shown);
    // Only the exact, still-visible pane/tab may consume a bottom-bar action.
    use_effect(use_reactive!(|active,
                              can_act,
                              keyboard_available,
                              needs_take,
                              scope_current| {
        let Some(mut web) = phone_web else { return };
        if active && scope_current {
            let menu = Some(PhoneWebMenu {
                pane,
                tab,
                running: keyboard_available,
                needs_take,
            });
            if *web.menu.peek() != menu {
                web.menu.set(menu);
            }
            let ready = can_act.then_some((pane, tab));
            if *web.ready.peek() != ready {
                web.ready.set(ready);
            }
        } else {
            if web
                .menu
                .peek()
                .is_some_and(|menu| (menu.pane, menu.tab) == (pane, tab))
            {
                web.menu.set(None);
            }
            if *web.ready.peek() == Some((pane, tab)) {
                web.ready.set(None);
            }
            controls.set(false);
            settings.set(false);
        }
    }));
    use_effect({
        let scope = scope.clone();
        move || {
            let Some(mut web) = phone_web else { return };
            let Some((asked_pane, asked_tab, action)) = (web.asked)() else {
                return;
            };
            if (asked_pane, asked_tab) != (pane, tab) {
                return;
            }
            web.asked.set(None);
            let app_state = app.peek();
            if !*handles.visible.peek()
                || !scope.current(&app_state)
                || !app_state.workspace.get(&scope).is_some_and(|entry| {
                    entry.open
                        && entry.id == pane
                        && entry.active == tab
                        && entry.tool() == Some(crate::features::workspace::Tool::Browser)
                })
            {
                return;
            }
            match action {
                PhoneWebAction::Back | PhoneWebAction::Forward => {
                    act(
                        handles,
                        BrowserCommand::Press {
                            key: if action == PhoneWebAction::Forward {
                                "Alt+ArrowRight"
                            } else {
                                "Alt+ArrowLeft"
                            }
                            .into(),
                        },
                    );
                }
                PhoneWebAction::Keyboard => {
                    if handles.state.peek().running() || handles.draft.get(&app_state).is_some() {
                        controls.toggle();
                    }
                }
                PhoneWebAction::Settings => {
                    settings.set(true);
                    crate::primitives::focus::request(&format!(
                        "phone-browser-settings-{pane}-{tab}"
                    ));
                }
                PhoneWebAction::TakeControl => take_control(handles, true),
            }
        }
    });
    use_drop(move || {
        if let Some(mut web) = phone_web {
            if web
                .asked
                .peek()
                .is_some_and(|(asked_pane, asked_tab, _)| (asked_pane, asked_tab) == (pane, tab))
            {
                web.asked.set(None);
            }
            if *web.ready.peek() == Some((pane, tab)) {
                web.ready.set(None);
            }
            if web
                .menu
                .peek()
                .is_some_and(|menu| (menu.pane, menu.tab) == (pane, tab))
            {
                web.menu.set(None);
            }
        }
    });
    // The phone's address pill shows the page on screen (the workspace tab
    // already takes its name from the same view).
    let page = view
        .as_ref()
        .and_then(|view| view.tabs.iter().find(|tab| tab.active))
        .map(|tab| (tab.url.clone(), tab.icon.clone()));
    let page_url = page
        .as_ref()
        .map(|(url, _)| url.clone())
        .filter(|url| !url.is_empty() && url != "about:blank")
        .unwrap_or_default();
    let page_icon = page.and_then(|(_, icon)| icon);
    let recent = try_use_context::<recent::Store>();
    let recent_key = (phone && scope_current).then(|| recent::Key {
        machine: scope.runtime_id.clone(),
        principal: scope.principal_id.clone(),
        profile: profile.clone(),
    });
    let recent_pages = recent
        .zip(recent_key.as_ref())
        .map(|(store, key)| store.pages(key))
        .unwrap_or_default();
    let visit_live = live.clone();
    let visit_key = recent_key.clone();
    let visit_url = view
        .as_ref()
        .filter(|view| view.phase == kanto_contracts::browser::BrowserPhase::Running)
        .and_then(|view| view.tabs.iter().find(|tab| tab.active && !tab.loading))
        .map(|tab| tab.url.clone());
    use_effect(use_reactive!(|active, visit_live, visit_key, visit_url| {
        if !active {
            return;
        }
        let (Some(store), Some(key), Some(url), Some(live)) =
            (recent, visit_key, visit_url, visit_live)
        else {
            return;
        };
        if viewer::follows(handles, &live, &key.profile) && handles.state.read().error.is_none() {
            store.remember(key, url);
        }
    }));
    let phone_blank =
        phone && page_url.is_empty() && pending.is_none() && (address.is_empty() || !opening);
    // As in a browser, the shown page has the keyboard, unless a text field elsewhere has it.
    use_effect(use_reactive!(|active, keyboard, can_act| {
        if !(active && keyboard && can_act) || crate::primitives::focus::current().editable() {
            return;
        }
        if let Some(surface) = surface_mount.peek().clone() {
            spawn(async move {
                let _ = surface.set_focus(true).await;
            });
        }
    }));

    let navigation_owner = (
        Identity::capture(&app.read()),
        scope.clone(),
        profile.clone(),
        active,
    );
    use_effect(use_reactive!(|navigation_owner| {
        let _ = navigation_owner;
        address_error.set(None);
        pending_address.set(None);
        control_requested.set(false);
    }));
    let pending_profile = profile.clone();
    let pending_scope = scope.clone();
    use_effect(use_reactive!(|active,
                              pending_profile,
                              pending_scope,
                              tab,
                              target| {
        let shown = handles.state.read();
        if !active || shown.profile != pending_profile || shown.error.is_some() {
            pending_address.set(None);
            control_requested.set(false);
            return;
        }
        let Some((owner, address)) = pending_address() else {
            return;
        };
        if owner != tab {
            control_requested.set(false);
            return;
        }
        // Creation and selection must finish before navigating this workspace page.
        if !navigation_ready(desktop, target.map(|(_, id)| id), shown.target, shown.busy) {
            return;
        }
        if desktop {
            let state = app.peek();
            let selected = state
                .workspace
                .get(&pending_scope)
                .filter(|entry| entry.active == owner)
                .and_then(|entry| entry.tab(owner)?.browser.binding.as_ref());
            if !pending_scope.current(&state)
                || !selected.is_some_and(|binding| {
                    binding.profile == shown.profile
                        && target == Some((binding.session, binding.tab))
                        && shown.active_page() == target
                })
            {
                return;
            }
        }
        let can_navigate = shown.input_lease().is_some();
        let can_take = shown.can_take() && (!shown.used_elsewhere() || take_over());
        drop(shown);
        if can_navigate {
            pending_address.set(None);
            control_requested.set(false);
            navigate_url(handles, address, target);
        } else if can_take && !control_requested() {
            control_requested.set(true);
            take_control(handles, true);
        }
    }));
    let live_for_address = live.clone();
    let live_for_grant = live.clone();
    let retry_signal = retry;
    let connected = live.is_some();
    let menu_live = live.clone();
    let profile_options = roster().map(|saved| saved.profiles).unwrap_or_default();
    let profiles_disabled = busy || (!desktop && has_draft) || profile_options.is_empty();
    let shown_as_option = profile_options.iter().any(|option| option.id == profile);
    let menu_content = rsx! {
            div { class: "kanto-browser-menu",
                div { class: "kanto-browser-menu-row",
                    span { "Profile" }
                    select {
                        class: "kanto-browser-profile",
                        aria_label: "Browser profile",
                        disabled: profiles_disabled,
                        onchange: { let scope = scope.clone(); move |event: FormEvent| {
                            let id = event.value();
                            if (!desktop && handles.draft.get(&app.peek()).is_some())
                                || !roster.peek().as_ref().is_some_and(|profiles| profiles.profiles.iter().any(|p| p.id == id)) { return; }
                            if desktop {
                                let mut app = app;
                                if app.write().workspace.add(&scope, crate::features::workspace::Tool::Browser).is_none() { return; }
                            }
                            select_profile(handles, id);
                        } },
                        if !shown_as_option {
                            option { value: "{profile}", selected: true, disabled: true, {profile_name(&profile)} }
                        }
                        for option in profile_options {
                            option { key: "{option.id}", value: "{option.id}", selected: option.id == profile, {profile_name(&option.name)} }
                        }
                    }
                }
                div { class: "kanto-browser-menu-row",
                    span { "Agent access" }
                    div { class: "kanto-browser-grant", role: "group", aria_label: "Agent access",
                        for (value, label) in GRANTS {
                            {
                                let live_grant = live_for_grant.clone();
                                rsx! {
                                    button { key: "{label}", r#type: "button", aria_label: "Agent access: {label}",
                                        aria_pressed: (grant == Some(value)).to_string(),
                                        disabled: busy || menu_live.is_none() || view.is_none(),
                                        onclick: move |_| set_grant(handles, live_grant.clone(), value),
                                        "{label}"
                                    }
                                }
                            }
                        }
                    }
                }
                if !phone && needs_take {
                    button { class: "kanto-browser-button primary", r#type: "button",
                        onclick: move |_| take_control(handles, true), "Take control"
                    }
                }
                if phone && !running {
                    button { class: "kanto-browser-button primary", r#type: "button", disabled: busy || menu_live.is_none(),
                        onclick: { let live = live.clone(); move |_| open_browser(handles, live.clone(), retry_signal) },
                        "Start browser"
                    }
                }
                if link == Link::Lost || (menu_live.is_some() && !running && view.is_some()) {
                    button { class: "kanto-browser-button primary", r#type: "button", disabled: busy || menu_live.is_none(),
                        onclick: move |_| {
                            let mut retry = retry_signal;
                            let next = retry.peek().saturating_add(1);
                            retry.set(next);
                        },
                        if link == Link::Lost { "Reconnect" } else { "Refresh" }
                    }
                }
            }
    };
    // The ad blocker's shield for the site the active tab shows.
    let shield = if desktop {
        let state = handles.state.read();
        state.view.as_ref().and_then(|view| {
            let tab = view.tabs.iter().find(|tab| tab.active)?;
            let site = kanto_contracts::browser::adblock_site(&tab.url)?;
            Some((site, view.profile.clone(), view.session, tab.id))
        })
    } else {
        None
    };
    let actions = rsx! {
        div { class: "kanto-browser-actions",
            details { class: "kanto-browser-preferences",
                summary { aria_label: "Browser settings", title: "Browser settings",
                    svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "currentColor", "aria-hidden": "true",
                        circle { cx: "5", cy: "12", r: "1.7" } circle { cx: "12", cy: "12", r: "1.7" } circle { cx: "19", cy: "12", r: "1.7" }
                    }
                }
                {menu_content.clone()}
            }
        }
    };
    rsx! {
        style { {include_str!("style.css")} }
        div { class: "kanto-browser", id: "browser-{pane}-{tab}", "data-phone": phone.to_string(), "data-desktop": desktop.to_string(),
            if let Some(error) = error {
                if matches!(error.action, crate::features::errors::Action::Reload | crate::features::errors::Action::SignIn) {
                    p { class: "text-xs text-kanto-danger", role: "alert", "{error.message}" }
                } else {
                    crate::features::errors::ErrorDialog { error,
                        on_close: move |_| {
                            if invalid_address { address_error.set(None); }
                            else { let mut state = handles.state; state.write().error = None; }
                        },
                        on_retry: { let live = live.clone(); move |_| {
                            if invalid_address { return; }
                            if !handles.state.peek().running() { open_browser(handles, live.clone(), retry_signal); }
                            else if handles.state.peek().link == Link::Lost {
                                let mut retry = retry_signal; let next = retry.peek().saturating_add(1); retry.set(next);
                            } else {
                                let address = handles.state.peek().address.clone();
                                if desktop || phone {
                                    if let Some(url) = address_url(&address, address_error) {
                                        pending_address.set(Some((tab, url)));
                                        control_requested.set(false);
                                    }
                                } else { navigate(handles, &address, address_error); }
                            }
                        } },
                }
                }
            }
            if phone {
                div { class: "phone-tool-top phone-address",
                    div { class: "phone-address-pill", "data-editing": editing().to_string(),
                        span { class: "phone-address-site", aria_hidden: "true",
                            if editing() || page_url.is_empty() {
                                svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                    path { d: "m21 21-4.34-4.34" } circle { cx: "11", cy: "11", r: "8" }
                                }
                            } else if let Some(icon) = page_icon.clone() {
                                img { class: "phone-site-icon", src: "{icon}", alt: "" }
                            } else {
                                svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                    circle { cx: "12", cy: "12", r: "10" }
                                    path { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }
                                    path { d: "M2 12h20" }
                                }
                            }
                        }
                        input {
                            class: "phone-address-input",
                            r#type: "text",
                            aria_label: "Search or enter address",
                            placeholder: "Search or enter address",
                            value: if editing() { address.clone() } else { crate::features::workspace::shown_url(&address).to_owned() },
                            spellcheck: "false",
                            autocomplete: "off",
                            autocapitalize: "off",
                            enterkeyhint: "go",
                            inputmode: "url",
                            disabled: live.is_none(),
                            onmounted: {
                                let blank = page_url.is_empty() && address.is_empty() && active;
                                move |event: MountedEvent| {
                                    address_mount.set(Some(event.data()));
                                    // A new tab opens with its address field ready to type.
                                    if blank { spawn(async move { let _ = event.data().set_focus(true).await; }); }
                                }
                            },
                            onfocus: move |_| editing.set(true),
                            onblur: move |_| editing.set(false),
                            oninput: move |event: FormEvent| {
                                let mut state = handles.state;
                                let mut shown = state.write();
                                shown.address = event.value();
                                shown.address_edited = true;
                            },
                            onkeydown: {
                                let live = live.clone();
                                let page_url = page_url.clone();
                                move |event: KeyboardEvent| {
                                    if event.is_composing() { return; }
                                    if event.key() == Key::Enter {
                                        event.prevent_default();
                                        let address = handles.state.peek().address.trim().to_owned();
                                        editing.set(false);
                                        if let Some(field) = address_mount.peek().clone() {
                                            spawn(async move { let _ = field.set_focus(false).await; });
                                        }
                                        if address.is_empty() || address == page_url { return; }
                                        if let Some(url) = address_url(&address, address_error) {
                                            pending_address.set(Some((tab, url)));
                                            control_requested.set(false);
                                            if !running { open_browser(handles, live.clone(), retry_signal); }
                                        } else {
                                            pending_address.set(None);
                                            control_requested.set(false);
                                        }
                                    } else if event.key() == Key::Escape {
                                        event.prevent_default(); event.stop_propagation();
                                        editing.set(false);
                                        let mut state = handles.state;
                                        let mut shown = state.write();
                                        shown.address = page_url.clone();
                                        shown.address_edited = false;
                                        drop(shown);
                                        if let Some(field) = address_mount.peek().clone() {
                                            spawn(async move { let _ = field.set_focus(false).await; });
                                        }
                                    }
                                }
                            },
                        }
                        if editing() {
                            if !address.is_empty() {
                                button { class: "phone-address-action", r#type: "button", aria_label: "Clear",
                                    onpointerdown: move |event: PointerEvent| event.prevent_default(),
                                    onclick: move |_| {
                                        let mut state = handles.state;
                                        let mut shown = state.write();
                                        shown.address = String::new();
                                        shown.address_edited = true;
                                    },
                                    svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
                                        path { d: "M18 6 6 18" } path { d: "m6 6 12 12" }
                                    }
                                }
                            }
                        } else if !page_url.is_empty() {
                            button { class: "phone-address-action", r#type: "button", aria_label: "Reload", disabled: !can_act,
                                onclick: move |_| { act(handles, BrowserCommand::Press { key: "F5".into() }); },
                                svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
                                    path { d: "M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" } path { d: "M21 3v5h-5" }
                                }
                            }
                        }
                    }
                    if loading && !phone_blank { div { class: "phone-address-progress", role: "progressbar", aria_label: "Loading" } }
                }
            }
            if desktop || phone || view.is_some() {
                div { class: "kanto-browser-tabs", role: "tablist", aria_label: "Browser tabs",
                    hidden: desktop || (phone && (!has_tabs || !controls())),
                    for (id, label, selected) in tabs {
                        div { key: "{id}", class: "kanto-browser-tab-row",
                            button { class: "kanto-browser-tab", r#type: "button", role: "tab",
                                aria_selected: selected.to_string(),
                                disabled: !can_act,
                                onclick: move |_| { act(handles, BrowserCommand::SelectTab { tab: id }); },
                                "{label}"
                            }
                            button { class: "kanto-browser-tab-close", r#type: "button",
                                aria_label: "Close browser tab",
                                disabled: !can_act,
                                onclick: move |_| { act(handles, BrowserCommand::CloseTab { tab: id }); },
                                crate::components::shared::icons::LineIcon { size: 12, stroke: 1.8,
                                    path { d: "M18 6 6 18" } path { d: "m6 6 12 12" } }
                            }
                        }
                    }
                    button { class: "kanto-browser-tab-new", r#type: "button", aria_label: "New browser tab",
                        disabled: !can_act,
                        onclick: move |_| { act(handles, BrowserCommand::NewTab { url: None }); },
                        crate::components::shared::icons::LineIcon { size: 14, stroke: 1.8,
                            path { d: "M12 5v14" } path { d: "M5 12h14" } }
                    }
                }
                if !phone {
                Div { class: "kanto-browser-address", "data-navigation": "true",
                    "data-focus-region": "true", "data-focus-entry": ".kanto-browser-url",
                    button { class: "kanto-browser-icon", r#type: "button", aria_label: "Back", title: "Back",
                        disabled: !can_act,
                        onclick: move |_| { act(handles, BrowserCommand::Press { key: "Alt+ArrowLeft".into() }); },
                        if desktop { NavigationArrow { forward: false } } else { "←" }
                    }
                    button { class: "kanto-browser-icon", r#type: "button", aria_label: "Forward", title: "Forward",
                        disabled: !can_act,
                        onclick: move |_| { act(handles, BrowserCommand::Press { key: "Alt+ArrowRight".into() }); },
                        if desktop { NavigationArrow { forward: true } } else { "→" }
                    }
                    if page_loading {
                        button { class: "kanto-browser-icon", r#type: "button", aria_label: "Stop", title: "Stop",
                            disabled: !can_act,
                            onclick: move |_| { act(handles, BrowserCommand::Press { key: "BrowserStop".into() }); },
                            svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                view_box: "0 0 24 24", class: "size-4", "aria-hidden": "true",
                                path { d: "M18 6 6 18M6 6l12 12" }
                            }
                        }
                    } else {
                        button { class: "kanto-browser-icon", r#type: "button", aria_label: "Reload", title: "Reload",
                            disabled: !can_act,
                            onclick: move |_| { act(handles, BrowserCommand::Press { key: "F5".into() }); },
                            svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE,
                                view_box: "0 0 24 24", class: "size-4", "aria-hidden": "true",
                                path { d: "M21 12a9 9 0 1 1-2.64-6.36L21 8M21 3v5h-5" }
                            }
                        }
                    }
                    // A div, not a label: the shield's panel lives in here, and a label would
                    // send its clicks to the address field.
                    div { class: if desktop { "kanto-browser-address-field" } else { "kanto-browser-address-inline" },
                    if desktop { crate::components::shared::icons::MatchIcon { name: "search" } }
                    Input {
                        class: "kanto-browser-url",
                        r#type: "text",
                        aria_label: if desktop { "Search or enter address" } else { "Address" },
                        placeholder: "Search or enter address",
                        value: "{address}",
                        spellcheck: "false",
                        autocomplete: "off",
                        disabled: live.is_none(),
                        onmounted: move |event: MountedEvent| {
                            if blank_page {
                                spawn(async move { let _ = event.data().set_focus(true).await; });
                            }
                        },
                        oninput: move |event: FormEvent| {
                            let mut state = handles.state;
                            let mut shown = state.write();
                            shown.address = event.value();
                            shown.address_edited = true;
                        },
                        onkeydown: move |event: KeyboardEvent| {
                            if event.is_composing() { return; }
                            if event.key() == Key::Enter {
                                event.prevent_default();
                                let address = handles.state.peek().address.clone();
                                if desktop {
                                    if let Some(url) = address_url(&address, address_error) {
                                        pending_address.set(Some((tab, url)));
                                        control_requested.set(false);
                                        if !running { open_browser(handles, live_for_address.clone(), retry_signal); }
                                        // As in a browser, the keyboard moves from the address to the page.
                                        if let Some(surface) = surface_mount.peek().clone() {
                                            spawn(async move { let _ = surface.set_focus(true).await; });
                                        }
                                    } else {
                                        pending_address.set(None);
                                        control_requested.set(false);
                                    }
                                } else { navigate(handles, &address, address_error); }
                            } else if desktop && event.key() == Key::Escape {
                                event.prevent_default(); event.stop_propagation();
                                let mut state = handles.state;
                                let mut shown = state.write();
                                shown.address = shown.view.as_ref().and_then(|view| view.tabs.iter().find(|tab| tab.active)).map(|tab| tab.url.clone()).unwrap_or_default();
                                shown.address_edited = false;
                            }
                        },
                    }
                    if let Some((site, profile, session, tab)) = shield.clone() {
                        super::adblock::Shield { key: "{session}-{tab}", app, site, profile, session, tab }
                    }
                    }
                    super::files::BrowserFiles { app, scope: scope.clone(), handles, connected: live.is_some() }
                    button { class: "kanto-browser-button", r#type: "button", hidden: desktop, disabled: !can_act,
                        onclick: move |_| {
                            let address = handles.state.peek().address.clone();
                            navigate(handles, &address, address_error);
                        },
                        "Go"
                    }
                    if let Some(text) = using_text.clone() {
                        span { class: "kanto-browser-busy", role: "status", title: "{text}",
                            i { aria_hidden: "true" }
                            span { "{text}" }
                        }
                    }
                    {actions}
                }
                }
            }
            if take_for_them {
                div { class: "kanto-browser-takeover", role: "status",
                    span { {waiting_text.clone().unwrap_or_default()} }
                    button { class: "kanto-browser-button primary", r#type: "button", disabled: busy,
                        onclick: move |_| take_control(handles, true),
                        "Take control"
                    }
                }
            } else if hand_back {
                div { class: "kanto-browser-takeover", role: "status",
                    span { {waiting_text.clone().unwrap_or_else(|| "You have control".to_owned())} }
                    button { class: "kanto-browser-button primary", r#type: "button", disabled: busy,
                        onclick: move |_| { viewer::hand_back(handles); },
                        "Hand back"
                    }
                }
            } else if let Some(text) = using_text.filter(|_| phone) {
                div { class: "kanto-browser-takeover", role: "status",
                    span { class: "kanto-browser-busy", i { aria_hidden: "true" } span { "{text}" } }
                }
            }
            Div { class: "kanto-browser-surface", aria_busy: loading.to_string(),
                "data-focus-region": "true", "data-focus-main": "true",
                onresize: move |event: ResizeEvent| {
                    if let Ok(size) = event.data().get_border_box_size() {
                        panel_size.set(input::viewport_size(size.width, size.height));
                    }
                },
                tabindex: if desktop && can_act { "0" } else { "-1" },
                aria_label: "Browser page",
                onmounted: move |event: MountedEvent| surface_mount.set(Some(event.data())),
                onkeydown: {
                    let pressed = pressed.clone();
                    move |event: KeyboardEvent| {
                        if !keyboard || !can_act || event.is_composing() || event.key() == Key::Tab { return; }
                        // Ctrl+T opens a workspace tab, as it opens a tab in a browser; pane moves and
                        // app shortcuts stay with the app.
                        if desktop && (crate::features::workspace::opens_new_tab(&event)
                            || crate::components::shared::command_picker::app_key(&event)) { return; }
                        if live_video {
                            let mac = crate::platform::input::shortcut_platform()
                                == kanto_frontend_shared::commands::shortcuts::ShortcutPlatform::MacOs;
                            match input::live_key(&event.key(), &event.code(), event.modifiers(), mac) {
                                Some(BrowserInputEvent::Key { code, key, down }) => {
                                    event.prevent_default(); event.stop_propagation();
                                    pressed.borrow_mut().insert(code.clone(), key.clone());
                                    viewer::send_live(handles, BrowserInputEvent::Key { code, key, down });
                                }
                                // A character the display's US keyboard has no key for.
                                Some(BrowserInputEvent::Text { text }) => {
                                    event.prevent_default(); event.stop_propagation();
                                    type_live(handles, &text);
                                }
                                _ => {}
                            }
                        } else if let Some(command) = input::key_command(event.key(), event.modifiers()) {
                            event.prevent_default(); event.stop_propagation();
                            act(handles, command);
                        }
                    }
                },
                onkeyup: {
                    let pressed = pressed.clone();
                    move |event: KeyboardEvent| {
                        let code = event.code().to_string();
                        if let Some(key) = pressed.borrow_mut().remove(&code) {
                            event.prevent_default(); event.stop_propagation();
                            viewer::send_live(handles, BrowserInputEvent::Key { code, key, down: false });
                        }
                    }
                },
                // The page shows a caret only while its view has the keyboard, as in a browser.
                // The keys go on to the page's text input inside, so input methods work there;
                // moving between the two is no focus change for the page.
                onfocus: move |event: FocusEvent| {
                    if !keyboard || !can_act || focus_stays(&event, surface_mount.peek().clone()) { return; }
                    act(handles, BrowserCommand::Focus { focused: true });
                    if let Some(field) = typed_mount.peek().clone() {
                        spawn(async move { let _ = field.set_focus(true).await; });
                    }
                },
                onblur: {
                    let pressed = pressed.clone();
                    move |event: FocusEvent| {
                        if focus_stays(&event, surface_mount.peek().clone()) { return; }
                        release_keys(handles, &pressed);
                        if keyboard && can_act { act(handles, BrowserCommand::Focus { focused: false }); }
                    }
                },
                onclick: move |event: MouseEvent| {
                    let Some(surface) = surface_mount.peek().clone() else {
                        return;
                    };
                    let lease = handles.state.peek().input_lease();
                    if live_video {
                        let field = typed_mount.peek().clone().filter(|_| keyboard && can_act).unwrap_or(surface);
                        spawn(async move { let _ = field.set_focus(true).await; });
                        return;
                    }
                    let Some((page, size)) = still_click.filter(|_| !phone_blank) else {
                        return;
                    };
                    if !viewer::auto_control(handles) { return; }
                    let point = event.element_coordinates();
                    viewer::send(
                        handles,
                        Job::Click {
                            lease,
                            point: (point.x, point.y),
                            page,
                            size,
                            surface,
                        },
                    );
                    let focus = if desktop {
                        typed_mount.peek().clone().filter(|_| keyboard && can_act).or_else(|| surface_mount.peek().clone())
                    } else {
                        composer_mount.peek().clone()
                    };
                    if let Some(element) = focus {
                        spawn(async move {
                            let _ = element.set_focus(true).await;
                        });
                    }
                },
                onwheel: move |event: WheelEvent| {
                    event.prevent_default();
                    // Wheel input never waits for the next picture: the page scrolls on.
                    if let Some(video) = input_video(handles) {
                        let point = event.client_coordinates();
                        if let Some((x, y)) = video.point((point.x, point.y), false) {
                            viewer::wheel_live(handles, x, y, event.delta());
                        }
                    } else {
                        if viewer::auto_control(handles) {
                            viewer::send(handles, Job::AutoInput(input::wheel_command(event.delta())));
                        }
                    }
                },
                if keyboard && can_act {
                    // The page's text input: input methods, dead keys and paste type here,
                    // and what they commit goes to the page. Keys the page takes as keys
                    // never reach it.
                    Textarea { class: "kanto-browser-keys", aria_label: "Type into the page", tabindex: "-1",
                        rows: "1", spellcheck: "false", autocomplete: "off",
                        onmounted: move |event: MountedEvent| typed_mount.set(Some(event.data())),
                        oncompositionstart: {
                            let composing = composing.clone();
                            move |_| composing.set(true)
                        },
                        oncompositionend: {
                            let composing = composing.clone();
                            move |_| {
                                composing.set(false);
                                commit_typed(handles, typed_mount.peek().clone(), live_video);
                            }
                        },
                        oninput: {
                            let composing = composing.clone();
                            move |_| {
                                if !composing.get() {
                                    commit_typed(handles, typed_mount.peek().clone(), live_video);
                                }
                            }
                        },
                        onblur: {
                            let pressed = pressed.clone();
                            move |event: FocusEvent| {
                                if focus_stays(&event, surface_mount.peek().clone()) { return; }
                                release_keys(handles, &pressed);
                                act(handles, BrowserCommand::Focus { focused: false });
                            }
                        },
                    }
                }
                if browser_video::supported() && running {
                    canvas {
                        class: if canvas_current && !blank_page && !phone_blank { "kanto-browser-video" } else { "kanto-browser-video kanto-browser-video-waiting" },
                        "data-fit-aspect": (desktop && !phone).then_some("true"),
                        onmounted: move |event: MountedEvent| {
                            let element = event.data();
                            let mut slot = handles.video_element;
                            slot.set(Some(element.clone()));
                            if let Some(video) = handles.video.peek().as_ref() { video.attach(&element); }
                        },
                        onpointerdown: {
                            let pressed = pressed_pointer.clone();
                            move |event: PointerEvent| pointer_down(handles, &pressed, &event)
                        },
                        onpointerup: {
                            let pressed = pressed_pointer.clone();
                            move |event: PointerEvent| {
                                event.prevent_default();
                                let client = event.client_coordinates();
                                pointer_release(handles, &pressed, event.pointer_id(), Some((client.x, client.y)));
                            }
                        },
                        onpointercancel: {
                            let pressed = pressed_pointer.clone();
                            move |event: PointerEvent| pointer_release(handles, &pressed, event.pointer_id(), None)
                        },
                        onlostpointercapture: {
                            let pressed = pressed_pointer.clone();
                            move |event: PointerEvent| pointer_release(handles, &pressed, event.pointer_id(), None)
                        },
                        onpointermove: {
                            let pressed = pressed_pointer.clone();
                            move |event: PointerEvent| {
                                if let Some(video) = shown_video(handles) {
                                    let point = event.client_coordinates();
                                    if let Some((x, y)) = video.point((point.x, point.y), false) {
                                        if let Some(drag) = pressed.borrow_mut().as_mut().filter(|drag| drag.pointer == event.pointer_id() && drag.matches(&video)) {
                                            drag.point = (x, y);
                                        }
                                        viewer::send_live(handles, BrowserInputEvent::Move { x, y });
                                    }
                                }
                            }
                        },
                        oncontextmenu: move |event| event.prevent_default(),
                    }
                }
                if let Some(taken) = elsewhere_now {
                    div { class: "kanto-browser-start kanto-browser-elsewhere", role: "status",
                        p { if taken { "Another Kanto window took this browser." } else { "Another Kanto window is using this browser." } }
                        button { class: "kanto-browser-button primary", r#type: "button", disabled: live.is_none(),
                            onclick: move |event: MouseEvent| {
                                event.stop_propagation();
                                // The other page loses the browser once this one takes it.
                                elsewhere.set(None);
                                take_over.set(true);
                                let mut retry = retry_signal;
                                let next = retry.peek().saturating_add(1);
                                retry.set(next);
                            },
                            "Use here"
                        }
                    }
                } else if phone_blank {
                    recent::Recent { pages: recent_pages, disabled: live.is_none(),
                        onaddress: { let live = live.clone(); move |url: String| {
                            address_error.set(None);
                            pending_address.set(Some((tab, url)));
                            control_requested.set(false);
                            if !running { open_browser(handles, live.clone(), retry_signal); }
                        } },
                    }
                } else if canvas_current && !blank_page {
                } else if blank_page {
                    div { class: "kanto-browser-blank",
                        for (name, url) in [("Google", "https://www.google.com"), ("Wikipedia", "https://en.wikipedia.org"), ("GitHub", "https://github.com"), ("YouTube", "https://www.youtube.com")] {
                            button { class: "kanto-browser-tile", r#type: "button", disabled: live.is_none(),
                                onclick: { let live = live.clone(); move |event: MouseEvent| {
                                    event.stop_propagation();
                                    address_error.set(None);
                                    pending_address.set(Some((tab, url.into())));
                                    control_requested.set(false);
                                    if !running { open_browser(handles, live.clone(), retry_signal); }
                                } },
                                span { class: "kanto-browser-tile-icon", SiteMark { name } }
                                span { "{name}" }
                            }
                        }
                    }
                } else if let Some(src) = frame_src {
                    img { class: "kanto-browser-frame", alt: "Browser page", src: "{src}", draggable: "false" }
                } else if let Some(src) = snapshot_src {
                    img { class: "kanto-browser-frame", alt: "Browser page", src: "{src}", draggable: "false" }
                } else if desktop && !running && (start_failed || !waiting && !loading) {
                    div { class: "kanto-browser-start",
                        button { class: "kanto-browser-button primary", r#type: "button", disabled: busy || live.is_none(),
                            onclick: move |event: MouseEvent| { event.stop_propagation(); open_browser(handles, live.clone(), retry_signal); },
                            "Start browser"
                        }
                    }
                } else if waiting || loading {
                } else if let Some(hint) = picture_hint {
                    p { class: "kanto-browser-placeholder", "{hint}" }
                }
            }
            if desktop && has_draft {
                button { class: "kanto-browser-button", r#type: "button", disabled: !active || busy,
                    onclick: move |_| handles.draft.clear(),
                    "Discard page text"
                }
            }
            if keyboard_available && !desktop {
                details { class: "kanto-browser-input-controls", open: !phone || controls(), hidden: phone && !controls(),
                summary { hidden: !desktop, "Page input" }
                div { class: "kanto-browser-address",
                    input {
                        class: "kanto-browser-url",
                        r#type: "text",
                        aria_label: "Text for the page",
                        placeholder: "Text for the page",
                        value: "{draft_text}",
                        readonly: !can_edit,
                        spellcheck: "false",
                        autocomplete: "off",
                        autocapitalize: "off",
                        onmounted: move |event: MountedEvent| composer_mount.set(Some(event.data())),
                        oninput: move |event: FormEvent| {
                            if can_edit && *handles.visible.peek() && !app.peek().chat.conversation_pending {
                                handles.draft.edit(&handles.state.peek(), event.value());
                            }
                        },
                        onkeydown: move |event: KeyboardEvent| {
                            if can_send && event.key() == Key::Enter && !event.is_composing() {
                                send_text(handles);
                            }
                        },
                    }
                    button { class: "kanto-browser-button primary", r#type: "button", disabled: !can_send,
                        onclick: move |_| send_text(handles),
                        "Send to page"
                    }
                    if has_draft && !can_send {
                        button { class: "kanto-browser-button", r#type: "button", disabled: busy,
                            onclick: move |_| handles.draft.clear(),
                            "Discard text"
                        }
                    }
                }
                div { class: "kanto-browser-keys", role: "toolbar", aria_label: "Page keys", hidden: phone && !controls(),
                    for (label, key) in KEYS {
                        button { key: "{key}", class: "kanto-browser-key", r#type: "button", aria_label: "{key}",
                            disabled: !can_act,
                            onclick: move |_| { act(handles, BrowserCommand::Press { key: key.into() }); },
                            "{label}"
                        }
                    }
                    button { class: "kanto-browser-key", r#type: "button", aria_label: "Scroll up",
                        disabled: !can_act,
                        onclick: move |_| { act(handles, BrowserCommand::Wheel { dx: 0, dy: -SCROLL_STEP }); },
                        "Scroll up"
                    }
                    button { class: "kanto-browser-key", r#type: "button", aria_label: "Scroll down",
                        disabled: !can_act,
                        onclick: move |_| { act(handles, BrowserCommand::Wheel { dx: 0, dy: SCROLL_STEP }); },
                        "Scroll down"
                    }
                }
            }
            }
            if !phone {
                if let Some(text) = status {
                    p { class: "kanto-browser-status", role: "status", "{text}" }
                }
            }
            if phone && active && scope_current && settings() {
                crate::components::mobile::sheet::Sheet { label: "Browser settings", gate: settings_gate, variant: "tools", id: format!("phone-browser-settings-{pane}-{tab}"),
                    on_close: move |_| {
                        settings.set(false);
                        crate::primitives::focus::request(&format!("phone-tools-more-{pane}"));
                    },
                    div { class: "phone-browser-settings",
                        {menu_content}
                        super::files::BrowserFiles { app, scope: scope.clone(), handles, connected }
                    }
                }
            }
        }
    }
}

#[component]
fn NavigationArrow(forward: bool) -> Element {
    rsx! {
        svg { width: "16", height: "16", view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, "aria-hidden": "true",
            path { d: if forward { "M5 12h14m-6-6 6 6-6 6" } else { "M19 12H5m6-6-6 6 6 6" } }
        }
    }
}

/// Local marks avoid contacting third-party sites before the user opens them.
#[component]
fn SiteMark(name: &'static str) -> Element {
    rsx! {
        svg { width: "20", height: "20", view_box: "0 0 24 24", "aria-hidden": "true",
            match name {
                "GitHub" => rsx! {
                    rect { width: "24", height: "24", rx: "4", fill: "#fff" }
                    path { fill: "#181818", d: "M12 2a10 10 0 0 0-3.16 19.49c.5.09.68-.22.68-.48v-1.86c-2.78.6-3.37-1.18-3.37-1.18-.45-1.16-1.11-1.47-1.11-1.47-.91-.62.07-.61.07-.61 1 .07 1.53 1.03 1.53 1.03.89 1.53 2.34 1.09 2.91.83.09-.65.35-1.09.64-1.34-2.22-.25-4.55-1.11-4.55-4.94 0-1.09.39-1.98 1.03-2.68-.1-.25-.45-1.27.1-2.65 0 0 .84-.27 2.75 1.02a9.58 9.58 0 0 1 5 0c1.91-1.29 2.75-1.02 2.75-1.02.55 1.38.2 2.4.1 2.65.64.7 1.03 1.59 1.03 2.68 0 3.84-2.34 4.69-4.57 4.94.36.31.68.92.68 1.85v2.75c0 .27.18.58.69.48A10 10 0 0 0 12 2Z" }
                },
                "YouTube" => rsx! {
                    rect { width: "24", height: "24", rx: "4", fill: "#fff" }
                    rect { x: "3", y: "6", width: "18", height: "12", rx: "4", fill: "#f03" }
                    path { d: "m10 9 6 3-6 3Z", fill: "#fff" }
                },
                "Wikipedia" => rsx! {
                    rect { width: "24", height: "24", rx: "3", fill: "#fff" }
                    text { x: "12", y: "18", text_anchor: "middle", font_family: "serif", font_size: "20", fill: "#181818", "W" }
                },
                _ => rsx! {
                    rect { width: "24", height: "24", rx: "4", fill: "#fff" }
                    circle { cx: "10.5", cy: "10.5", r: "4", fill: "none", stroke: "#0878e8", stroke_width: "2" }
                    path { d: "m14 14 4 4", stroke: "#0878e8", stroke_width: "2" }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_takeover_bar_names_the_bot_that_asked() {
        assert_eq!(waiting_for(Some("Scout")), "Scout is waiting for you");
        assert_eq!(waiting_for(None), "An agent is waiting for you");
    }

    #[test]
    fn new_tab_navigation_waits_for_its_binding_and_selection() {
        assert!(!navigation_ready(true, None, None, false));
        assert!(!navigation_ready(true, Some(8), Some(7), false));
        assert!(!navigation_ready(true, Some(8), Some(8), true));
        assert!(navigation_ready(true, Some(8), Some(8), false));
        assert!(navigation_ready(false, None, None, false));
    }

    #[test]
    fn start_sites_use_local_marks_without_network_requests() {
        let mut dom = VirtualDom::new(|| {
            rsx! {
                for name in ["Google", "Wikipedia", "GitHub", "YouTube"] { SiteMark { name } }
            }
        });
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert_eq!(html.matches("<svg").count(), 4);
        assert!(!html.contains("<img"));
        assert!(!html.contains("https://"));
    }

    #[test]
    fn addresses_support_searches_local_hosts_and_secure_sites() {
        assert_eq!(
            normalized_url(" kanto rust UI ").unwrap(),
            "https://www.google.com/search?q=kanto%20rust%20UI"
        );
        assert_eq!(
            normalized_url("研究 & notes").unwrap(),
            "https://www.google.com/search?q=%E7%A0%94%E7%A9%B6%20%26%20notes"
        );
        assert_eq!(
            normalized_url("localhost:3000/path").unwrap(),
            "http://localhost:3000/path"
        );
        assert_eq!(
            normalized_url("127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080/"
        );
        assert_eq!(
            normalized_url("example.com/a?q=b").unwrap(),
            "https://example.com/a?q=b"
        );
        assert!(normalized_url("file:///etc/passwd").is_err());
        assert!(normalized_url(" ").is_err());
    }

    #[test]
    fn oversized_addresses_have_feedback_before_navigation_is_sent() {
        let address = format!("https://example.com/{}", "x".repeat(MAX_URL));
        assert_eq!(
            normalized_url(&address).unwrap_err(),
            format!("Address exceeds {MAX_URL} bytes.")
        );
        let bare = "x".repeat(MAX_URL);
        assert!(
            normalized_url(&bare).is_err(),
            "the https prefix counts toward the limit"
        );
        let exact = format!("https://example.com/{}", "x".repeat(MAX_URL - 20));
        assert_eq!(normalized_url(&exact).unwrap(), exact);
    }

    #[test]
    fn addresses_open_hosts_and_encode_search_terms() {
        for (input, expected) in [
            (" example.com/path ", "https://example.com/path"),
            ("localhost:8080", "http://localhost:8080/"),
            ("127.0.0.1:3000/x", "http://127.0.0.1:3000/x"),
            ("https://example.com/?x=1", "https://example.com/?x=1"),
            (
                "sample size",
                "https://www.google.com/search?q=sample%20size",
            ),
            (
                "rust: enums",
                "https://www.google.com/search?q=rust%3A%20enums",
            ),
            (
                "notes:enums",
                "https://www.google.com/search?q=notes%3Aenums",
            ),
            (
                "site:example.com",
                "https://www.google.com/search?q=site%3Aexample.com",
            ),
            (
                "site:https://example.com",
                "https://www.google.com/search?q=site%3Ahttps%3A%2F%2Fexample.com",
            ),
            (
                "filetype:pdf annual report",
                "https://www.google.com/search?q=filetype%3Apdf%20annual%20report",
            ),
            (
                "a&b + café",
                "https://www.google.com/search?q=a%26b%20%2B%20caf%C3%A9",
            ),
        ] {
            assert_eq!(normalized_url(input).unwrap(), expected);
        }
        for input in [
            "file:///etc/passwd",
            "ftp://example.com/file",
            "mailto:hello@example.com",
            "javascript:alert(1)",
        ] {
            assert!(normalized_url(input).is_err(), "{input}");
        }
        assert!(normalized_url(" ").is_err());
        assert!(normalized_url(&"é".repeat(MAX_URL)).is_err());
    }

    #[test]
    fn agent_access_choices_use_plain_words() {
        let labels: Vec<_> = GRANTS.iter().map(|(_, label)| *label).collect();
        assert_eq!(labels, ["Off", "Watch", "Use"]);
        assert_eq!(
            GRANTS.map(|(grant, _)| grant),
            [
                BrowserGrant::None,
                BrowserGrant::ReadOnly,
                BrowserGrant::Full
            ]
        );
    }

    #[test]
    fn the_picture_area_says_what_to_expect_without_repeating_an_error() {
        assert_eq!(
            picture_hint(true, false),
            None,
            "a running page is never covered"
        );
        assert_eq!(
            picture_hint(false, false),
            Some("Start the browser to see it here.")
        );
        assert_eq!(picture_hint(false, true), None);
    }
}
