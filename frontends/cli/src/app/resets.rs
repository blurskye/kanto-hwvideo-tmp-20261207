//! `kanto resets`: banked quota resets per account, through the same calls Settings > Quota &
//! usage makes.

use super::run_output::one_line;
use crate::connection::{Session, Target};
use kanto_client::connection::ClientError;
use kanto_client::providers::usage_reporting::UsageReportingConnection;
use kanto_contracts::providers::usage::reporting::{
    AccountUsage, RedeemReset, RefreshResetQuota, ResetOperation, ResetState, ResetSupport,
};
use kanto_frontend_shared::presentation::resets::label;
use std::io::Write;

pub(super) async fn run(
    session: &Session,
    target: &Target,
    redeem: Option<String>,
    check: Option<String>,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    if let Some(operation_id) = check {
        let operation = session
            .connection()
            .check_reset(operation_id)
            .await
            .map_err(safe_error)?;
        writeln!(
            output,
            "{} · {}",
            one_line(&operation.operation_id, usize::MAX),
            label(operation.state)
        )?;
        return Ok(());
    }
    let accounts = session
        .connection()
        .usage_accounts()
        .await
        .map_err(safe_error)?;
    if let Some(account_id) = redeem {
        let account = accounts
            .iter()
            .find(|a| a.account_id == account_id)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "No account {}. Run `{}` to list accounts.",
                    one_line(&account_id, usize::MAX),
                    target.command("resets")
                )
            })?;
        return use_reset(session, target, account, output).await;
    }
    if accounts.is_empty() {
        writeln!(output, "No provider accounts yet.")?;
    }
    for account in &accounts {
        writeln!(output, "{}", summary(account))?;
    }
    Ok(())
}

/// Checks the allowance (read-only) so the reset uses current numbers, then uses one reset. The
/// operation ID is printed first: if the reply is lost, `--check` finds the outcome instead of
/// spending another reset.
async fn use_reset(
    session: &Session,
    target: &Target,
    account: &AccountUsage,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(account.reset_support, ResetSupport::Supported { .. }),
        "{} doesn't support banked resets.",
        one_line(&account.label, usize::MAX)
    );
    let quota = session
        .connection()
        .refresh_reset_quota(RefreshResetQuota {
            provider_id: account.provider_id.clone(),
            account_id: account.account_id.clone(),
        })
        .await
        .map_err(safe_error)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let request = RedeemReset {
        provider_id: account.provider_id.clone(),
        account_id: account.account_id.clone(),
        operation_id: format!("cli_{}_{stamp}", std::process::id()),
        expected_quota_revision: quota.revision,
    };
    writeln!(output, "Using a reset ({})", request.operation_id)?;
    output.flush()?;
    let recovery = target.command(&format!("resets --check {}", request.operation_id));
    let operation = session
        .connection()
        .redeem_reset(request)
        .await
        .map_err(|error| {
            let error = safe_error(error);
            anyhow::anyhow!("{error} Run `{recovery}` to see the outcome.")
        })?;
    writeln!(output, "{}", label(operation.state))?;
    redemption_result(&operation, &recovery)
}

fn redemption_result(operation: &ResetOperation, recovery: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(
            operation.state,
            ResetState::Confirmed | ResetState::RecoveryVerified
        ),
        "Reset {}: {} Run `{recovery}` to see the outcome. Do not redeem again automatically.",
        one_line(&operation.operation_id, usize::MAX),
        label(operation.state)
    );
    Ok(())
}

fn safe_error(error: ClientError) -> ClientError {
    match error {
        ClientError::Refused { status, message } => ClientError::Refused {
            status,
            message: one_line(&message, usize::MAX),
        },
        error => error,
    }
}

fn summary(account: &AccountUsage) -> String {
    let resets = match &account.reset_support {
        ResetSupport::Unavailable { .. } => "banked resets not supported".to_owned(),
        ResetSupport::Supported { .. } => {
            match account.quota.as_ref().and_then(|q| q.available_reset_count) {
                Some(count) => format!("{count} banked resets"),
                None => "banked resets unknown".to_owned(),
            }
        }
    };
    let mut line = format!(
        "{} · {} · {} · {resets}",
        one_line(&account.account_id, usize::MAX),
        one_line(&account.label, usize::MAX),
        one_line(&account.provider_id, usize::MAX)
    );
    if let Some(latest) = &account.latest_reset {
        line.push_str(&format!(
            " · last reset {}: {}",
            one_line(&latest.operation_id, usize::MAX),
            label(latest.state)
        ));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::usage::reporting::{ResetOperation, ResetState};

    fn account(support: ResetSupport) -> AccountUsage {
        AccountUsage {
            account_id: "acct".into(),
            provider_id: "openai".into(),
            label: "Work".into(),
            enabled: true,
            plan: None,
            quota: None,
            passive_quota: None,
            cached_usage: None,
            unpriced_credit_quantity: None,
            reset_support: support,
            latest_reset: None,
            reset_history: Vec::new(),
        }
    }

    #[test]
    fn redemption_requires_confirmed_consumption() {
        for state in [
            ResetState::Claimed,
            ResetState::Dispatching,
            ResetState::CheckingOutcome,
            ResetState::NotConsumed,
            ResetState::Confirmed,
            ResetState::RecoveryVerified,
        ] {
            let operation = ResetOperation {
                operation_id: "saved-operation".into(),
                provider_id: "openai".into(),
                account_id: "acct".into(),
                quota_revision: 1,
                state,
                revision: 1,
                updated_at: 0,
            };
            let target = Target::Paired {
                machine: "srv_test".into(),
            };
            let recovery = target.command("resets --check submitted-operation");
            let result = redemption_result(&operation, &recovery);
            assert_eq!(
                result.is_ok(),
                matches!(state, ResetState::Confirmed | ResetState::RecoveryVerified)
            );
            if let Err(error) = result {
                assert!(error
                    .to_string()
                    .contains("kanto --machine srv_test resets --check submitted-operation"));
            }
        }
    }

    #[test]
    fn summary_shows_support_count_and_the_last_reset() {
        let unsupported = account(ResetSupport::Unavailable {
            reason: "no".into(),
            evidence: None,
        });
        assert_eq!(
            summary(&unsupported),
            "acct · Work · openai · banked resets not supported"
        );
        let mut supported = account(ResetSupport::Supported {
            protocol: "Codex reset credits".into(),
        });
        assert_eq!(
            summary(&supported),
            "acct · Work · openai · banked resets unknown"
        );
        supported.latest_reset = Some(ResetOperation {
            operation_id: "o\u{1b}p".into(),
            provider_id: "openai".into(),
            account_id: "acct".into(),
            quota_revision: 1,
            state: ResetState::CheckingOutcome,
            revision: 1,
            updated_at: 0,
        });
        assert!(summary(&supported).ends_with(
            "last reset op: Couldn't confirm the result. The account stays locked until checked."
        ));
    }
}
