//! Needs you on the wide dashboard, after the mock's requests: one row per
//! request saying who is asking and where, what it wants, and the buttons that
//! settle it, the most urgent first. Keys and saved resets about to lapse are
//! Upkeep, a list of their own. Results and usage warnings are not rows here.
use super::needs::{clock, first_line, join, known_time, relative, who, Names};
use kanto_contracts::{
    attention::{AttentionFeed, AttentionKind, AttentionRow},
    bots::{BotChangeTarget, BotScope},
    runs::questions::{PendingQuestion, QuestionKind},
    secrets::SecretState,
};

/// What a row is about; it picks the row's mark when no bot picture stands for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Approval,
    Question,
    Failed,
    Connector,
    Blocked,
    SignIn,
    Changes,
    Browser,
    Confirm,
}

impl Kind {
    /// The 16px mark in the row's lead slot.
    pub(crate) const fn icon(self) -> &'static str {
        match self {
            Self::Approval => "shield",
            Self::Question => "chat",
            Self::Failed => "error",
            Self::Connector => "plug",
            Self::Blocked => "calendar",
            Self::SignIn => "key",
            Self::Changes => "branch",
            Self::Browser => "globe",
            Self::Confirm => "calendar",
        }
    }
}

/// The buttons that settle a row, with what their calls need.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Settle {
    /// Deny, then Allow; Allow… when the command does not show whole.
    Decide {
        ask_id: String,
    },
    /// Answer opens a form under the row: a button per option and, when typing
    /// is allowed, a field.
    Answer {
        question_id: String,
        options: Vec<String>,
        other: bool,
    },
    /// A question in several parts is answered in its chat.
    OpenChat,
    /// Dismiss, then Retry.
    Failed {
        event_id: String,
        run_id: String,
    },
    Reconnect {
        connection_id: String,
    },
    /// Fix opens Scheduled.
    Fix,
    /// Sign in opens a dialog that signs this account in again.
    SignIn {
        account_id: String,
        /// The provider's name, as the dialog says it.
        service: String,
    },
    /// Discard, then Review.
    Changes {
        target: BotChangeTarget,
    },
    /// A copy that could not be read: Review only.
    Review,
    /// Open leads to the chat, where the page waits to be taken over.
    Open,
    /// Skip, then Run: a scheduled occurrence that waits for your OK.
    Confirm {
        schedule_id: String,
        revision: i64,
        occurrence_id: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Request {
    pub id: String,
    pub kind: Kind,
    /// Who is asking: a bot, an agent, or the thing that needs fixing.
    pub who: String,
    /// Where it comes from: the chat or the project. Empty when it repeats `who`.
    pub place: String,
    /// What it wants, one line. `command` shows in mono after it.
    pub text: String,
    pub command: Option<String>,
    /// The machine sent the command cut short, so Allow first shows all of it.
    pub cut: bool,
    pub bot_id: Option<String>,
    /// An account's provider mark, for a sign-in.
    pub logo: Option<&'static str>,
    pub chat_id: Option<i64>,
    /// When it started waiting, Unix seconds.
    pub at: i64,
    /// 0 leads: a bot that waits on you. 2 trails: a bot asking about one step.
    pub urgency: u8,
    pub settle: Settle,
}

/// Something to look after soon; the row opens the settings page that fixes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Upkeep {
    pub id: String,
    pub icon: &'static str,
    pub name: String,
    pub text: String,
    /// The word on the right, naming where it gets fixed.
    pub action: &'static str,
    /// The settings section that fixes it.
    pub section: &'static str,
}

/// Every request, most urgent first and newest first within the same urgency.
pub(crate) fn requests(feed: &AttentionFeed, names: &Names) -> Vec<Request> {
    let mut rows: Vec<Request> = open_rows(feed)
        .filter_map(|row| request(row, names))
        .map(|mut row| {
            // A failed chat is named by its title: don't say it twice.
            if row.place == row.who {
                row.place.clear();
            }
            row
        })
        .collect();
    rows.sort_by(|a, b| {
        a.urgency
            .cmp(&b.urgency)
            .then(b.at.cmp(&a.at))
            .then_with(|| a.id.cmp(&b.id))
    });
    rows
}

