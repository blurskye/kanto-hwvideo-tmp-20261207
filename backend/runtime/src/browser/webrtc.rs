//! The daemon's input-only WebRTC peer. Every event needs the current input lease;
//! held buttons and keys are released when that lease or the connection ends. Input
//! goes to the browser display's own pointer and keyboard in arrival order, without
//! waiting for the browser.
use crate::projects::effect::LiveAuthority;
use anyhow::{Context as _, Result};
use kanto_browser_input::Injector;
use kanto_contracts::browser::{
    BrowserChannelRequest, BrowserInput, BrowserInputEvent, BrowserInputLease, MAX_INPUT_MESSAGE,
};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use str0m::{
    change::SdpOffer,
    net::{Protocol, Receive},
    Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig,
};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, watch, Notify},
    task::JoinSet,
};

const CONNECT_WAIT: Duration = Duration::from_secs(20);
const AUTHORITY_CHECK: Duration = Duration::from_secs(1);
const DATAGRAM: usize = 2000;
const MAX_ADDRESSES_PER_FAMILY: usize = 6;
const INPUT_QUEUE: usize = 256;
pub(crate) type InputCheck = Arc<dyn Fn(BrowserInputLease, bool) -> bool + Send + Sync>;
/// Asks the session for a new key picture for the peer's viewer.
pub(crate) type KeyRequest = Arc<dyn Fn() + Send + Sync>;
/// The least time between two key pictures one peer or viewer may ask for.
pub(super) const KEY_REQUEST_INTERVAL: Duration = Duration::from_millis(250);
pub(super) async fn answer(
    offer: SdpOffer,
    devices: Injector,
    authority: LiveAuthority,
    may_input: InputCheck,
    want_key: KeyRequest,
) -> Result<(String, Peer)> {
    let mut rtc = RtcConfig::new()
        .set_ice_lite(true)
        .clear_codecs()
        .build(Instant::now());
    let sockets = bind_candidates(&mut rtc).await?;
    anyhow::ensure!(
        !sockets.is_empty(),
        "No network address is available for browser input."
    );
    let answer = rtc
        .sdp_api()
        .accept_offer(offer)
        .context("The input offer could not be accepted.")?;
    let peer = Peer {
        rtc,
        sockets,
        devices,
        authority,
        may_input,
        want_key,
        key_asked: None,
        lease: None,
        viewer: format!("input-{:032x}", rand::random::<u128>()),
    };
    Ok((answer.to_sdp_string(), peer))
}

