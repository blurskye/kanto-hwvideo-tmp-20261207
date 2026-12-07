use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "kanto")]
#[command(about = "Coding agent", long_about = None)]
pub struct Cli {
    /// Open the desktop app instead of the terminal UI.
    #[arg(long, conflicts_with = "headless")]
    pub gui: bool,

    /// Start the web server without opening a UI.
    #[arg(long, conflicts_with = "gui")]
    pub headless: bool,

    /// Send one prompt without opening the terminal UI (also -p).
    #[arg(short = 'p', long = "run", conflicts_with_all = ["gui", "headless"])]
    pub run_prompt: Option<String>,

    /// Chat and model choices for --run or -p. The same flags work after `run`.
    #[command(flatten)]
    pub run: RunSelection,

    /// Print JSON lines for --run (the run subcommand also supports --json).
    #[arg(long, requires = "run_prompt")]
    pub json: bool,

    /// Attach a local file with --run or run (repeatable).
    #[arg(long = "attach", global = true)]
    pub attachments: Vec<std::path::PathBuf>,

    /// Access for the next run. Defaults to the chat's saved access, or workspace-write for a new chat.
    /// Readonly changes nothing. Workspace write edits files, runs commands and uses the web.
    /// Auto-review checks risky commands. Full access runs anything on this machine (not a sandbox).
    /// Plan mode is set separately.
    #[arg(
        long,
        global = true,
        value_parser = crate::access::parse,
        value_name = "readonly|workspace-write|auto-review|full-access"
    )]
    pub access: Option<kanto_contracts::runs::access::AccessScope>,

    /// How tools are offered for each run: off (normal tool calls), on (normal tools
    /// plus exec) or only (everything through exec). Defaults to only. Applies to
    /// --run, -p, run, chat and tui.
    #[arg(
        long,
        global = true,
        value_parser = parse_codemode,
        value_name = "off|on|only"
    )]
    pub codemode: Option<kanto_contracts::configuration::Codemode>,

    /// Disable ANSI color in terminal output.
    #[arg(long, global = true)]
    pub no_color: bool,

    /// Run on a paired machine instead of this computer, by name or ID from
    /// `kanto machines`. If it can't be reached, nothing runs here instead.
    #[arg(long, global = true, value_name = "NAME|ID")]
    pub machine: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The codemode words the CLI accepts. Other spellings are refused.
fn parse_codemode(value: &str) -> Result<kanto_contracts::configuration::Codemode, String> {
    use kanto_contracts::configuration::Codemode;
    match value {
        "off" => Ok(Codemode::Off),
        "on" => Ok(Codemode::On),
        "only" => Ok(Codemode::Only),
        _ => Err("Codemode must be off, on or only.".into()),
    }
}

impl Cli {
    pub fn parse_from_args<I>(args: I) -> anyhow::Result<Self>
    where
        I: IntoIterator<Item = String>,
    {
        let cli = Self::try_parse_from(std::iter::once("kanto".to_owned()).chain(args))?;
        anyhow::ensure!(
            !(cli.run_prompt.is_some() && cli.command.is_some()),
            "Use --run or a subcommand, not both."
        );
        anyhow::ensure!(
            !(cli.command.is_some() && (cli.gui || cli.headless)),
            "Launch flags cannot be combined with a subcommand."
        );
        anyhow::ensure!(
            !cli.run_prompt.as_ref().is_some_and(|p| p.trim().is_empty()),
            "Prompt must not be empty."
        );
        anyhow::ensure!(
            cli.attachments.is_empty()
                || cli.run_prompt.is_some()
                || matches!(cli.command, Some(Command::Run { .. })),
            "--attach requires --run or run."
        );
        anyhow::ensure!(
            !cli.run.is_set() || cli.run_prompt.is_some(),
            "--chat, --agent, --provider, --model, --account and --thinking need --run or -p. With the run command, put them after `run`."
        );
        anyhow::ensure!(
            cli.access.is_none()
                || (cli.launch_mode() == LaunchMode::Tui
                    && matches!(
                        cli.command,
                        None | Some(Command::Run { .. } | Command::Chat | Command::Tui)
                            | Some(Command::Workflows { command: WorkflowCommand::Start { .. } })
                    )),
            "--access requires --run, run, chat, tui, or workflows start; it cannot change an existing run."
        );
        anyhow::ensure!(
            cli.codemode.is_none()
                || (cli.launch_mode() == LaunchMode::Tui
                    && matches!(
                        cli.command,
                        None | Some(Command::Run { .. } | Command::Chat | Command::Tui)
                    )),
            "--codemode requires --run, -p, run, chat or tui."
        );
        if let Some(machine) = &cli.machine {
            anyhow::ensure!(
                !machine.trim().is_empty(),
                "--machine needs a paired machine's name or ID; list them with `kanto machines`."
            );
            anyhow::ensure!(
                !(cli.gui || cli.headless),
                "--machine can't be used with the desktop app or headless mode; those run on this computer."
            );
            anyhow::ensure!(
                !matches!(
                    cli.command,
                    Some(
                        Command::Login { .. }
                            | Command::Web
                            | Command::Doctor
                            | Command::Machines { .. }
                    )
                ),
                "login, web, doctor and machines act on this computer; remove --machine."
            );
        }
        Ok(cli)
    }

