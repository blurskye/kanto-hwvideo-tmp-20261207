//! Browser actions through the real client transport, without a daemon or browser.
use super::*;
use gpui::{AppContext, TestAppContext};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static RUNTIME: LazyLock<tokio::runtime::Runtime> =
    LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());

struct FakeBrowser {
    view: BrowserSessionView,
    watching: bool,
    streams: usize,
    takes: usize,
    refused: usize,
    resizes: Vec<BrowserSessionAction>,
}

struct Server {
    state: Arc<Mutex<FakeBrowser>>,
    task: tokio::task::JoinHandle<()>,
    events: tokio::sync::broadcast::Sender<BrowserStreamEvent>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn connection() -> (Session, Server) {
    connection_with_status_gate(None).await
}

async fn connection_with_status_gate(
    status_gate: Option<tokio::sync::watch::Receiver<bool>>,
) -> (Session, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    // Default Open resolves to a saved human profile, not the agent sandbox.
    let mut view = super::tests::view(None);
    view.profile = "personal".into();
    let state = Arc::new(Mutex::new(FakeBrowser {
        view,
        watching: false,
        streams: 0,
        takes: 0,
        refused: 0,
        resizes: Vec::new(),
    }));
    let (events, _) = tokio::sync::broadcast::channel::<BrowserStreamEvent>(8);
    let server_events = events.clone();
    let server_state = state.clone();
    let task = tokio::spawn(async move {
        let mut requests = tokio::task::JoinSet::new();
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let state = server_state.clone();
            let mut events = server_events.subscribe();
            let status_gate = status_gate.clone();
            requests.spawn(async move {
                let mut request = Vec::new();
                let header_end = loop {
                    let mut bytes = [0; 4096];
                    let n = socket.read(&mut bytes).await.unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&bytes[..n]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&request[..header_end]).into_owned();
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap();
                while request.len() < header_end + length {
                    let mut bytes = [0; 4096];
                    let n = socket.read(&mut bytes).await.unwrap();
                    assert!(n > 0);
                    request.extend_from_slice(&bytes[..n]);
                }
                let body: serde_json::Value =
                    serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                if headers.starts_with("POST /api/browser/session/stream ") {
                    assert_eq!(body["request"]["profile"], "personal");
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/stream+json\r\nConnection: close\r\n\r\n").await.unwrap();
                    if let Some(mut gate) = status_gate {
                        if !*gate.borrow() {
                            // A non-running status is observable proof that the client read
                            // the headers, but does not confirm an attached viewer.
                            let mut view = state.lock().unwrap().view.clone();
                            view.phase = BrowserPhase::Ended;
                            write_status(&mut socket, view).await;
                            if gate.wait_for(|open| *open).await.is_err() {
                                return;
                            }
                            state.lock().unwrap().view.revision += 1;
                        }
                    }
                    let view = {
                        let mut state = state.lock().unwrap();
                        state.streams += 1;
                        state.watching = true;
                        state.view.clone()
                    };
                    write_status(&mut socket, view).await;
                    loop {
                        let mut byte = [0; 1];
                        tokio::select! {
                            _ = socket.read(&mut byte) => break,
                            event = events.recv() => {
                                let Ok(event) = event else { break };
                                let body = serde_json::to_vec(&event).unwrap();
                                let mut frame = if body.len() < 126 {
                                    vec![0x82, body.len() as u8]
                                } else {
                                    let mut header = vec![0x82, 126];
                                    header.extend_from_slice(&(body.len() as u16).to_be_bytes());
                                    header
                                };
                                frame.extend(body);
                                if socket.write_all(&frame).await.is_err() { break; }
                                if matches!(event, BrowserStreamEvent::Ended { .. }) { break; }
                            }
                        }
                    }
                    state.lock().unwrap().watching = false;
                    return;
                }
                assert!(headers.starts_with("POST /api/browser/session "));
                let request: BrowserSessionRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                if matches!(request.action, BrowserSessionAction::Open) {
                    assert!(request.profile.is_empty());
                } else {
                    assert_eq!(request.profile, "personal");
                }
                let reply: BrowserResult<BrowserSessionView> = {
                    let mut state = state.lock().unwrap();
                    state.view.created_tab = None;
                    match request.action {
                        BrowserSessionAction::Control { control: BrowserControl::Take }
                            if !state.watching =>
                        {
                            state.refused += 1;
                            Err(BrowserError::ViewRequired)
                        }
                        action => {
                            state.view.revision += 1;
                            match action {
                                BrowserSessionAction::Open | BrowserSessionAction::View => {}
                                action @ BrowserSessionAction::Resize { .. } => {
                                    state.resizes.push(action);
                                }
                                BrowserSessionAction::Control { control: BrowserControl::Take } => {
                                    state.takes += 1;
                                    state.view.input_owner = BrowserInputOwner::Person;
                                    state.view.input_lease = Some(BrowserInputLease([1; 16]));
                                }
                                BrowserSessionAction::Input { command, lease } => {
                                    assert_eq!(Some(lease), state.view.input_lease);
                                    match command {
                                        BrowserCommand::NewTab { .. } => {
                                            state.view.created_tab = Some(1);
                                            state.view.tabs.push(BrowserTab {
                                                id: 1, url: "about:blank".into(), title: String::new(),
                                                active: true,
                                                can_go_back: None,
                                                can_go_forward: None,
                                                opener: None, loading: false,
                                                audible: false, muted: false, icon: None,
                                            });
                                        }
                                        BrowserCommand::Navigate { url, .. } => {
                                            state.view.url = url.clone();
                                            state.view.tabs[0].url = url;
                                        }
                                        command @ BrowserCommand::Resize { .. } => {
                                            state.resizes.push(BrowserSessionAction::Input { command, lease });
                                        }
                                        BrowserCommand::SelectTab { tab: 1 } => {}
                                        other => panic!("unexpected input: {other:?}"),
                                    }
                                }
                                other => panic!("unexpected action: {other:?}"),
                            }
                            Ok(state.view.clone())
                        }
                    }
                };
                let body = serde_json::to_string(&reply).unwrap();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
        }
    });
    (
        Session {
            machine: None,
            connection: kanto_client::http::HttpConnection::new(&origin, "test-token")
                .unwrap()
                .into(),
            runtime_id: "test-runtime".into(),
        },
        Server {
            state,
            task,
            events,
        },
    )
}

async fn write_status(socket: &mut tokio::net::TcpStream, view: BrowserSessionView) {
    let body = serde_json::to_vec(&BrowserStreamEvent::Status { view, viewer: None }).unwrap();
    assert!(body.len() < u16::MAX as usize);
    let mut frame = vec![0x82, 126];
    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
    frame.extend(body);
    socket.write_all(&frame).await.unwrap();
}

async fn settled(browser: &Entity<BrowserView>, cx: &mut TestAppContext) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while browser.read_with(cx, |browser, _| browser.busy) {
        assert!(Instant::now() < deadline, "browser action timed out");
        cx.update(|cx| {
            net::spawn(cx, async {
                tokio::time::sleep(Duration::from_millis(5)).await;
            })
        })
        .await;
    }
    browser.read_with(cx, |browser, cx| {
        assert!(!browser.address_invalid && crate::toast::shown(cx).is_none());
    });
}

#[gpui::test]
async fn navigate_waits_for_the_viewer_and_reuses_its_stream(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(net::Runtime(RUNTIME.handle().clone()));
        crate::toast::install(cx);
    });
    let (session, server) = RUNTIME.block_on(connection());
    let browser = cx.new(|cx| BrowserView::new(session, cx));
    // A newly opened blank tab must not show an error before any navigation.
    browser.update(cx, |browser, cx| browser.start(cx));
    settled(&browser, cx).await;
    browser.read_with(cx, |browser, cx| {
        assert_eq!(browser.tab, Some(1));
        assert!(browser.frame_size.is_none());
        assert!(browser.picture.read(cx).frame.is_none());
    });
    for url in ["https://example.org/first", "https://example.org/second"] {
        browser.update(cx, |browser, cx| browser.navigate(url.into(), cx));
        settled(&browser, cx).await;
        browser.read_with(cx, |browser, _| {
            assert_eq!(
                surface_tab(&browser.view.as_ref().unwrap().tabs, browser.tab)
                    .unwrap()
                    .url,
                url
            );
        });
    }
    browser.update(cx, |browser, cx| browser.take_control(cx));
    settled(&browser, cx).await;
    let state = server.state.lock().unwrap();
    assert_eq!(state.streams, 1, "actions must share the view's stream");
    assert_eq!(state.takes, 2);
    assert_eq!(state.refused, 0);
}

