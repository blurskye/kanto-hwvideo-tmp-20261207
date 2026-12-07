//! The native viewers' live picture: the decoding thread that keeps only the newest
//! picture, and the str0m peer whose data channel carries input. The desktop and phone apps
//! and the latency checks run these; the web has its own.

mod peer;
mod pipeline;

pub use peer::{peer, InputChannel};
pub use pipeline::{LiveFrame, Pipeline, MAX_BACKLOG};
