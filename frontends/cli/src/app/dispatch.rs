//! Parse CLI arguments, attach to the selected runtime and dispatch commands.

use super::{
    goal::run_goal,
    prompt::run_prompt,
    run_output::{consume_run, Answers},
    workflows,
};
use super::{original, parse_thinking, PromptOptions};
use crate::{
    cli::{Cli, Command, LaunchMode, RunSelection},
    connection,
};
use kanto_client::conversations::ConversationConnection;
use kanto_contracts::configuration::Codemode;
use std::io::{IsTerminal, Read, Write};

pub(super) async fn run_with_io<I, R, W, E>(
    args: I,
    mut input: R,
    mut output: W,
    mut error: E,
    output_is_terminal: bool,
) -> anyhow::Result<()>
where
    I: IntoIterator<Item = String>,
    R: Read,
    W: Write,
    E: Write,
{
    let mut cli = Cli::parse_from_args(args)?;
    if matches!(
        &cli.command,
        Some(Command::Attachments { read: Some(_), .. })
    ) {
        anyhow::ensure!(
            !output_is_terminal,
            "Redirect the attachment to a file, for example: kanto attachments --read ID > attachment"
        );
    }
    // Questions are answered only from a terminal; anything else stops and says how.
    let interactive = std::io::stdin().is_terminal();
    let files = crate::attachments::capture(&cli.attachments)?;
    let upload_files = match &cli.command {
        Some(Command::Attachments {
            upload: Some(path), ..
        }) => crate::attachments::capture(std::slice::from_ref(path))?,
        _ => Vec::new(),
    };
    if let Some(Command::Machines { command }) = &cli.command {
        return super::machines::run(command.clone(), &mut input, &mut output, &mut error).await;
    }
    let connection::Opened {
        session,
        target,
        label,
    } = match cli.machine.as_deref() {
        Some(machine) => connection::paired(machine).await?,
        None => {
            let daemon = connection::attach().await?;
            if cli.launch_mode() == LaunchMode::Gui {
                return crate::gui::run().await;
            }
            if cli.launch_mode() == LaunchMode::Headless {
                writeln!(
                    output,
                    "{} · installation {} · instance {}",
                    daemon.ready.origin, daemon.ready.installation_id, daemon.ready.instance_id
                )?;
                return Ok(());
            }
            if let Some(Command::Login { username }) = &cli.command {
                return connection::login(&daemon, username, &mut error).await;
            }
            if matches!(cli.command, Some(Command::Web)) {
                return connection::open_web(&daemon, &mut output).await;
            }
            if matches!(cli.command, Some(Command::Doctor)) {
                writeln!(
                    output,
                    "Kanto Bot daemon\norigin: {}\ninstallation: {}\ninstance: {}\nsetup required: {}",
                    daemon.ready.origin,
                    daemon.ready.installation_id,
                    daemon.ready.instance_id,
                    daemon.ready.setup_required
                )?;
                let session = connection::authenticated(&daemon).await?;
                let count = session
                    .connection()
                    .list_installed_extensions()
                    .await?
                    .len();
                writeln!(
                    output,
                    "user: {}\ninstalled extensions: {count}",
                    session.context().principal_id
                )?;
                return Ok(());
            }
            connection::attached(&daemon).await?
        }
    };
    if let Some(options) = take_prompt_options(&mut cli, files)? {
        let result = run_prompt(
            &session,
            &target,
            options,
            &mut output,
            &mut error,
            interactive.then_some(Answers::Terminal),
        )
        .await;
        return original::inspect_unconfirmed(
            result,
            &session,
            &target,
            &mut input,
            interactive,
            &mut output,
            &mut error,
        )
        .await;
    }
    match cli.command {
        Some(Command::Attachments {
            upload: _,
            read,
            retire,
            claim,
        }) => {
            use kanto_client::attachments::AttachmentConnection;
            let project_directory = connection::project_for_run(&session).await?;
            if let Some(id) = read {
                crate::attachments::download(&session, project_directory, id, &mut output).await?;
            } else if let Some(id) = retire {
                session
                    .connection()
                    .retire_attachment(project_directory, id)
                    .await?;
                writeln!(output, "Removed.")?;
            } else if let Some(id) = claim {
                let a = session
                    .connection()
                    .claim_attachment(project_directory, id)
                    .await?;
                writeln!(output, "{}", serde_json::to_string(&a)?)?;
            } else if !upload_files.is_empty() {
                let rows =
                    crate::attachments::upload(&session, project_directory, None, upload_files)
                        .await?;
                writeln!(output, "{}", serde_json::to_string(&rows)?)?;
            } else {
                let rows = session.connection().attachments(project_directory).await?;
                writeln!(output, "{}", serde_json::to_string(&rows)?)?;
            }
            Ok(())
        }
        Some(Command::Configuration { save }) => {
            use kanto_client::configuration::ConfigurationConnection;
            let value = if let Some(path) = save {
                const LIMIT: u64 = 1024 * 1024;
                let mut bytes = Vec::new();
                if path == std::path::Path::new("-") {
                    input.by_ref().take(LIMIT + 1).read_to_end(&mut bytes)?;
                } else {
                    kanto_platform::native_files::open_regular_file(&path)?
                        .take(LIMIT + 1)
                        .read_to_end(&mut bytes)?;
                }
                anyhow::ensure!(bytes.len() as u64 <= LIMIT, "Configuration exceeds 1 MiB.");
                let value = serde_json::from_slice(&bytes)?;
                session.connection().save_configuration(value).await?
            } else {
                session.connection().load_configuration().await?
            };
            writeln!(output, "{}", serde_json::to_string_pretty(&value)?)?;
            Ok(())
        }
        None | Some(Command::Chat | Command::Tui) => {
            let state = crate::tui::TuiState {
                connection: session,
                runtime: Some(tokio::runtime::Handle::current()),
                no_color: cli.no_color || std::env::var_os("NO_COLOR").is_some(),
                access: cli.access,
                codemode: cli.codemode.unwrap_or_default(),
            };
            match target {
                // Only the verified local attach enables the local editor handoff.
                connection::Target::ThisComputer { installation_id } => {
                    crate::tui::run_with_local_editor(state, installation_id)
                }
                connection::Target::Paired { machine } => {
                    crate::tui::run_paired(state, machine, label)
                }
            }
        }
        Some(Command::Resume { chat, json }) => {
            let active = session
                .active_run(chat)
                .await
                .into_current(&session)?
                .ok_or_else(|| anyhow::anyhow!("Chat {chat} has no active run."))?;
            consume_run(
                &session,
                &target,
                &active.run_id,
                chat,
                json,
                interactive.then_some(Answers::Terminal),
                &mut output,
                &mut error,
            )
            .await
        }
        Some(Command::Accounts {
            provider,
            claim,
            refresh,
        }) => {
            use kanto_client::providers::ProviderAccountsConnection;
            if let Some(account) = claim {
                session
                    .connection()
                    .claim_provider_account(provider.clone(), account)
                    .await?;
                writeln!(output, "Account claimed. Refresh it to load its models.")?;
            }
            if let Some(account) = refresh {
                refresh_account(&session, &provider, account, &mut output).await?;
            }
            let operations = session
                .connection()
                .pending_provider_account_operations()
                .await?;
            for operation in operations.operations {
                if operation.provider_id == provider {
                    writeln!(
                        output,
                        "First attempt {} · {}",
                        operation.id, operation.status
                    )?;
                }
            }
            if operations.has_more {
                writeln!(output, "More unfinished account changes aren't shown.")?;
            }
            for account in session
                .connection()
                .list_provider_accounts(provider)
                .await?
            {
                writeln!(
                    output,
                    "{} · {} · {}",
                    super::run_output::one_line(&account.id, usize::MAX),
                    super::run_output::one_line(&account.label, usize::MAX),
                    if account.claim_required {
                        "Claim required"
                    } else if account.enabled {
                        "Enabled"
                    } else {
                        "Disabled"
                    }
                )?;
            }
            Ok(())
        }
        Some(Command::Resets { redeem, check }) => {
            super::resets::run(&session, &target, redeem, check, &mut output).await
        }
        Some(Command::Models { provider, account }) => {
            use kanto_client::providers::ProviderCatalogConnection;
            let catalog = session
                .connection()
                .list_provider_models(provider, account)
                .await?;
            for model in catalog.models {
                writeln!(
                    output,
                    "{} · {}{}",
                    super::run_output::one_line(&model.id, usize::MAX),
                    super::run_output::one_line(&model.label, usize::MAX),
                    model
                        .selection_notice
                        .map(|n| format!(" · {}", super::run_output::one_line(&n, usize::MAX)))
                        .unwrap_or_default()
                )?;
            }
            Ok(())
        }
        Some(Command::Memory { chat, query }) => {
            run_memory(&session, chat, query, &mut output).await
        }
        Some(Command::Goal { chat, clear, value }) => {
            let result = run_goal(
                &session,
                &target,
                chat,
                clear,
                value,
                interactive.then_some(Answers::Terminal),
                &mut output,
                &mut error,
            )
            .await;
            original::inspect_unconfirmed(
                result,
                &session,
                &target,
                &mut input,
                interactive,
                &mut output,
                &mut error,
            )
            .await
        }
        Some(Command::Project { register, select }) => {
            use kanto_client::projects::ProjectConnection;
            use kanto_contracts::projects::ProjectTarget;
            let target = if let Some(path) = register {
                Some(ProjectTarget::Directory(path.clone()))
            } else if let Some(id) = select {
                Some(if id == "auto" {
                    ProjectTarget::Default
                } else if let Ok(record) = id.strip_prefix("p:").unwrap_or(&id).parse::<i64>() {
                    ProjectTarget::Saved(record)
                } else {
                    ProjectTarget::Registered(id.strip_prefix("d:").unwrap_or(&id).to_owned())
                })
            } else {
                None
            };
            if let Some(target) = target {
                let selected = session.connection().open_project(target, None).await?;
                if let (Some(record), Some(directory)) = (selected.record, selected.directory) {
                    writeln!(
                        output,
                        "{} · {} · {}",
                        record.id,
                        super::run_output::one_line(&record.title, usize::MAX),
                        super::run_output::one_line(&directory.path, usize::MAX)
                    )?;
                } else {
                    writeln!(output, "Selected default project.")?;
                }
            } else {
                let directories = session.connection().projects().await?;
                for record in session.connection().list_projects().await? {
                    let active = directories.iter().any(|d| {
                        d.record_id == Some(record.id)
                            && session.context().project_directory_id.as_deref() == Some(&d.id)
                    });
                    writeln!(
                        output,
                        "{}{} · {} · {}",
                        if active { "* " } else { "  " },
                        record.id,
                        super::run_output::one_line(&record.title, usize::MAX),
                        super::run_output::one_line(
                            record.location.as_deref().unwrap_or("Directory required"),
                            usize::MAX
                        )
                    )?;
                }
                for directory in directories.iter().filter(|d| d.record_id.is_none()) {
                    writeln!(
                        output,
                        "  d:{} · {} · {}",
                        super::run_output::one_line(&directory.id, usize::MAX),
                        super::run_output::one_line(&directory.label, usize::MAX),
                        super::run_output::one_line(&directory.path, usize::MAX)
                    )?;
                }
            }
            Ok(())
        }
        Some(Command::Workflows { command }) => {
            workflows::run(
                &session,
                command,
                cli.access,
                &mut input,
                &mut output,
                &mut error,
            )
            .await
        }
        Some(Command::Sessions) => list_sessions(&session, &mut output).await,
        Some(
            Command::Doctor
            | Command::Login { .. }
            | Command::Machines { .. }
            | Command::Web
            | Command::Run { .. },
        ) => unreachable!("handled before command dispatch"),
    }
}

