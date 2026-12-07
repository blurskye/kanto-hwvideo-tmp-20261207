//! Context-usage accounting: token costs and the durable per-chat counters.
use crate::storage::db::{queries::runs as repo, Database};
use kanto_contracts::conversations::sessions::ChatContextUsage;
use kanto_contracts::providers::catalog::ModelPricing;

#[cfg(test)]
mod tests;

pub use repo::load_chat_context_usage;

#[allow(clippy::too_many_arguments)]
pub async fn persist_context_usage(
    database: &Database,
    run_id: &str,
    provider_id: &str,
    model_id: &str,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    context_window: Option<u64>,
    pricing: &ModelPricing,
) -> anyhow::Result<ChatContextUsage> {
    // Adapters report `input_tokens` including cache reads and writes (OpenAI
    // `prompt_tokens`; Anthropic `message_start` adds its cache counters), so the
    // uncached share is the remainder. Saturate on an inconsistent report.
    let uncached_input =
        input_tokens.saturating_sub(cache_read_tokens.saturating_add(cache_write_tokens));
    let input_cost = token_cost(uncached_input, pricing.input);
    let output_cost = token_cost(output_tokens, pricing.output);
    let cache_read_cost = token_cost(cache_read_tokens, pricing.cache_read);
    let cache_write_cost = token_cost(cache_write_tokens, pricing.cache_write);
    repo::persist_context_usage(
        database,
        run_id,
        provider_id,
        model_id,
        stored_count(input_tokens),
        stored_count(output_tokens),
        context_window.map(stored_count),
        input_cost,
        output_cost,
        cache_read_cost,
        cache_write_cost,
    )
    .await
}

/// Stored counters are signed; saturate rather than wrap an out-of-range value.
fn stored_count(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

/// Price observed token counters without treating an unobserved counter as zero.
pub(crate) fn catalog_cost_parts(
    tokens: &kanto_contracts::providers::usage::reporting::Tokens,
    pricing: &ModelPricing,
) -> Option<kanto_contracts::providers::usage::reporting::CostParts> {
    use kanto_contracts::providers::usage::reporting::{CostParts, Subset};
    // An included counter must be subtracted; an additional counter is
    // already outside input. Don't guess when its semantics are unknown.
    let included = |count, semantics| match (count, semantics) {
        (Some(0), _) | (_, Subset::Additional) => Some(0),
        (count, Subset::Included) => count,
        _ => None,
    };
    let input = tokens.input.and_then(|input| {
        input
            .checked_sub(included(
                tokens.cached_input,
                tokens.cached_input_semantics,
            )?)?
            .checked_sub(included(tokens.cache_write, tokens.cache_write_semantics)?)
    });
    let cost = |count: Option<u64>, rate| {
        let value = token_cost(count?, rate)? * 1_000_000.0;
        (value <= 1_000_000_000_000.0).then(|| value.round() as u64)
    };
    let savings_rate = pricing
        .input
        .zip(pricing.cache_read)
        .map(|(input, read)| (input - read).max(0.0));
    let parts = CostParts {
        input: cost(input, pricing.input),
        cache_read: cost(tokens.cached_input, pricing.cache_read),
        cache_write: cost(tokens.cache_write, pricing.cache_write),
        output: cost(tokens.output, pricing.output),
        saved: cost(tokens.cached_input, savings_rate),
    };
    (parts != CostParts::default()).then_some(parts)
}

pub fn token_cost(tokens: u64, per_million: Option<f64>) -> Option<f64> {
    if tokens == 0 {
        Some(0.0)
    } else {
        per_million
            .map(|rate| (tokens as f64 / 1_000_000.0) * rate)
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
    }
}