pub(super) struct Peer {
    rtc: Rtc,
    sockets: Vec<Arc<UdpSocket>>,
    devices: Injector,
    authority: LiveAuthority,
    may_input: InputCheck,
    want_key: KeyRequest,
    /// When this peer last asked for a key picture.
    key_asked: Option<Instant>,
    viewer: String,
    lease: Option<BrowserInputLease>,
}
impl Peer {
    pub(super) async fn run(mut self, stop: &Notify, mut lifetime: watch::Receiver<()>) {
        if let Err(error) = self.serve(stop, &mut lifetime).await {
            tracing::debug!("browser input viewer ended: {error:#}");
        }
        self.devices.release(&self.viewer);
    }
    async fn serve(&mut self, stop: &Notify, lifetime: &mut watch::Receiver<()>) -> Result<()> {
        let (input, mut events) = mpsc::channel(INPUT_QUEUE);
        let (devices, viewer) = (self.devices.clone(), self.viewer.clone());
        let authority = self.authority.clone();
        let may_input = self.may_input.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let peer_ended = ended.clone();
        let mut worker = JoinSet::new();
        worker.spawn(async move {
            // The lease the authority and input checks last passed for. They run again
            // only when the lease changes; the periodic check revokes a lease that
            // stops being allowed.
            let mut allowed = None;
            while let Some(event) = events.recv().await {
                let mut queued = vec![event];
                while queued.len() < INPUT_QUEUE {
                    let Ok(event) = events.try_recv() else {
                        break;
                    };
                    queued.push(event);
                }
                // Only a backed-up queue has anything to merge.
                for event in coalesce(queued) {
                    if peer_ended.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    match event {
                        QueuedInput::Event(BrowserInput {
                            lease,
                            event,
                            trace,
                        }) => {
                            if let Some(stamp) = trace {
                                kanto_browser_input::trace(stamp, "dequeued");
                            }
                            if allowed != Some(lease) {
                                authority().await?;
                                if !may_input(lease, false) {
                                    continue;
                                }
                                allowed = Some(lease);
                            }
                            devices.send(&viewer, event, trace);
                        }
                        QueuedInput::Release => {
                            allowed = None;
                            devices.release(&viewer);
                        }
                    }
                }
            }
            Ok(())
        });
        let (inbound, mut received) = mpsc::channel(256);
        let mut readers = JoinSet::new();
        for socket in &self.sockets {
            let (socket, inbound) = (socket.clone(), inbound.clone());
            readers.spawn(async move {
                let local = socket.local_addr()?;
                let mut buffer = vec![0u8; DATAGRAM];
                loop {
                    let (read, source) = socket.recv_from(&mut buffer).await?;
                    if inbound
                        .send((local, source, buffer[..read].to_vec()))
                        .await
                        .is_err()
                    {
                        return Ok::<_, std::io::Error>(());
                    }
                }
            });
        }
        let result = tokio::select! {
            biased;
            () = stop.notified() => Ok(()),
            _ = lifetime.changed() => Ok(()),
            result = self.serve_rtc(&input, &mut worker, &mut received) => result,
        };
        ended.store(true, Ordering::Relaxed);
        drop(input);
        while worker.join_next().await.is_some() {}
        readers.shutdown().await;
        result
    }

    async fn serve_rtc(
        &mut self,
        input: &mpsc::Sender<QueuedInput>,
        worker: &mut JoinSet<Result<()>>,
        received: &mut mpsc::Receiver<(SocketAddr, SocketAddr, Vec<u8>)>,
    ) -> Result<()> {
        let mut check = tokio::time::interval(AUTHORITY_CHECK);
        let started = Instant::now();
        let mut connected = false;
        loop {
            let timeout = loop {
                match self.rtc.poll_output()? {
                    Output::Timeout(at) => break at,
                    Output::Transmit(transmit) => {
                        if let Some(socket) = self
                            .sockets
                            .iter()
                            .find(|s| s.local_addr().ok() == Some(transmit.source))
                        {
                            let _ = socket.try_send_to(&transmit.contents, transmit.destination);
                        }
                    }
                    Output::Event(event) => match event {
                        Event::Connected => connected = true,
                        Event::ChannelData(data) => self.input(&data.data, input).await?,
                        Event::IceConnectionStateChange(IceConnectionState::Disconnected)
                        | Event::Closed => return Ok(()),
                        _ => {}
                    },
                }
            };
            if !self.rtc.is_alive() || (!connected && started.elapsed() > CONNECT_WAIT) {
                return Ok(());
            }
            tokio::select! {
                result = worker.join_next() => {
                    return result.context("The browser input task stopped.")?
                        .context("The browser input task failed.")?;
                }
                datagram = received.recv() => {
                    let Some((local, source, contents)) = datagram else { return Ok(()) };
                    let Ok(receive) = Receive::new(Protocol::Udp, source, local, &contents) else { continue };
                    self.rtc.handle_input(Input::Receive(Instant::now(), receive))?;
                }
                _ = tokio::time::sleep(timeout.saturating_duration_since(Instant::now())) => {
                    self.rtc.handle_input(Input::Timeout(Instant::now()))?;
                }
                _ = check.tick() => {
                    if (self.authority)().await.is_err() { return Ok(()); }
                    if self.lease.is_some_and(|lease| !(self.may_input)(lease, false)) {
                        input.send(QueuedInput::Release).await
                            .context("The browser input task stopped.")?;
                        self.lease = None;
                    }
                },
            }
        }
    }
    async fn input(&mut self, message: &[u8], input: &mpsc::Sender<QueuedInput>) -> Result<()> {
        if message.len() > MAX_INPUT_MESSAGE {
            return Ok(());
        }
        let Ok(BrowserInput {
            lease,
            event,
            trace,
        }) = serde_json::from_slice::<BrowserInput>(message)
        else {
            if key_request(message, &mut self.key_asked, Instant::now()) {
                (self.want_key)();
            }
            return Ok(());
        };
        if let Some(stamp) = trace {
            kanto_browser_input::trace(stamp, "received");
        }
        if event.validate().is_err() {
            return Ok(());
        }
        kanto_browser_input::trace_wheel(&event);
        // A full queue waits: no event is dropped and none overtakes another.
        if !(self.may_input)(lease, true) {
            self.lease = None;
            return input
                .send(QueuedInput::Release)
                .await
                .context("The browser input task stopped.");
        }
        if self.lease.is_some_and(|previous| previous != lease) {
            input
                .send(QueuedInput::Release)
                .await
                .context("The browser input task stopped.")?;
        }
        self.lease = Some(lease);
        input
            .send(QueuedInput::Event(BrowserInput {
                lease,
                event,
                trace,
            }))
            .await
            .context("The browser input task stopped.")
    }
}