/// Keys about to lapse, and each account's saved resets about to go unused.
pub(crate) fn upkeep(feed: &AttentionFeed, names: &Names) -> Vec<Upkeep> {
    let mut items: Vec<Upkeep> = Vec::new();
    // Saved resets by account: how many, and when the first one goes.
    let mut resets: Vec<(String, usize, i64)> = Vec::new();
    for row in open_rows(feed) {
        match &row.kind {
            AttentionKind::SecretExpiring {
                name,
                expires_at,
                state,
            } => items.push(Upkeep {
                id: row.event_id.clone(),
                icon: "key",
                name: name.clone(),
                text: expiry(*expires_at, *state, names),
                action: "Renew",
                section: "secrets",
            }),
            AttentionKind::ResetExpiring {
                account_id,
                expires_at,
                ..
            } => match resets.iter_mut().find(|(id, ..)| id == account_id) {
                Some((_, count, first)) => {
                    *count += 1;
                    *first = (*first).min(*expires_at);
                }
                None => resets.push((account_id.clone(), 1, *expires_at)),
            },
            _ => {}
        }
    }
    items.extend(resets.into_iter().map(|(account_id, count, first)| {
        let (provider, account, _) = names.account(&account_id);
        let gone = if known_time(first) {
            format!("gone {}", relative(first, names.now, names.offset_minutes))
        } else {
            "expiry unknown".into()
        };
        Upkeep {
            id: format!("resets:{account_id}"),
            icon: "refresh",
            name: format!("{count} saved reset{}", if count == 1 { "" } else { "s" }),
            text: [join(&provider, &account), gone]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            action: "Usage",
            section: "quota-usage",
        }
    }));
    items
}

/// Rows still open: an informational row leaves once it was seen.
fn open_rows(feed: &AttentionFeed) -> impl Iterator<Item = &AttentionRow> {
    feed.rows
        .iter()
        .filter(|row| !(row.seen && row.kind.informational()))
}

fn request(row: &AttentionRow, names: &Names) -> Option<Request> {
    let chat = row.chat_id.and_then(|id| names.chats.get(&id)).cloned();
    let place = chat
        .clone()
        .unwrap_or_else(|| names.project(row.project_id.as_deref()));
    let base = |kind, who: String, text: String, settle| Request {
        id: row.event_id.clone(),
        kind,
        who,
        place: place.clone(),
        text,
        command: None,
        cut: false,
        bot_id: row.bot_id.clone(),
        logo: None,
        chat_id: row.chat_id,
        at: row.since,
        urgency: 1,
        settle,
    };
    Some(match &row.kind {
        AttentionKind::BotAsk {
            ask_id,
            bot_name,
            action,
            command,
            command_truncated,
            scope,
            ..
        } => {
            let text = if action == "run a command" {
                "Wants to run".to_owned()
            } else {
                format!("Wants to {}", action.to_lowercase())
            };
            let mut need = base(
                Kind::Approval,
                bot_name.clone(),
                text,
                Settle::Decide {
                    ask_id: ask_id.clone(),
                },
            );
            match scope {
                BotScope::Project(id) => need.place = names.project(Some(id)),
                BotScope::Secret(name) => need.place = name.clone(),
                _ => {}
            }
            need.command = command.clone().filter(|command| !command.trim().is_empty());
            need.cut = need.command.is_some() && *command_truncated == Some(true);
            // A bot asking for a project waits on the answer; any other ask is about one step.
            need.urgency = if matches!(scope, BotScope::Project(_) | BotScope::AllProjects) {
                0
            } else {
                2
            };
            need
        }
        AttentionKind::Question { question } => base(
            Kind::Question,
            who(names.bot(row.bot_id.as_deref()), question, names),
            question
                .questions
                .iter()
                .map(|part| part.question.as_str())
                .collect::<Vec<_>>()
                .join(" · "),
            answer(question),
        ),
        AttentionKind::FailedRun {
            run_id,
            title,
            message,
            ..
        } => base(
            Kind::Failed,
            title.clone(),
            first_line(message),
            Settle::Failed {
                event_id: row.event_id.clone(),
                run_id: run_id.clone(),
            },
        ),
        AttentionKind::ConnectorDown {
            connection_id,
            explanation,
            ..
        } => base(
            Kind::Connector,
            names
                .services
                .get(connection_id)
                .cloned()
                .or_else(|| names.bot(row.bot_id.as_deref()))
                .unwrap_or_else(|| "Connection".into()),
            first_line(explanation),
            Settle::Reconnect {
                connection_id: connection_id.clone(),
            },
        ),
        AttentionKind::ScheduleBlocked { title, reason, .. } => base(
            Kind::Blocked,
            title.clone(),
            first_line(reason),
            Settle::Fix,
        ),
        AttentionKind::AccountSignIn {
            account_id, label, ..
        } => {
            let (provider, account, logo) = names.account(account_id);
            let account = if account.is_empty() {
                label.clone()
            } else {
                account
            };
            let mut need = base(
                Kind::SignIn,
                join(&provider, &account),
                "Signed out. Runs on it fail until you sign in.".into(),
                Settle::SignIn {
                    account_id: account_id.clone(),
                    service: provider.clone(),
                },
            );
            need.logo = logo;
            need
        }
        AttentionKind::Changes {
            target,
            scan_fault,
            files,
            ..
        } => copy(row, target, scan_fault.as_deref(), *files, names),
        AttentionKind::BrowserTakeover { reason, .. } => base(
            Kind::Browser,
            names
                .bot(row.bot_id.as_deref())
                .unwrap_or_else(|| place.clone()),
            first_line(reason),
            Settle::Open,
        ),
        AttentionKind::ScheduleConfirm {
            schedule_id,
            revision,
            occurrence_id,
            title,
        } => base(
            Kind::Confirm,
            title.clone(),
            format!(
                "Was due at {}. Run it now?",
                clock(row.since, names.offset_minutes)
            ),
            Settle::Confirm {
                schedule_id: schedule_id.clone(),
                revision: *revision,
                occurrence_id: occurrence_id.clone(),
            },
        ),
        AttentionKind::QuotaLow { .. }
        | AttentionKind::SecretExpiring { .. }
        | AttentionKind::ResetExpiring { .. } => return None,
    })
}

