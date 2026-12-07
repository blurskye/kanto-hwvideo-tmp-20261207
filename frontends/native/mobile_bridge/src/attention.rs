//! What needs the owner: the machine's list of waiting questions, failed runs, broken
//! connectors, schedules and upkeep, and the seen mark that clears one on every device.
//! The runtime computes the rows; this maps them to the values the app shows, with the
//! connector's service and the account's provider and label named for the row.

use crate::api::{AttentionAccount, AttentionFeed, AttentionKind, AttentionRow, SecretCondition};
use crate::machines::{self, describe};
use crate::transcript::prompts;
use kanto_client::{
    attention::AttentionConnection, connectors::ConnectorConnection,
    providers::usage_reporting::UsageReportingConnection,
};
use kanto_contracts::{
    attention as wire, providers::inventory::find_provider, secrets::SecretState,
};
use kanto_frontend_shared::presentation::connectors::status_label;
use std::collections::BTreeMap;

pub(crate) async fn list(machine_id: String) -> Result<AttentionFeed, String> {
    let connection = machines::connection(&machine_id)?;
    let feed = connection.attention().await.map_err(describe)?;
    let names = Names::read(&connection, &feed.rows).await;
    Ok(AttentionFeed {
        count: feed.count,
        rows: feed
            .rows
            .into_iter()
            .map(|value| row(value, &names))
            .collect(),
    })
}

pub(crate) async fn dismiss(machine_id: String, event_id: String) -> Result<(), String> {
    machines::connection(&machine_id)?
        .dismiss_attention(event_id)
        .await
        .map_err(describe)
}

/// What the rows refer to by id. Read only for the rows that need it; a name that
/// cannot be read falls back to the id, as the web's rows do.
#[derive(Default)]
struct Names {
    /// A connection's service ("Telegram"), by connection id.
    services: BTreeMap<String, String>,
    /// Provider id and account label, by account id.
    accounts: BTreeMap<String, (String, String)>,
}

impl Names {
    async fn read(
        connection: &kanto_client::iroh::IrohConnection,
        rows: &[wire::AttentionRow],
    ) -> Self {
        use wire::AttentionKind as Wire;
        let mut names = Self::default();
        if rows
            .iter()
            .any(|row| matches!(row.kind, Wire::ConnectorDown { .. }))
        {
            if let Ok(views) = connection.connectors().await {
                names.services = views
                    .into_iter()
                    .map(|view| {
                        (
                            view.definition.id,
                            view.definition.draft.service.label().to_owned(),
                        )
                    })
                    .collect();
            }
        }
        if rows
            .iter()
            .any(|row| matches!(row.kind, Wire::QuotaLow { .. } | Wire::ResetExpiring { .. }))
        {
            if let Ok(accounts) = connection.usage_accounts().await {
                names.accounts = accounts
                    .into_iter()
                    .map(|account| (account.account_id, (account.provider_id, account.label)))
                    .collect();
            }
        }
        names
    }

    /// The provider's name, the account's label and the provider's mark. An unknown
    /// account shows its id and no label.
    fn account(&self, id: &str) -> AttentionAccount {
        match self.accounts.get(id) {
            Some((provider, label)) => named_account(id, provider, label),
            None => AttentionAccount {
                account_id: id.to_owned(),
                provider: id.to_owned(),
                label: String::new(),
                logo_svg: None,
            },
        }
    }
}

fn named_account(id: &str, provider_id: &str, label: &str) -> AttentionAccount {
    let provider = find_provider(provider_id);
    AttentionAccount {
        account_id: id.to_owned(),
        provider: provider.map_or(provider_id, |entry| entry.label).to_owned(),
        label: label.to_owned(),
        logo_svg: provider.map(|entry| entry.logo_svg.to_owned()),
    }
}

fn row(row: wire::AttentionRow, names: &Names) -> AttentionRow {
    AttentionRow {
        event_id: row.event_id,
        kind: kind(row.kind, names),
        bot_id: row.bot_id,
        project_id: row.project_id,
        chat_id: row.chat_id,
        since: row.since,
        seen: row.seen,
    }
}

