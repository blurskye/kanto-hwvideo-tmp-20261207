//! Ordinary tasks use the common authenticated caller/session or device binding.
//! Scheduled occurrences use their separate saved acceptance.
use crate::{identity::Principal, resources::Admission, runs::coordinator::RunContext};

pub(super) async fn begin(
    context: &RunContext<'_>,
    principal: &Principal,
    scheduled: bool,
) -> anyhow::Result<Admission> {
    if scheduled {
        // Reachable only from admit_scheduled with private ScheduledSubmission.
        context
            .handles
            .lifecycle
            .try_admit()
            .ok_or_else(|| anyhow::anyhow!("Runtime stopped before scheduled acceptance."))
    } else {
        crate::runs::admission::original_authority::begin(context, principal).await
    }
}

#[cfg(test)]
mod tests;