#[gpui::test]
async fn use_here_opens_a_stream_before_taking_control(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(net::Runtime(RUNTIME.handle().clone()));
        crate::toast::install(cx);
    });
    let (status_gate, waiting) = tokio::sync::watch::channel(false);
    let (session, server) = RUNTIME.block_on(connection_with_status_gate(Some(waiting)));
    let initial = {
        let mut state = server.state.lock().unwrap();
        state.view.input_owner = BrowserInputOwner::Person;
        state.view.input_lease = Some(BrowserInputLease([2; 16]));
        state.view.tabs.push(BrowserTab {
            id: 1,
            url: "https://example.org".into(),
            title: "Example".into(),
            active: true,
            can_go_back: None,
            can_go_forward: None,
            opener: None,
            loading: false,
            audible: false,
            muted: false,
            icon: None,
        });
        state.view.clone()
    };
    let browser = cx.new(|cx| BrowserView::new(session, cx));
    browser.update(cx, |browser, cx| {
        browser.bind(initial, 1, cx);
        assert!(!browser.active, "an adopted page waits for selection");
        assert!(browser.held_elsewhere());
        browser.activate(cx);
        browser.take_control(cx);
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while browser.read_with(cx, |browser, _| {
        browser.view.as_ref().unwrap().phase != BrowserPhase::Ended
    }) {
        assert!(Instant::now() < deadline, "stream probe did not arrive");
        pause(cx).await;
    }
    browser.read_with(cx, |browser, _| {
        assert!(browser.busy, "Take must still be waiting for the viewer");
        assert!(browser.stream_ready.as_ref().unwrap().borrow().is_none());
    });
    {
        let state = server.state.lock().unwrap();
        assert_eq!(state.takes, 0);
        assert_eq!(state.refused, 0);
    }
    status_gate.send_replace(true);
    settled(&browser, cx).await;
    browser.read_with(cx, |browser, _| assert!(!browser.held_elsewhere()));
    let state = server.state.lock().unwrap();
    assert_eq!(state.streams, 1);
    assert_eq!(state.takes, 1);
    assert_eq!(state.refused, 0);
}

// A one-pixel JPEG is enough to exercise the real stream and GPUI decoder.
const JPEG: &str = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAABAAEDAREAAhEBAxEB/8QAFAABAAAAAAAAAAAAAAAAAAAACP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/xAAVAQEBAAAAAAAAAAAAAAAAAAAHCf/EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAMAwEAAhEDEQA/ADoDFU3/2Q==";

async fn pause(cx: &mut TestAppContext) {
    cx.update(|cx| {
        net::spawn(cx, async {
            tokio::time::sleep(Duration::from_millis(5)).await;
        })
    })
    .await;
}

#[gpui::test]
async fn page_area_resize_is_debounced_and_uses_logical_pixels_and_window_scale(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(net::Runtime(RUNTIME.handle().clone()));
        crate::toast::install(cx);
    });
    let (session, server) = RUNTIME.block_on(connection());
    let initial = server.state.lock().unwrap().view.clone();
    let browser = cx.new(|cx| BrowserView::new(session, cx));
    let area = |width, height| Bounds {
        origin: gpui::point(px(400.), px(100.)),
        size: gpui::size(px(width), px(height)),
    };
    browser.update(cx, |browser, cx| {
        browser.accept_view(initial, cx);
        browser.measure_viewport(area(708., 770.), 2., cx);
    });
    cx.executor().run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(60));
    browser.update(cx, |browser, cx| {
        browser.measure_viewport(area(812., 909.), 2., cx)
    });
    cx.executor().run_until_parked();
    assert!(server.state.lock().unwrap().resizes.is_empty());
    cx.executor().advance_clock(Duration::from_millis(120));
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.state.lock().unwrap().resizes.is_empty() {
        assert!(Instant::now() < deadline, "resize timed out");
        pause(cx).await;
    }
    assert_eq!(
        server.state.lock().unwrap().resizes,
        vec![BrowserSessionAction::Resize {
            width: 812,
            height: 909,
            device_scale_factor: 2.,
        }]
    );
    browser.update(cx, |browser, cx| browser.start(cx));
    settled(&browser, cx).await;
    browser.update(cx, |browser, cx| {
        browser.measure_viewport(area(900., 800.), 1.5, cx)
    });
    cx.executor().run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(120));
    while server.state.lock().unwrap().resizes.len() < 2 {
        assert!(Instant::now() < deadline, "controlled resize timed out");
        pause(cx).await;
    }
    settled(&browser, cx).await;
    assert_eq!(
        server.state.lock().unwrap().resizes[1],
        BrowserSessionAction::Input {
            lease: BrowserInputLease([1; 16]),
            command: BrowserCommand::Resize {
                width: 900,
                height: 800,
                device_scale_factor: 1.5
            },
        }
    );
}

