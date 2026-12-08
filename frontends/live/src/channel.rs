//! The messages a viewer sends on the live picture's input data channel.

use kanto_contracts::browser::{BrowserInput, MAX_INPUT_MESSAGE};

/// Where input goes: a WebRTC data channel (str0m natively, RTCPeerConnection on the web).
pub trait InputTransport {
    /// The channel is open, so a message sent now can arrive.
    fn is_open(&self) -> bool;
    /// Queues one message. False when the channel is closed or full.
    fn send_message(&self, message: &[u8]) -> bool;
}

/// One input event as its channel message: JSON, at most [`MAX_INPUT_MESSAGE`] bytes.
pub fn input_message(input: &BrowserInput) -> Option<Vec<u8>> {
    serde_json::to_vec(input)
        .ok()
        .filter(|message| message.len() <= MAX_INPUT_MESSAGE)
}

/// [`BrowserChannelRequest::KeyPicture`](kanto_contracts::browser::BrowserChannelRequest)
/// as its channel message: the viewer's decoder needs a key picture to go on.
pub fn key_picture_message() -> Vec<u8> {
    KEY_PICTURE.to_vec()
}

const KEY_PICTURE: &[u8] = br#"{"request":"key_picture"}"#;

/// Sends one input event. False when the channel is closed or full or the event too big:
/// the caller then sends it over HTTP instead.
pub fn send_input(transport: &impl InputTransport, input: &BrowserInput) -> bool {
    transport.is_open()
        && input_message(input).is_some_and(|message| transport.send_message(&message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::browser::{BrowserChannelRequest, BrowserInputEvent, BrowserInputLease};
    use std::cell::RefCell;

    struct Channel {
        open: bool,
        sent: RefCell<Vec<Vec<u8>>>,
    }

    impl InputTransport for Channel {
        fn is_open(&self) -> bool {
            self.open
        }
        fn send_message(&self, message: &[u8]) -> bool {
            self.sent.borrow_mut().push(message.to_vec());
            true
        }
    }

    fn channel(open: bool) -> Channel {
        Channel {
            open,
            sent: RefCell::default(),
        }
    }

    fn input(key: String) -> BrowserInput {
        BrowserInput {
            lease: BrowserInputLease([3; 16]),
            event: BrowserInputEvent::Key {
                code: "KeyA".into(),
                key,
                down: true,
            },
            trace: None,
        }
    }

    #[test]
    fn input_goes_as_bounded_json_only_while_the_channel_is_open() {
        let message = input("a".into());
        let open = channel(true);
        assert!(send_input(&open, &message));
        let sent = open.sent.borrow();
        assert_eq!(
            serde_json::from_slice::<BrowserInput>(&sent[0]).unwrap(),
            message
        );

        let closed = channel(false);
        assert!(!send_input(&closed, &message));
        assert!(closed.sent.borrow().is_empty());

        let huge = input("a".repeat(MAX_INPUT_MESSAGE));
        assert_eq!(input_message(&huge), None);
        let open = channel(true);
        assert!(
            !send_input(&open, &huge),
            "too big for the channel: HTTP takes it"
        );
        assert!(open.sent.borrow().is_empty());
    }

    #[test]
    fn the_key_picture_request_is_the_contract_message() {
        let message = key_picture_message();
        assert_eq!(
            serde_json::from_slice::<BrowserChannelRequest>(&message).unwrap(),
            BrowserChannelRequest::KeyPicture
        );
        assert_eq!(
            message,
            serde_json::to_vec(&BrowserChannelRequest::KeyPicture).unwrap()
        );
        assert!(
            serde_json::from_slice::<BrowserInput>(&message).is_err(),
            "the runtime tries input first, so a request must never read as input"
        );
    }
}