/// Whether a channel message that is not input asks for a key picture that is due: at
/// most one every [`KEY_REQUEST_INTERVAL`] since `last`, which it then moves to `now`.
fn key_request(message: &[u8], last: &mut Option<Instant>, now: Instant) -> bool {
    matches!(
        serde_json::from_slice::<BrowserChannelRequest>(message),
        Ok(BrowserChannelRequest::KeyPicture)
    ) && key_request_due(last, now)
}

/// Whether a key picture asked for at `now` is due, given when the last one was asked
/// for; when it is, `last` moves to `now`.
pub(super) fn key_request_due(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|last| now.saturating_duration_since(last) < KEY_REQUEST_INTERVAL) {
        return false;
    }
    *last = Some(now);
    true
}

#[derive(Debug, PartialEq)]
enum QueuedInput {
    Event(BrowserInput),
    Release,
}

/// A backed-up queue keeps only the latest of consecutive pointer moves, with its trace
/// stamp. Everything else goes as it came: the browser scrolls each wheel and touchpad
/// event itself.
fn coalesce(events: Vec<QueuedInput>) -> Vec<QueuedInput> {
    use BrowserInputEvent::Move;
    use QueuedInput::Event;

    let mut merged = Vec::new();
    for event in events {
        match (merged.last_mut(), &event) {
            (
                Some(Event(BrowserInput {
                    lease,
                    event: Move { x, y },
                    trace,
                })),
                Event(BrowserInput {
                    lease: next_lease,
                    event:
                        Move {
                            x: next_x,
                            y: next_y,
                        },
                    trace: next_trace,
                }),
            ) if lease == next_lease => {
                *x = *next_x;
                *y = *next_y;
                *trace = *next_trace;
            }
            _ => merged.push(event),
        }
    }
    merged
}