/// One question with one pick, or free text, is answered in the row; the rest in the chat.
fn answer(question: &PendingQuestion) -> Settle {
    let [only] = question.questions.as_slice() else {
        return Settle::OpenChat;
    };
    let options: Vec<String> = match only.kind {
        QuestionKind::Choice if !only.multi_select => {
            only.options.iter().map(|o| o.label.clone()).collect()
        }
        QuestionKind::Choice => return Settle::OpenChat,
        _ => Vec::new(),
    };
    let other = only.allow_other || options.is_empty();
    Settle::Answer {
        question_id: question.id.clone(),
        options,
        other,
    }
}

/// What a bot left in its own copy of a project, not merged yet.
fn copy(
    row: &AttentionRow,
    target: &BotChangeTarget,
    scan_fault: Option<&str>,
    count: u32,
    names: &Names,
) -> Request {
    let files = format!("{count} {}", if count == 1 { "file" } else { "files" });
    Request {
        id: row.event_id.clone(),
        kind: Kind::Changes,
        who: names
            .bot(Some(&target.bot_id))
            .unwrap_or_else(|| target.bot_id.clone()),
        place: names.project(Some(&target.project_id)),
        text: scan_fault
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Changed {files} in its copy")),
        command: None,
        cut: false,
        bot_id: Some(target.bot_id.clone()),
        logo: None,
        chat_id: row.chat_id,
        at: row.since,
        urgency: 1,
        settle: if scan_fault.is_some() {
            Settle::Review
        } else {
            Settle::Changes {
                target: target.clone(),
            }
        },
    }
}

