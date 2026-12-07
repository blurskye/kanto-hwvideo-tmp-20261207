//! Shared wire-protocol lowering and streaming parsers.
//!
//! Provider modules select a protocol; this module owns no provider identity.

mod extract;
mod replay;
mod request;
mod stream;
mod usage;

pub use extract::{extract_text, normalize_response};
pub use replay::same_responses_item;
pub use request::{
    body_for_model, is_window, reasoning_effort, validate, validate_tool_name, IncompatibleWindow,
    ThinkingWithForcedTools,
};
pub use stream::{ProtocolStreamParser, ProviderStreamParser};
pub use usage::{cache_read_tokens, cache_write_tokens};

pub(crate) use replay::omit_unpaired_calls;
#[cfg(test)]
pub(crate) use stream::MAX_STREAM_LINE_BYTES;
pub(crate) use stream::{validate_response_tool_name, SseEvents};
pub(crate) use usage::{bounded_tokens, token_count, MAX_REPORTED_TOKENS};

#[cfg(test)]
mod tests;