async fn bind_candidates(rtc: &mut Rtc) -> Result<Vec<Arc<UdpSocket>>> {
    let mut sockets = Vec::new();
    let (mut v4, mut v6) = (0, 0);
    for address in kanto_platform::network::local_addresses() {
        let count = if address.is_ipv4() { &mut v4 } else { &mut v6 };
        if *count == MAX_ADDRESSES_PER_FAMILY {
            continue;
        }
        let Ok(socket) = UdpSocket::bind(SocketAddr::new(address, 0)).await else {
            continue;
        };
        if let Ok(candidate) = Candidate::host(socket.local_addr()?, "udp") {
            rtc.add_local_candidate(candidate);
            sockets.push(Arc::new(socket));
            *count += 1;
        }
    }
    Ok(sockets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(event: BrowserInputEvent) -> QueuedInput {
        QueuedInput::Event(BrowserInput {
            lease: BrowserInputLease([1; 16]),
            event,
            trace: None,
        })
    }
    #[test]
    fn wheel_events_are_never_merged() {
        let wheel = |dy, notch| {
            event(BrowserInputEvent::Wheel {
                x: 0.1,
                y: 0.2,
                dx: 0.0,
                dy,
                notch,
            })
        };
        let events = || vec![wheel(3.0, false), wheel(57.0, true), wheel(57.0, true)];
        assert_eq!(coalesce(events()), events());
    }

    #[test]
    fn moves_keep_only_the_latest_position() {
        let first = event(BrowserInputEvent::Move { x: 0.1, y: 0.2 });
        let last = event(BrowserInputEvent::Move { x: 0.8, y: 0.9 });
        assert_eq!(
            coalesce(vec![first, last]),
            vec![event(BrowserInputEvent::Move { x: 0.8, y: 0.9 })]
        );
        assert!(coalesce(Vec::new()).is_empty());
    }

    #[test]
    fn buttons_keys_and_releases_keep_order_and_split_runs() {
        use BrowserInputEvent::{Button, Key, Move, Wheel};
        let wheel = || {
            event(Wheel {
                x: 0.5,
                y: 0.5,
                dx: 1.0,
                dy: 2.0,
                notch: false,
            })
        };
        let movement = || event(Move { x: 0.2, y: 0.3 });
        let button = |down| {
            event(Button {
                x: 0.5,
                y: 0.5,
                button: 0,
                down,
            })
        };
        let key = |down| {
            event(Key {
                code: "KeyA".into(),
                key: "a".into(),
                down,
            })
        };
        let events = || {
            vec![
                wheel(),
                button(true),
                wheel(),
                button(false),
                wheel(),
                key(true),
                wheel(),
                key(false),
                wheel(),
                QueuedInput::Release,
                wheel(),
                movement(),
                wheel(),
                movement(),
                button(true),
                movement(),
                button(false),
                movement(),
                key(true),
                movement(),
                key(false),
                movement(),
                QueuedInput::Release,
                movement(),
            ]
        };
        assert_eq!(coalesce(events()), events());
    }

    #[test]
    fn each_peer_asks_for_a_key_picture_at_most_every_250_ms() {
        let request = br#"{"request":"key_picture"}"#;
        let start = Instant::now();
        let mut last = None;
        assert!(key_request(request, &mut last, start));
        assert!(!key_request(
            request,
            &mut last,
            start + Duration::from_millis(249)
        ));
        assert!(key_request(
            request,
            &mut last,
            start + Duration::from_millis(250)
        ));
        assert!(!key_request(
            request,
            &mut last,
            start + Duration::from_millis(300)
        ));
        // Anything else on the channel asks for nothing.
        let later = start + Duration::from_secs(5);
        for message in [
            b"{}".as_slice(),
            br#"{"request":"frame"}"#.as_slice(),
            b"not json".as_slice(),
        ] {
            assert!(!key_request(message, &mut last, later));
        }
        assert_eq!(last, Some(start + Duration::from_millis(250)));
    }

    #[tokio::test]
    async fn loopback_is_considered_and_each_address_family_is_bounded() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let addresses = kanto_platform::network::local_addresses();
        assert_eq!(addresses[0], IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(addresses[1], IpAddr::V6(Ipv6Addr::LOCALHOST));

        let mut rtc = RtcConfig::new().build(Instant::now());
        let sockets = bind_candidates(&mut rtc).await.unwrap();
        let v4 = sockets
            .iter()
            .filter(|socket| socket.local_addr().unwrap().is_ipv4())
            .count();
        assert!(v4 <= MAX_ADDRESSES_PER_FAMILY);
        assert!(sockets.len() - v4 <= MAX_ADDRESSES_PER_FAMILY);
    }
}