pub(super) fn take_prompt_options(
    cli: &mut Cli,
    files: Vec<kanto_platform::native_files::SelectedFile>,
) -> anyhow::Result<Option<PromptOptions>> {
    let (prompt, selection, json) = if let Some(prompt) = cli.run_prompt.take() {
        (prompt, std::mem::take(&mut cli.run), cli.json)
    } else if let Some(Command::Run {
        json,
        selection,
        message,
    }) = &mut cli.command
    {
        (message.join(" "), std::mem::take(selection), *json)
    } else {
        return Ok(None);
    };
    let RunSelection {
        chat,
        agent,
        provider,
        model,
        account,
        thinking,
    } = selection;
    let thinking = thinking.as_deref().map(parse_thinking).transpose()?;
    Ok(Some(PromptOptions {
        prompt,
        chat_id: chat.unwrap_or_default(),
        agent,
        provider,
        model,
        account,
        thinking,
        access: cli.access,
        codemode: cli.codemode.unwrap_or_default(),
        json,
        files,
    }))
}

pub(super) async fn list_sessions(
    session: &crate::connection::Session,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    let chats = session.connection().all_chats().await?;
    if chats.is_empty() {
        writeln!(output, "no chats yet")?;
    }
    for chat in chats {
        writeln!(
            output,
            "{} · {} · {}",
            chat.id,
            super::run_output::one_line(&chat.title, usize::MAX),
            super::run_output::one_line(&chat.updated_at, usize::MAX)
        )?;
    }
    Ok(())
}