fn expiry(expires_at: Option<i64>, state: SecretState, names: &Names) -> String {
    match (state, expires_at) {
        (SecretState::Revoked, _) => "Revoked".into(),
        (SecretState::Unavailable, _) => "Unavailable".into(),
        (_, Some(at)) if !known_time(at) => "Expiry unknown".into(),
        (_, Some(at)) if at <= names.now => "Expired".into(),
        (_, Some(at)) => format!(
            "Expires {}",
            relative(at.max(names.now + 60), names.now, names.offset_minutes)
        ),
        (SecretState::Expired, None) => "Expired".into(),
        (SecretState::Configured, None) => "Expires soon".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::needs::DAY;
    use super::*;
    use kanto_contracts::runs::questions::{Question, QuestionOption, QuestionStatus};

    fn question(id: &str, options: &[&str], multi: bool) -> PendingQuestion {
        PendingQuestion {
            id: id.into(),
            chat_id: 4,
            run_id: format!("run-{id}"),
            tool_call_id: "call".into(),
            handoff: None,
            questions: vec![Question {
                question: "Which split?".into(),
                header: None,
                options: options
                    .iter()
                    .map(|label| QuestionOption {
                        label: (*label).into(),
                        description: None,
                    })
                    .collect(),
                multi_select: multi,
                kind: if options.is_empty() {
                    QuestionKind::Text
                } else {
                    QuestionKind::Choice
                },
                allow_other: false,
            }],
            created_at: 100,
            answers: None,
            answered_at: None,
            status: QuestionStatus::Pending,
        }
    }
    fn row(event_id: &str, kind: AttentionKind, since: i64) -> AttentionRow {
        AttentionRow {
            event_id: event_id.into(),
            kind,
            bot_id: None,
            project_id: Some("dir-1".into()),
            chat_id: Some(4),
            since,
            seen: false,
        }
    }
    fn ask(id: &str, scope: BotScope, truncated: bool) -> AttentionKind {
        AttentionKind::BotAsk {
            ask_id: id.into(),
            run_id: "run".into(),
            bot_name: "Forge".into(),
            action: "run a command".into(),
            command: Some("git push origin main".into()),
            command_truncated: Some(truncated),
            scope,
        }
    }
    fn names() -> Names {
        Names {
            projects: [("dir-1".to_owned(), "Kanto".to_owned())].into(),
            chats: [(4, "Review the docs".to_owned())].into(),
            now: 10 * DAY,
            ..Names::default()
        }
    }
    fn feed(rows: Vec<AttentionRow>) -> AttentionFeed {
        AttentionFeed {
            count: rows.len() as u32,
            rows,
        }
    }

    #[test]
    fn dashboard_requests_lead_with_a_waiting_bot_then_newest_first() {
        let mut project = ask("p", BotScope::Project("dir-1".into()), false);
        if let AttentionKind::BotAsk {
            action, command, ..
        } = &mut project
        {
            *action = "change project files".into();
            *command = None;
        }
        let failed = AttentionKind::FailedRun {
            run_id: "r1".into(),
            title: "Review the docs".into(),
            message: "Three links return 404.\nmore".into(),
            settled_at: 50,
        };
        let rows = requests(
            &feed(vec![
                row("bot-ask:c", ask("c", BotScope::Commands, true), 900),
                row("run-failed:r1", failed, 300),
                row("bot-ask:p", project, 100),
                row(
                    "question:q",
                    AttentionKind::Question {
                        question: question("q", &[], false),
                    },
                    500,
                ),
                row(
                    "confirm:o",
                    AttentionKind::ScheduleConfirm {
                        schedule_id: "s".into(),
                        revision: 2,
                        occurrence_id: "o".into(),
                        title: "Digest".into(),
                    },
                    800,
                ),
            ]),
            &names(),
        );
        let order: Vec<_> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            order,
            [
                "bot-ask:p",
                "confirm:o",
                "question:q",
                "run-failed:r1",
                "bot-ask:c"
            ],
            "a bot that waits leads; a bot asking about one step trails"
        );
        assert_eq!(rows[0].text, "Wants to change project files");
        assert_eq!(rows[0].place, "Kanto");
        assert_eq!(rows[0].command, None);
        assert_eq!(rows[1].who, "Digest");
        assert!(rows[1].text.starts_with("Was due at "));
        assert_eq!(
            rows[1].settle,
            Settle::Confirm {
                schedule_id: "s".into(),
                revision: 2,
                occurrence_id: "o".into()
            }
        );
        let rows = &rows[1..];
        assert_eq!(
            rows[1].who, "Review the docs",
            "the chat names an unknown agent"
        );
        assert_eq!(rows[1].place, "", "where repeats who");
        assert_eq!(
            rows[1].settle,
            Settle::Answer {
                question_id: "q".into(),
                options: Vec::new(),
                other: true
            }
        );
        assert_eq!(rows[2].who, "Review the docs");
        assert_eq!(rows[2].place, "", "a failed chat is named once");
        assert_eq!(rows[2].text, "Three links return 404.");
        assert_eq!(rows[3].text, "Wants to run");
        assert_eq!(rows[3].command.as_deref(), Some("git push origin main"));
        assert!(rows[3].cut, "the machine cut the command short");
        assert_eq!(rows[3].kind.icon(), "shield");
    }

    #[test]
    fn dashboard_questions_answer_in_place_only_with_one_pick() {
        let pick = |options: &[&str], multi| {
            requests(
                &feed(vec![row(
                    "question:q",
                    AttentionKind::Question {
                        question: question("q", options, multi),
                    },
                    1,
                )]),
                &names(),
            )
            .remove(0)
            .settle
        };
        assert_eq!(
            pick(&["2025", "2026"], false),
            Settle::Answer {
                question_id: "q".into(),
                options: vec!["2025".into(), "2026".into()],
                other: false
            }
        );
        assert_eq!(pick(&["a", "b"], true), Settle::OpenChat);
    }

    #[test]
    fn dashboard_copies_and_sign_ins_read_as_requests() {
        let change = AttentionKind::Changes {
            target: BotChangeTarget {
                bot_id: "kanto".into(),
                project_id: "dir-1".into(),
            },
            revision: "r".into(),
            scan_fault: None,
            files: 1,
            added: 3,
            removed: 0,
            branch: None,
        };
        let names = Names {
            bots: [("kanto".to_owned(), "Kanto Bot".to_owned())].into(),
            ..names()
        };
        let rows = requests(
            &feed(vec![
                row(
                    "sign-in:a",
                    AttentionKind::AccountSignIn {
                        account_id: "a".into(),
                        provider_id: "openai".into(),
                        label: "work".into(),
                    },
                    9,
                ),
                row("changes:kanto:dir-1", change, 7),
            ]),
            &names,
        );
        assert_eq!(rows[0].who, "Account · work");
        assert_eq!(
            rows[0].text,
            "Signed out. Runs on it fail until you sign in."
        );
        assert!(matches!(&rows[0].settle, Settle::SignIn { account_id, .. } if account_id == "a"));
        assert_eq!(rows[1].who, "Kanto Bot");
        assert_eq!(rows[1].place, "Kanto");
        assert_eq!(rows[1].text, "Changed 1 file in its copy");
        assert!(matches!(rows[1].settle, Settle::Changes { .. }));
    }

    #[test]
    fn dashboard_upkeep_holds_keys_and_saved_resets_by_account() {
        let reset = |at| AttentionKind::ResetExpiring {
            account_id: "a".into(),
            benefit_id: format!("b{at}"),
            expires_at: at,
        };
        let names = names();
        let now = names.now;
        let items = upkeep(
            &feed(vec![
                row(
                    "secret:gh",
                    AttentionKind::SecretExpiring {
                        name: "GITHUB_TOKEN".into(),
                        expires_at: Some(now + 3 * DAY),
                        state: SecretState::Configured,
                    },
                    0,
                ),
                row("reset:1", reset(now + 2 * DAY), 0),
                row("reset:2", reset(now + DAY), 0),
                row(
                    "secret:old",
                    AttentionKind::SecretExpiring {
                        name: "OLD".into(),
                        expires_at: Some(now - 5),
                        state: SecretState::Configured,
                    },
                    0,
                ),
            ]),
            &names,
        );
        let lines: Vec<_> = items
            .iter()
            .map(|item| (item.name.as_str(), item.text.as_str(), item.action))
            .collect();
        assert_eq!(
            lines,
            [
                ("GITHUB_TOKEN", "Expires in 3d", "Renew"),
                ("OLD", "Expired", "Renew"),
                ("2 saved resets", "Account · gone in 1d", "Usage"),
            ]
        );
        assert!(requests(&feed(vec![row("reset:1", reset(now), 0)]), &names).is_empty());
    }
}