#[gpui::test]
async fn navigate_from_a_new_view_keeps_the_requested_address(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(net::Runtime(RUNTIME.handle().clone()));
        crate::toast::install(cx);
    });
    let (session, server) = RUNTIME.block_on(connection());
    let browser = cx.new(|cx| BrowserView::new(session, cx));
    let url = "https://example.org/hello";
    browser.update(cx, |browser, cx| browser.navigate(url.into(), cx));
    settled(&browser, cx).await;
    browser.read_with(cx, |browser, cx| {
        assert_eq!(browser.tab, Some(1));
        assert_eq!(browser.address.read(cx).text(), url);
        assert_eq!(browser.view.as_ref().unwrap().url, url);
        assert!(!browser.loading, "the tab status finished navigation");
        assert!(browser.frame_size.is_none());
        assert!(browser.picture.read(cx).frame.is_none());
    });
    // Neither an undecodable frame nor another tab's picture may hide the tiles.
    for (tab, data) in [(1, "invalid"), (2, JPEG)] {
        server
            .events
            .send(BrowserStreamEvent::Frame {
                sequence: 1,
                replayed: false,
                tab,
                width: 1,
                height: 1,
                fallback: true,
                data: data.into(),
            })
            .unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    // An in-order status proves the preceding two frames were handled.
    send_status_and_wait(&browser, &server, cx, deadline).await;
    browser.read_with(cx, |browser, cx| {
        assert!(
            browser.frame_size.is_none(),
            "the start tiles must remain visible"
        );
        assert!(browser.picture.read(cx).frame.is_none());
        assert!(!browser.loading);
        assert!(!browser.address_invalid && crate::toast::shown(cx).is_none());
    });
    server
        .events
        .send(BrowserStreamEvent::Frame {
            sequence: 2,
            replayed: false,
            tab: 1,
            width: 1,
            height: 1,
            fallback: true,
            data: JPEG.into(),
        })
        .unwrap();
    while browser.read_with(cx, |browser, _| browser.frame_size.is_none()) {
        assert!(Instant::now() < deadline, "decoded picture timed out");
        pause(cx).await;
    }
    let first = browser.read_with(cx, |browser, cx| {
        assert!(!browser.loading);
        let frame = browser.picture.read(cx).frame.as_ref().unwrap().clone();
        assert_eq!(frame.as_bytes(0).unwrap().len(), 4);
        frame
    });
    // Bad data between pictures never clears the ready-to-draw picture.
    server
        .events
        .send(BrowserStreamEvent::Frame {
            sequence: 3,
            replayed: false,
            tab: 1,
            width: 1,
            height: 1,
            fallback: true,
            data: "invalid".into(),
        })
        .unwrap();
    send_status_and_wait(&browser, &server, cx, deadline).await;
    server
        .events
        .send(BrowserStreamEvent::Ended {
            detail: "raw disconnect detail".into(),
        })
        .unwrap();
    // Wait for the automatic reattach without asking it to navigate or take control.
    while server.state.lock().unwrap().streams < 2
        || !browser.read_with(cx, |browser, _| browser.connected)
    {
        assert!(Instant::now() < deadline, "viewer did not reconnect");
        cx.executor().advance_clock(Duration::from_millis(50));
        pause(cx).await;
    }
    browser.read_with(cx, |browser, cx| {
        assert!(Arc::ptr_eq(
            browser.picture.read(cx).frame.as_ref().unwrap(),
            &first
        ));
        // The reattached page takes input at once; its last picture stays until a new one.
        assert!(browser.page_ready() && browser.shows_page());
        assert!(!browser.address_invalid && crate::toast::shown(cx).is_none());
        assert_eq!(browser.tab, Some(1));
        assert_eq!(browser.view.as_ref().unwrap().url, url);
    });
    let state = server.state.lock().unwrap();
    assert_eq!(state.takes, 1);
    assert_eq!(state.streams, 2);
    assert_eq!(state.refused, 0);
}

async fn send_status_and_wait(
    browser: &Entity<BrowserView>,
    server: &Server,
    cx: &mut TestAppContext,
    deadline: Instant,
) {
    let view = {
        let mut state = server.state.lock().unwrap();
        state.view.revision += 1;
        state.view.clone()
    };
    let revision = view.revision;
    server
        .events
        .send(BrowserStreamEvent::Status { view, viewer: None })
        .unwrap();
    while browser.read_with(cx, |browser, _| {
        browser.view.as_ref().unwrap().revision < revision
    }) {
        assert!(Instant::now() < deadline, "status did not arrive");
        pause(cx).await;
    }
}
