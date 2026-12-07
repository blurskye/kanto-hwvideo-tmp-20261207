//! The live page picture's input peer for the native viewers: kanto-live's peer,
//! signalled through this client's connection from this machine's addresses. While it is
//! connected the runtime sends the page as H.264 on the session stream, which the viewers
//! decode with [`kanto_live::native::Pipeline`], and the peer's data channel carries
//! pointer and keyboard input.
use crate::browser_sessions::BrowserSessionConnection;
use crate::native::NativeConnection;
use kanto_contracts::browser::{BrowserSessionAction, BrowserSessionRequest, BrowserVideoRequest};
use kanto_live::native::InputChannel;
use std::future::Future;

/// The channel and the work that connects and runs its peer for one viewer of a
/// session. Dropping the work closes the peer; the runtime then stops counting this viewer
/// as watching.
pub fn open(
    connection: NativeConnection,
    profile: String,
    session: u64,
    viewer: u64,
) -> (InputChannel, impl Future<Output = ()> + Send + 'static) {
    let addresses = kanto_platform::network::local_addresses();
    kanto_live::native::peer(addresses, move |offer| {
        let connection = connection.clone();
        let request = BrowserVideoRequest {
            profile: profile.clone(),
            session,
            viewer,
            input_offer: offer,
        };
        async move {
            let answer = connection.browser_session_video(request).await.ok()?.ok()?;
            Some(answer.input_answer)
        }
    })
}

/// Asks the runtime for a key picture over HTTP, for a viewer whose data channel is not
/// open. False when it was refused or did not arrive.
pub fn request_key_picture(
    connection: NativeConnection,
    profile: String,
) -> impl Future<Output = bool> + Send + 'static {
    async move {
        let request = BrowserSessionRequest {
            profile,
            action: BrowserSessionAction::KeyPicture,
        };
        matches!(connection.browser_session(request).await, Ok(Ok(_)))
    }
}
