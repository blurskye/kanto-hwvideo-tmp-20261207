//! The input peer: a str0m WebRTC peer whose one data channel carries pointer and
//! keyboard input to the runtime, and requests for key pictures. A wheel turn is one
//! small message.

use crate::channel::{self, InputTransport};
use kanto_contracts::browser::{BrowserInput, MAX_INPUT_MESSAGE};
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use str0m::{
    change::SdpAnswer,
    net::{Protocol, Receive},
    Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig,
};
use tokio::{net::UdpSocket, sync::mpsc};

/// The input data channel. Clones share the same peer.
#[derive(Clone)]
pub struct InputChannel {
    sender: mpsc::Sender<Vec<u8>>,
    open: Arc<AtomicBool>,
}

impl InputChannel {
    /// Sends one input event. False when the channel is not open or is full; the caller
    /// then uses HTTP.
    pub fn send(&self, input: &BrowserInput) -> bool {
        channel::send_input(self, input)
    }

    /// Asks the runtime for a key picture. False when the channel is not open; the caller
    /// then asks over HTTP.
    pub fn want_key(&self) -> bool {
        self.send_message(&channel::key_picture_message())
    }

    /// The data channel is open, so `send` can deliver.
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Relaxed) && !self.sender.is_closed()
    }
}

impl InputTransport for InputChannel {
    fn is_open(&self) -> bool {
        InputChannel::is_open(self)
    }

    fn send_message(&self, message: &[u8]) -> bool {
        InputChannel::is_open(self)
            && message.len() <= MAX_INPUT_MESSAGE
            && self.sender.try_send(message.to_vec()).is_ok()
    }
}

const CONNECT_WAIT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
const DATAGRAM: usize = 2000;
const QUEUE: usize = 256;
const MAX_ADDRESSES_PER_FAMILY: usize = 6;

