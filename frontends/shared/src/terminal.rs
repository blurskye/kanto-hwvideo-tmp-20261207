//! The terminal protocol that every client shares: which call to send next, how a reply is
//! checked, and the bytes a key press sends to the shell. Each frontend draws the screen, binds its
//! own keys, and words its own messages.

mod keys;
mod session;

pub use keys::{encode_key, valid_paste, Key, KeyName};
pub use session::{
    check_snapshot, fit_size, snapshot_answers, Call, NotSent, Outcome, TerminalFailure,
    TerminalReply, TerminalRequest, TerminalSession,
};
