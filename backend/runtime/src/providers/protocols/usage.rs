//! Cache token usage extraction across provider wire formats.

use serde_json::Value;

pub(crate) const MAX_REPORTED_TOKENS: u64 = 1_000_000_000_000;

pub(crate) fn bounded_tokens(tokens: u64) -> Option<u64> {
    (tokens <= MAX_REPORTED_TOKENS).then_some(tokens)
}

pub(crate) fn token_count(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64).and_then(bounded_tokens)
}

pub fn cache_read_tokens(usage: &Value) -> Option<u64> {
    [
        "/prompt_tokens_details/cached_tokens",
        "/input_tokens_details/cached_tokens",
        "/cache_read_input_tokens",
        "/cached_tokens",
    ]
    .into_iter()
    .find_map(|path| token_count(usage.pointer(path)))
}

pub fn cache_write_tokens(usage: &Value) -> Option<u64> {
    [
        "/input_tokens_details/cache_write_tokens",
        "/cache_creation_input_tokens",
        "/cache_write_input_tokens",
        "/cache_write_tokens",
    ]
    .into_iter()
    .find_map(|path| token_count(usage.pointer(path)))
}
