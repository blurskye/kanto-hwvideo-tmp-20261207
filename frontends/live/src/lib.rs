//! The live browser picture every viewer shares. While a viewer watches a running
//! browser, the runtime streams the page as H.264 on the session stream and takes pointer
//! and keyboard input on a WebRTC data channel. Everything the viewers have in common lives
//! here: how input maps to page events ([`input`]), the data channel's messages
//! ([`channel`]), what to do with each part of the stream ([`stream`]) and what a viewer
//! reports ([`stats`]). Native viewers also get the decoding thread and the input peer
//! (`native`); the web brings its own decoder and peer behind the same traits.
//!
//! Only the transport and the decoder differ between platforms.

pub mod channel;
pub mod input;
#[cfg(feature = "native")]
pub mod native;
pub mod stats;
pub mod stream;

pub use kanto_video::{
    AccessUnit, DecodeError, Decoder, DecoderKind, Output, Picture, StreamConfig,
};