/// The input peer on this machine's `addresses`. `signal` gets the complete offer SDP
/// and returns the runtime's answer SDP, None when it refused. The work connects and runs
/// the peer, and like the web viewer reconnects when it is refused or drops, backing off
/// from 1 s doubling to 30 s. Dropping the work closes the peer; the runtime then stops
/// counting this viewer as watching.
pub fn peer<S, F>(
    addresses: Vec<IpAddr>,
    signal: S,
) -> (InputChannel, impl Future<Output = ()> + Send + 'static)
where
    S: Fn(String) -> F + Send + Sync + 'static,
    F: Future<Output = Option<String>> + Send + 'static,
{
    let (sender, outgoing) = mpsc::channel(QUEUE);
    let open = Arc::new(AtomicBool::new(false));
    let channel = InputChannel {
        sender,
        open: open.clone(),
    };
    let work = async move {
        let mut outgoing = outgoing;
        let mut wait = RETRY;
        loop {
            let _ = run(&addresses, &signal, &mut outgoing, &open).await;
            if outgoing.is_closed() {
                // Every channel was dropped: nobody can send on a new peer.
                return;
            }
            wait = if open.swap(false, Ordering::Relaxed) {
                RETRY
            } else {
                (wait * 2).min(RETRY_MAX)
            };
            tokio::time::sleep(wait).await;
        }
    };
    (channel, work)
}

async fn run<S, F>(
    addresses: &[IpAddr],
    signal: &S,
    outgoing: &mut mpsc::Receiver<Vec<u8>>,
    open: &AtomicBool,
) -> Option<()>
where
    S: Fn(String) -> F,
    F: Future<Output = Option<String>>,
{
    let mut rtc = RtcConfig::new().clear_codecs().build(Instant::now());
    let sockets = bind_candidates(&mut rtc, addresses).await;
    if sockets.is_empty() {
        return None;
    }
    let mut change = rtc.sdp_api();
    let channel = change.add_channel("input".into());
    let (offer, pending) = change.apply()?;
    let answer = signal(offer.to_sdp_string()).await?;
    let answer = SdpAnswer::from_sdp_string(&answer).ok()?;
    rtc.sdp_api().accept_answer(pending, answer).ok()?;

    let (inbound, mut received) = mpsc::channel(QUEUE);
    let mut readers = tokio::task::JoinSet::new();
    for socket in &sockets {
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
    drop(inbound);
    let started = Instant::now();
    loop {
        let timeout = loop {
            match rtc.poll_output().ok()? {
                Output::Timeout(at) => break at,
                Output::Transmit(transmit) => {
                    if let Some(socket) = sockets
                        .iter()
                        .find(|socket| socket.local_addr().ok() == Some(transmit.source))
                    {
                        let _ = socket.try_send_to(&transmit.contents, transmit.destination);
                    }
                }
                Output::Event(Event::ChannelOpen(id, _)) if id == channel => {
                    open.store(true, Ordering::Relaxed);
                }
                Output::Event(
                    Event::ChannelClose(_)
                    | Event::IceConnectionStateChange(IceConnectionState::Disconnected)
                    | Event::Closed,
                ) => return Some(()),
                Output::Event(_) => {}
            }
        };
        if !rtc.is_alive() || (!open.load(Ordering::Relaxed) && started.elapsed() > CONNECT_WAIT) {
            return Some(());
        }
        tokio::select! {
            message = outgoing.recv() => {
                let message = message?;
                if let Some(mut writer) = rtc.channel(channel) {
                    let _ = writer.write(false, &message);
                }
            }
            datagram = received.recv() => {
                let (local, source, contents) = datagram?;
                if let Ok(receive) = Receive::new(Protocol::Udp, source, local, &contents) {
                    rtc.handle_input(Input::Receive(Instant::now(), receive)).ok()?;
                }
            }
            () = tokio::time::sleep(timeout.saturating_duration_since(Instant::now())) => {
                rtc.handle_input(Input::Timeout(Instant::now())).ok()?;
            }
        }
    }
}

/// One UDP socket and host candidate per local address, at most six per address family.
async fn bind_candidates(rtc: &mut Rtc, addresses: &[IpAddr]) -> Vec<Arc<UdpSocket>> {
    let mut sockets = Vec::new();
    let (mut v4, mut v6) = (0, 0);
    for address in addresses {
        let count = if address.is_ipv4() { &mut v4 } else { &mut v6 };
        if *count == MAX_ADDRESSES_PER_FAMILY {
            continue;
        }
        let Ok(socket) = UdpSocket::bind(SocketAddr::new(*address, 0)).await else {
            continue;
        };
        let Ok(local) = socket.local_addr() else {
            continue;
        };
        if let Ok(candidate) = Candidate::host(local, "udp") {
            rtc.add_local_candidate(candidate);
            sockets.push(Arc::new(socket));
            *count += 1;
        }
    }
    sockets
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::browser::{BrowserInputEvent, BrowserInputLease};

    #[test]
    fn a_channel_that_never_opened_refuses_input_so_http_takes_it() {
        let (channel, _work) = peer(Vec::new(), |_offer| async { None });
        let input = BrowserInput {
            lease: BrowserInputLease([1; 16]),
            event: BrowserInputEvent::Move { x: 0.5, y: 0.5 },
            trace: None,
        };
        assert!(!channel.is_open());
        assert!(!channel.send(&input));
        assert!(!channel.want_key());
        assert!(!channel.clone().send_message(b"{}"));
    }

    #[tokio::test]
    async fn the_work_retries_a_refused_peer_and_ends_once_every_channel_is_gone() {
        let (asked, mut offers) = mpsc::unbounded_channel();
        let (channel, work) = peer(vec![IpAddr::from([127, 0, 0, 1])], move |offer| {
            let _ = asked.send(offer);
            async { None }
        });
        let work = tokio::spawn(work);
        let offer = tokio::time::timeout(Duration::from_secs(10), offers.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(offer.contains("m=application"), "{offer}");
        drop(channel);
        tokio::time::timeout(Duration::from_secs(10), work)
            .await
            .unwrap()
            .unwrap();
    }
}
