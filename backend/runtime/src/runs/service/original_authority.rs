//! Existing service effect/recovery predicate consumes the SAME durable
//! original acceptance checker as writers; no equal-principal fallback.
use crate::{
    runs::context::AdmittedRunRequest,
    storage::db::{queries::runs::original_authority as queries, Database},
};
pub(super) async fn denial(
    database: &Database,
    run: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<Option<&'static str>> {
    Ok((!queries::current(database, run, request).await?).then_some(
        "Original accepted run authority is missing, expired, revoked or changed; no new effect was authorized. Fresh authentication cannot revive it."))
}

#[cfg(test)]
mod tests;