/// Scoped memory inspection through the same daemon read the TUI `/memory` uses.
pub(super) async fn run_memory(
    session: &crate::connection::Session,
    chat: i64,
    query: Vec<String>,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    let page = session
        .connection()
        .inspect_context_memories(chat, query.join(" "), None)
        .await?;
    writeln!(
        output,
        "{}",
        super::run_output::for_terminal_output(crate::app::format_memories(&page.records))
    )?;
    if page.more {
        writeln!(output, "More memories match; narrow the search.")?;
    }
    Ok(())
}

/// A lost unary reply does not cancel the backend-owned refresh or authorize replay.
pub(super) async fn refresh_account(
    session: &connection::Session,
    provider: &str,
    account: String,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use kanto_client::providers::{self, ProviderAccountsConnection, ProviderCatalogConnection};
    use kanto_contracts::providers::accounts::AccountOperationKind;
    use std::time::Duration;
    let rows = session
        .connection()
        .list_provider_accounts(provider.into())
        .await?;
    let expected_revision = rows
        .iter()
        .find(|row| row.id == account)
        .and_then(|row| row.revision)
        .ok_or_else(|| anyhow::anyhow!("This account isn't ready. Claim it first."))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let request = kanto_contracts::providers::accounts::RefreshProviderAccountRequest {
        provider_id: provider.into(),
        account_id: account.clone(),
        operation_id: format!("cli_{}_{}", std::process::id(), stamp),
        expected_revision,
    };
    writeln!(output, "Refreshing ({})", request.operation_id)?;
    output.flush()?;
    // The account call allows 45 s, including backend timeout settlement.
    // Keep a further 15 s for receipt reads if its reply is lost.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let unconfirmed = || {
        anyhow::anyhow!(
            "Couldn't confirm the refresh. Check refresh {} in the account history.",
            request.operation_id
        )
    };
    let refreshed = tokio::time::timeout_at(
        deadline,
        session
            .connection()
            .refresh_provider_account(request.clone()),
    )
    .await;
    let observe = match refreshed {
        Ok(Ok(_)) => false,
        Ok(Err(error)) if providers::refresh_was_rejected(&error) => return Err(error.into()),
        Ok(Err(_)) | Err(_) => true,
    };
    if observe {
        loop {
            let receipt = tokio::time::timeout_at(
                deadline,
                session
                    .connection()
                    .provider_account_operation_status(format!(
                        "observation-refresh:{}",
                        request.operation_id
                    )),
            )
            .await;
            if let Ok(Ok(receipt)) = receipt {
                if receipt.kind == AccountOperationKind::ObservationRefresh
                    && receipt.provider_id == provider
                    && receipt.account_id.as_deref() == Some(account.as_str())
                {
                    match receipt.status.as_str() {
                        "connected" => break,
                        "failed" | "expired" => anyhow::bail!(
                            "{}",
                            receipt.error.as_deref().unwrap_or("Couldn't refresh")
                        ),
                        _ => {}
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(unconfirmed());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    writeln!(output, "Refresh complete.")?;
    let catalog = session
        .connection()
        .list_provider_models(provider.into(), account)
        .await
        .context("Couldn't load the model list")?;
    writeln!(output, "{} models", catalog.models.len())?;
    Ok(())
}