fn kind(kind: wire::AttentionKind, names: &Names) -> AttentionKind {
    use wire::AttentionKind as Wire;
    match kind {
        Wire::BotAsk {
            ask_id,
            run_id,
            bot_name,
            action,
            command,
            command_truncated,
            scope,
        } => AttentionKind::BotAsk {
            ask_id,
            run_id,
            bot_name,
            action,
            command_truncated: command_truncated.unwrap_or_else(|| {
                // Older daemons didn't say whether a full preview was cut.
                command
                    .as_ref()
                    .is_some_and(|text| text.chars().nth(4095).is_some())
            }),
            command,
            scope: scope.key(),
        },
        Wire::Question { question } => AttentionKind::Question {
            question_id: question.id.clone(),
            prompts: prompts(&question),
            handoff: question.handoff.map(|target| target.label().into()),
        },
        Wire::FailedRun {
            run_id,
            title,
            message,
            settled_at,
        } => AttentionKind::FailedRun {
            run_id,
            title,
            message,
            settled_at,
        },
        Wire::Changes {
            target,
            revision,
            files,
            added,
            removed,
            branch,
            scan_fault,
        } => AttentionKind::Changes {
            bot_id: target.bot_id,
            project_id: target.project_id,
            revision,
            files,
            added,
            removed,
            branch,
            scan_fault,
        },
        Wire::ConnectorDown {
            connection_id,
            status,
            explanation,
        } => AttentionKind::ConnectorDown {
            service: names
                .services
                .get(&connection_id)
                .cloned()
                .unwrap_or_default(),
            connection_id,
            status: status_label(status).to_owned(),
            explanation,
        },
        Wire::ScheduleConfirm {
            schedule_id,
            revision,
            occurrence_id,
            title,
        } => AttentionKind::ScheduleConfirm {
            schedule_id,
            revision,
            occurrence_id,
            title,
        },
        Wire::ScheduleBlocked {
            schedule_id,
            revision,
            title,
            reason,
        } => AttentionKind::ScheduleBlocked {
            schedule_id,
            revision,
            title,
            reason,
        },
        Wire::BrowserTakeover {
            profile,
            page,
            url,
            reason,
        } => AttentionKind::BrowserTakeover {
            profile,
            session: page.session,
            tab: page.tab,
            url,
            reason,
        },
        Wire::SecretExpiring {
            name,
            expires_at,
            state,
        } => AttentionKind::SecretExpiring {
            name,
            expires_at,
            state: match state {
                SecretState::Configured => SecretCondition::Configured,
                SecretState::Expired => SecretCondition::Expired,
                SecretState::Revoked => SecretCondition::Revoked,
                SecretState::Unavailable => SecretCondition::Unavailable,
            },
        },
        Wire::AccountSignIn {
            account_id,
            provider_id,
            label,
        } => AttentionKind::AccountSignIn {
            account: named_account(&account_id, &provider_id, &label),
        },
        Wire::QuotaLow {
            account_id,
            window,
            used_percent,
            resets_at,
        } => AttentionKind::QuotaLow {
            account: names.account(&account_id),
            window,
            used_percent,
            resets_at,
        },
        Wire::ResetExpiring {
            account_id,
            benefit_id,
            expires_at,
        } => AttentionKind::ResetExpiring {
            account: names.account(&account_id),
            benefit_id,
            expires_at,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_bot_ask_keeps_its_id_and_command() {
        let kind = kind(
            wire::AttentionKind::BotAsk {
                ask_id: "ask".into(),
                run_id: "run".into(),
                bot_name: "Bot".into(),
                action: "run a command".into(),
                command: Some("git status".into()),
                command_truncated: Some(false),
                scope: kanto_contracts::bots::BotScope::Commands,
            },
            &Names::default(),
        );
        assert!(
            matches!(kind, AttentionKind::BotAsk { ask_id, command: Some(command), .. }
            if ask_id == "ask" && command == "git status")
        );
    }

    #[test]
    fn schedule_confirmation_keeps_the_decision_identity() {
        assert_eq!(
            kind(
                wire::AttentionKind::ScheduleConfirm {
                    schedule_id: "schedule".into(),
                    revision: 12,
                    occurrence_id: "occurrence".into(),
                    title: "Morning review".into(),
                },
                &Names::default(),
            ),
            AttentionKind::ScheduleConfirm {
                schedule_id: "schedule".into(),
                revision: 12,
                occurrence_id: "occurrence".into(),
                title: "Morning review".into(),
            }
        );
    }

    #[test]
    fn browser_takeover_keeps_the_session_and_tab() {
        assert_eq!(
            kind(
                wire::AttentionKind::BrowserTakeover {
                    profile: "work".into(),
                    page: kanto_contracts::browser::BrowserPage {
                        session: 42,
                        tab: 7,
                    },
                    url: None,
                    reason: "Sign in".into(),
                },
                &Names::default(),
            ),
            AttentionKind::BrowserTakeover {
                profile: "work".into(),
                session: 42,
                tab: 7,
                url: None,
                reason: "Sign in".into(),
            }
        );
    }

    #[test]
    fn a_secret_row_carries_the_name_and_state_only() {
        let AttentionKind::SecretExpiring { name, state, .. } = kind(
            wire::AttentionKind::SecretExpiring {
                name: "GITHUB_TOKEN".into(),
                expires_at: Some(5),
                state: SecretState::Expired,
            },
            &Names::default(),
        ) else {
            panic!("a secret stays a secret");
        };
        assert_eq!(name, "GITHUB_TOKEN");
        assert_eq!(state, SecretCondition::Expired);
    }

    #[test]
    fn changes_keep_the_revision_identity_and_counts() {
        let mapped = row(
            wire::AttentionRow {
                event_id: "changes:rev".into(),
                kind: wire::AttentionKind::Changes {
                    target: kanto_contracts::bots::BotChangeTarget {
                        bot_id: "bot".into(),
                        project_id: "project".into(),
                    },
                    revision: "rev".into(),
                    scan_fault: None,
                    files: 2,
                    added: 4,
                    removed: 1,
                    branch: Some("bot/teammate".into()),
                },
                bot_id: Some("bot".into()),
                project_id: Some("project".into()),
                chat_id: Some(9),
                since: 30,
                seen: false,
            },
            &Names::default(),
        );
        assert_eq!(mapped.event_id, "changes:rev");
        assert_eq!(mapped.chat_id, Some(9));
        assert_eq!(
            mapped.kind,
            AttentionKind::Changes {
                bot_id: "bot".into(),
                project_id: "project".into(),
                revision: "rev".into(),
                files: 2,
                added: 4,
                removed: 1,
                branch: Some("bot/teammate".into()),
                scan_fault: None,
            }
        );
    }

    #[test]
    fn rows_name_the_connector_service_and_the_account() {
        let names = Names {
            services: [("c1".to_owned(), "Telegram".to_owned())].into(),
            accounts: [("acc".to_owned(), ("openai".to_owned(), "Work".to_owned()))].into(),
        };
        let AttentionKind::ConnectorDown { service, .. } = kind(
            wire::AttentionKind::ConnectorDown {
                connection_id: "c1".into(),
                status: kanto_contracts::connectors::ConnectorStatus::Disconnected,
                explanation: "Token revoked".into(),
            },
            &names,
        ) else {
            panic!("a connector stays a connector");
        };
        assert_eq!(service, "Telegram");
        let AttentionKind::QuotaLow { account, .. } = kind(
            wire::AttentionKind::QuotaLow {
                account_id: "acc".into(),
                window: "Weekly".into(),
                used_percent: 91.0,
                resets_at: None,
            },
            &names,
        ) else {
            panic!("a quota row stays a quota row");
        };
        assert_eq!(account.label, "Work");
        assert_eq!(account.provider, "OpenAI");
        assert!(account.logo_svg.is_some());
        // A sign-in row names the provider without looking up the account.
        let AttentionKind::AccountSignIn { account } = kind(
            wire::AttentionKind::AccountSignIn {
                account_id: "gone".into(),
                provider_id: "openai".into(),
                label: "Personal".into(),
            },
            &names,
        ) else {
            panic!("a sign-in row stays a sign-in row");
        };
        assert_eq!(
            (account.provider.as_str(), account.label.as_str()),
            ("OpenAI", "Personal")
        );
        assert!(account.logo_svg.is_some());
    }
}