    pub const fn launch_mode(&self) -> LaunchMode {
        if self.gui {
            return LaunchMode::Gui;
        }

        if self.headless {
            return LaunchMode::Headless;
        }

        LaunchMode::Tui
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMode {
    Tui,
    Gui,
    Headless,
}

/// Chat and model choices for one prompt. Shared by `--run`/`-p` and `run`.
#[derive(Debug, Clone, Default, Args, PartialEq, Eq)]
pub struct RunSelection {
    /// Continue an existing chat with this prompt.
    #[arg(long)]
    pub chat: Option<i64>,
    /// Use this agent (by ID).
    #[arg(long)]
    pub agent: Option<String>,
    /// Use this provider (by ID). Needs --model.
    #[arg(long, requires = "model")]
    pub provider: Option<String>,
    /// Use this model; needs --provider.
    #[arg(long, requires = "provider")]
    pub model: Option<String>,
    /// Use only this provider account; needs --provider.
    #[arg(long, requires = "provider")]
    pub account: Option<String>,
    /// Reasoning effort: default, none, minimal, low, medium, high, xhigh or max.
    #[arg(long)]
    pub thinking: Option<String>,
}

impl RunSelection {
    pub fn is_set(&self) -> bool {
        *self != Self::default()
    }
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum Command {
    /// Sign in. The password is read from the terminal without echo.
    Login { username: String },
    /// Show machine settings as JSON, or save an edited copy.
    Configuration {
        /// Save JSON from a file; - reads stdin.
        #[arg(long)]
        save: Option<std::path::PathBuf>,
    },
    /// List the project's attached files; redirect --read to a file or pipe.
    Attachments {
        #[arg(long,conflicts_with_all=["read","retire","claim"])]
        upload: Option<std::path::PathBuf>,
        #[arg(long,conflicts_with_all=["retire","claim"])]
        read: Option<String>,
        #[arg(long, conflicts_with = "claim")]
        retire: Option<String>,
        /// Move an older file with no owner into this project.
        #[arg(long)]
        claim: Option<String>,
    },
    /// Start an interactive coding chat.
    Chat,
    /// Open the terminal UI.
    Tui,
    /// Run one prompt without opening the terminal UI.
    Run {
        /// Print one JSON object per event.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        selection: RunSelection,
        #[arg(required = true, trailing_var_arg = true)]
        message: Vec<String>,
    },
    /// Reconnect to a chat's running run.
    Resume {
        #[arg(long)]
        chat: i64,
        #[arg(long)]
        json: bool,
    },
    /// List, add or choose a project.
    Project {
        #[arg(long, conflicts_with = "select")]
        register: Option<String>,
        #[arg(long)]
        select: Option<String>,
    },
    /// List accounts, claim an older account, or refresh one.
    Accounts {
        provider: String,
        #[arg(long, conflicts_with = "refresh")]
        claim: Option<String>,
        #[arg(long)]
        refresh: Option<String>,
    },
    /// List banked quota resets per account, use one, or check an earlier one.
    Resets {
        /// Check the allowance, then use one banked reset on this account.
        #[arg(long, value_name = "ACCOUNT", conflicts_with = "check")]
        redeem: Option<String>,
        /// Show the outcome of an earlier reset by the ID printed when it started.
        #[arg(long, value_name = "ID")]
        check: Option<String>,
    },
    /// Show this account's models.
    Models { provider: String, account: String },
    /// List the memories a chat can see.
    Memory {
        #[arg(long)]
        chat: i64,
        #[arg(trailing_var_arg = true)]
        query: Vec<String>,
    },
    /// Show or clear a chat goal; setting one opens a read-only planning run.
    Goal {
        #[arg(long)]
        chat: Option<i64>,
        #[arg(long, conflicts_with = "value")]
        clear: bool,
        #[arg(trailing_var_arg = true)]
        value: Vec<String>,
    },
    /// Saved workflow scripts and their runs.
    Workflows {
        #[command(subcommand)]
        command: WorkflowCommand,
    },
    /// List chats.
    Sessions,
    /// List paired machines, pair a new one, or remove one.
    /// Use one with --machine NAME, or press Alt+M in the terminal app.
    Machines {
        #[command(subcommand)]
        command: Option<MachineCommand>,
    },
    /// Open the web app in your browser, already signed in.
    Web,
    /// Check local setup.
    Doctor,
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum MachineCommand {
    /// List paired machines (the default).
    List,
    /// Pair with another machine using its pairing ticket. Create the ticket on
    /// that machine under Settings > Access & devices > Pair a device. Leave TICKET out to
    /// paste it instead.
    Pair {
        ticket: Option<String>,
        /// What the other machine calls this computer. Only the first pairing
        /// uses it; later pairings keep the same name.
        #[arg(long)]
        name: Option<String>,
    },
    /// Forget a paired machine on this computer, by name or ID.
    Remove {
        #[arg(value_name = "NAME|ID")]
        target: String,
    },
}

/// Start needs the version, script args, access level and every limit given
/// explicitly. Nothing is taken from a chat, model or default.
#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum WorkflowCommand {
    /// List saved workflow versions, 32 per page.
    List {
        /// Continue after the last ID printed by the previous page.
        #[arg(long)]
        after: Option<String>,
    },
    /// Print one saved version as JSON.
    Load {
        id: String,
        #[arg(long)]
        revision: i64,
    },
    /// Save a version from a JSON file ({"title","description","code"}); - reads stdin.
    /// Use --expected-revision 0 to create a workflow.
    Save {
        id: String,
        #[arg(long)]
        expected_revision: i64,
        #[arg(long)]
        file: std::path::PathBuf,
    },
    /// Retire a saved version so new runs can't use it.
    Retire {
        id: String,
        #[arg(long)]
        revision: i64,
    },
    /// Run one saved version.
    Start {
        id: String,
        #[arg(long)]
        revision: i64,
        /// Request ID. If omitted, one is printed first; reuse it to retry safely.
        #[arg(long)]
        operation_id: Option<String>,
        /// JSON object passed to the script as args; - reads stdin.
        #[arg(long)]
        args_file: std::path::PathBuf,
        /// What the agent should achieve.
        #[arg(long)]
        objective: String,
        /// Acceptance criterion; repeat the flag for each one.
        #[arg(long = "criterion")]
        criteria: Vec<String>,
        #[arg(long)]
        model_attempts: u32,
        #[arg(long)]
        tool_calls: u32,
        #[arg(long)]
        parallel_workers: u16,
        #[arg(long)]
        elapsed_seconds: u32,
    },
    /// List runs, newest first, 32 per page.
    Runs {
        /// Continue from the cursor printed by the previous page (CREATED_AT:RUN_ID).
        #[arg(long)]
        before: Option<String>,
    },
    /// Print one run's script, args, status, result and error as JSON.
    Inspect { run: String },
    /// Pause the script; work already started keeps going.
    Pause { run: String },
    /// Let a paused run continue.
    Resume { run: String },
    /// Stop a run and wait for its work to finish.
    Stop { run: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_start_accepts_access_and_requires_its_revision_and_budgets() {
        let full = [
            "workflows",
            "start",
            "review",
            "--revision",
            "2",
            "--operation-id",
            "op-1",
            "--args-file",
            "-",
            "--objective",
            "Review it",
            "--criterion",
            "tests pass",
            "--model-attempts",
            "4",
            "--tool-calls",
            "8",
            "--parallel-workers",
            "2",
            "--elapsed-seconds",
            "600",
            "--access",
            "workspace-write",
        ];
        let parsed = Cli::parse_from_args(full.map(str::to_owned)).unwrap();
        assert_eq!(
            parsed.access,
            Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite)
        );
        assert!(matches!(
            parsed.command,
            Some(Command::Workflows {
                command: WorkflowCommand::Start { .. }
            })
        ));
        assert!(Cli::parse_from_args(
            ["workflows", "pause", "run-1", "--access", "full-access"].map(str::to_owned)
        )
        .is_err());
        for flag in [
            "--revision",
            "--args-file",
            "--objective",
            "--model-attempts",
            "--tool-calls",
            "--parallel-workers",
            "--elapsed-seconds",
        ] {
            let mut args = full.to_vec();
            let at = args.iter().position(|arg| *arg == flag).unwrap();
            args.drain(at..at + 2);
            assert!(
                Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err(),
                "{flag} must be explicit"
            );
        }
    }

    #[test]
    fn run_flag_and_launch_conflicts() {
        let cli = Cli::parse_from_args(["--run", "hello", "--json"].map(str::to_owned)).unwrap();
        assert_eq!(cli.run_prompt.as_deref(), Some("hello"));
        assert!(cli.json);
        for args in [
            vec!["--run", ""],
            vec!["--run", "hello", "sessions"],
            vec!["--gui", "sessions"],
        ] {
            assert!(Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err());
        }
    }
    #[test]
    fn goal_options_preserve_explicit_set_and_clear_intent() {
        let parsed =
            Cli::parse_from_args(["goal", "--chat", "7", "Ship", "safely"].map(str::to_owned))
                .unwrap();
        assert_eq!(
            parsed.command,
            Some(Command::Goal {
                chat: Some(7),
                clear: false,
                value: vec!["Ship".into(), "safely".into()]
            })
        );
        assert!(
            Cli::parse_from_args(["goal", "--clear", "conflicting value"].map(str::to_owned))
                .is_err()
        );
        assert!(
            Cli::parse_from_args(["goal", "--chat", "7", "--clear"].map(str::to_owned)).is_ok()
        );
    }

    #[test]
    fn run_flags_work_with_short_p_and_after_run() {
        let short = Cli::parse_from_args(["-p", "hello"].map(str::to_owned)).unwrap();
        assert_eq!(short.run_prompt.as_deref(), Some("hello"));
        let flags = Cli::parse_from_args(
            [
                "--run",
                "hi",
                "--chat",
                "7",
                "--agent",
                "coding",
                "--provider",
                "custom",
                "--model",
                "fixture",
                "--account",
                "acct",
                "--thinking",
                "high",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(
            flags.run,
            RunSelection {
                chat: Some(7),
                agent: Some("coding".into()),
                provider: Some("custom".into()),
                model: Some("fixture".into()),
                account: Some("acct".into()),
                thinking: Some("high".into()),
            }
        );
        let after = Cli::parse_from_args(["run", "--chat", "7", "hi"].map(str::to_owned)).unwrap();
        assert!(matches!(
            after.command,
            Some(Command::Run {
                selection: RunSelection { chat: Some(7), .. },
                ..
            })
        ));
        for args in [
            vec!["--chat", "7", "run", "hi"],
            vec!["--agent", "coding", "sessions"],
            vec!["--model", "fixture", "--run", "hi"],
            vec!["--provider", "custom", "--run", "hi"],
        ] {
            assert!(Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err());
        }
    }

    #[test]
    fn codemode_is_three_words_for_runs_and_sessions_only() {
        use kanto_contracts::configuration::Codemode;
        for (word, mode) in [
            ("off", Codemode::Off),
            ("on", Codemode::On),
            ("only", Codemode::Only),
        ] {
            for args in [
                vec!["--codemode", word, "--run", "hi"],
                vec!["run", "--codemode", word, "hi"],
                vec!["--codemode", word, "chat"],
                vec!["tui", "--codemode", word],
            ] {
                assert_eq!(
                    Cli::parse_from_args(args.into_iter().map(str::to_owned))
                        .unwrap()
                        .codemode,
                    Some(mode)
                );
            }
        }
        for args in [
            vec!["--codemode", "json", "--run", "hi"],
            vec!["--codemode", "scripts", "--run", "hi"],
            vec!["--codemode", "only", "sessions"],
            vec!["--codemode", "only", "workflows", "list"],
        ] {
            assert!(Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err());
        }
    }

    #[test]
    fn parses_empty_args() {
        let cli = Cli::parse_from_args(Vec::<String>::new()).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.launch_mode(), LaunchMode::Tui);
    }

    #[test]
    fn parses_project_selection() {
        let cli = Cli::parse_from_args(["project", "--select", "7"].map(str::to_owned)).unwrap();
        assert!(
            matches!(cli.command, Some(Command::Project { select: Some(id), .. }) if id == "7")
        );
    }

    #[test]
    fn parses_headless_launch_mode() {
        let cli = Cli::parse_from_args(["--headless"].map(str::to_owned)).unwrap();
        assert_eq!(cli.launch_mode(), LaunchMode::Headless);
    }

    #[test]
    fn parses_gui_launch_mode() {
        let cli = Cli::parse_from_args(["--gui"].map(str::to_owned)).unwrap();
        assert_eq!(cli.launch_mode(), LaunchMode::Gui);
    }

    #[test]
    fn parses_prompt_message() {
        let cli = Cli::parse_from_args(["run", "fix", "tests"].map(str::to_owned)).unwrap();
        assert_eq!(
            cli.command,
            Some(Command::Run {
                json: false,
                selection: RunSelection::default(),
                message: vec!["fix".to_owned(), "tests".to_owned()]
            })
        );
    }

    #[test]
    fn access_parses_typed_choices_without_erasing_omission() {
        use kanto_contracts::runs::access::AccessScope;
        for (value, scope) in [
            ("readonly", AccessScope::ReadOnly),
            ("workspace-write", AccessScope::WorkspaceWrite),
            ("auto-review", AccessScope::AutoReview),
            ("full-access", AccessScope::FullAccess),
        ] {
            for args in [
                vec!["--access", value, "--run", "inspect"],
                vec!["run", "--access", value, "inspect"],
                vec!["chat", "--access", value],
                vec!["tui", "--access", value],
            ] {
                assert_eq!(
                    Cli::parse_from_args(args.into_iter().map(str::to_owned))
                        .unwrap()
                        .access,
                    Some(scope)
                );
            }
        }
        for args in [vec!["run", "inspect"], vec!["--run", "inspect"], vec![]] {
            assert_eq!(
                Cli::parse_from_args(args.into_iter().map(str::to_owned))
                    .unwrap()
                    .access,
                None
            );
        }
    }

    #[test]
    fn access_rejects_unknown_missing_and_non_submission_choices() {
        for args in [
            vec!["run", "--access", "auto", "inspect"],
            vec!["run", "--access", "ReadOnly", "inspect"],
            vec!["run", "--access", "read-only", "inspect"],
            vec!["run", "--access", "full_access", "inspect"],
            vec!["--access"],
            vec!["--headless", "--access", "full-access"],
            vec!["--gui", "--access", "full-access"],
            vec!["resume", "--chat", "7", "--access", "full-access"],
            vec!["goal", "--access", "full-access", "inspect"],
            vec!["sessions", "--access", "full-access"],
        ] {
            assert!(Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err());
        }
    }

    #[test]
    fn access_help_explains_actual_rights_and_plan_independence() {
        use clap::CommandFactory;
        let help = Cli::command().render_long_help().to_string();
        for text in [
            "readonly|workspace-write|auto-review|full-access",
            "runs any",
            "not a sandbox",
            "edits files, runs commands and uses the web",
            "Plan mode is set separately",
        ] {
            assert!(help.contains(text), "missing {text}: {help}");
        }
    }

    #[test]
    fn rejects_empty_prompt() {
        assert!(Cli::parse_from_args(["run"].map(str::to_owned)).is_err());
    }

    #[test]
    fn parses_pinned_json_run_and_resume() {
        let run = Cli::parse_from_args(
            [
                "run",
                "--json",
                "--chat",
                "7",
                "--agent",
                "coding",
                "--provider",
                "custom",
                "--model",
                "fixture",
                "--thinking",
                "high",
                "fix",
                "it",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        assert!(matches!(
            run.command,
            Some(Command::Run {
                json: true,
                selection: RunSelection {
                    chat: Some(7),
                    agent: Some(agent),
                    provider: Some(provider),
                    model: Some(model),
                    thinking: Some(thinking),
                    ..
                },
                ..
            }) if agent == "coding" && provider == "custom" && model == "fixture" && thinking == "high"
        ));
        assert!(matches!(
            Cli::parse_from_args(["resume", "--chat", "7", "--json"].map(str::to_owned))
                .unwrap()
                .command,
            Some(Command::Resume {
                chat: 7,
                json: true
            })
        ));
        assert!(
            Cli::parse_from_args(["run", "--model", "orphan", "prompt"].map(str::to_owned))
                .is_err()
        );
    }

    #[test]
    fn machine_selects_a_paired_runtime_in_any_position() {
        for args in [
            vec!["--machine", "m1", "sessions"],
            vec!["sessions", "--machine", "m1"],
            vec!["--machine", "m1", "--run", "hello"],
            vec!["--machine", "m1"],
        ] {
            let cli = Cli::parse_from_args(args.into_iter().map(str::to_owned)).unwrap();
            assert_eq!(cli.machine.as_deref(), Some("m1"));
        }
    }

    #[test]
    fn machine_refuses_commands_that_act_on_this_computer() {
        for args in [
            vec!["--machine", "m1", "login", "owner"],
            vec!["--machine", "m1", "web"],
            vec!["--machine", "m1", "doctor"],
            vec!["--machine", "m1", "machines"],
            vec!["--machine", "m1", "--gui"],
            vec!["--machine", "m1", "--headless"],
            vec!["--machine", " ", "sessions"],
        ] {
            assert!(Cli::parse_from_args(args.into_iter().map(str::to_owned)).is_err());
        }
    }

    #[test]
    fn parses_resets_and_refuses_redeem_with_check() {
        let cli = Cli::parse_from_args(["resets", "--redeem", "acct"].map(String::from)).unwrap();
        assert_eq!(
            cli.command,
            Some(Command::Resets {
                redeem: Some("acct".into()),
                check: None
            })
        );
        assert!(Cli::parse_from_args(
            ["resets", "--redeem", "acct", "--check", "op"].map(String::from)
        )
        .is_err());
    }

    #[test]
    fn parses_machine_commands() {
        let parse = |args: &[&str]| {
            Cli::parse_from_args(args.iter().map(|arg| (*arg).to_owned()))
                .unwrap()
                .command
        };
        assert_eq!(
            parse(&["machines"]),
            Some(Command::Machines { command: None })
        );
        assert_eq!(
            parse(&["machines", "list"]),
            Some(Command::Machines {
                command: Some(MachineCommand::List)
            })
        );
        assert_eq!(
            parse(&["machines", "pair", "ticket", "--name", "Laptop"]),
            Some(Command::Machines {
                command: Some(MachineCommand::Pair {
                    ticket: Some("ticket".into()),
                    name: Some("Laptop".into())
                })
            })
        );
        assert_eq!(
            parse(&["machines", "pair"]),
            Some(Command::Machines {
                command: Some(MachineCommand::Pair {
                    ticket: None,
                    name: None
                })
            })
        );
        assert_eq!(
            parse(&["machines", "remove", "Build box"]),
            Some(Command::Machines {
                command: Some(MachineCommand::Remove {
                    target: "Build box".into()
                })
            })
        );
        assert!(Cli::parse_from_args(
            ["--machine", "m1", "machines", "remove", "m1"].map(str::to_owned)
        )
        .is_err());
    }

    #[test]
    fn parses_memory_view() {
        assert_eq!(
            Cli::parse_from_args(["memory", "--chat", "42", "database"].map(str::to_owned))
                .unwrap()
                .command,
            Some(Command::Memory {
                chat: 42,
                query: vec!["database".into()]
            })
        );
    }
}
