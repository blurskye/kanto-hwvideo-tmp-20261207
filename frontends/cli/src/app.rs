//! CLI entry point, prompt options and terminal inspection exports.

mod dispatch;
mod goal;
mod machines;
pub(crate) mod original;
mod prompt;
mod resets;
mod run_output;
mod saved_output;
mod workflows;

#[cfg(test)]
pub(crate) mod tests;

use run_output::consume_run;
pub(crate) use run_output::one_line;
pub(crate) use saved_output::*;

use kanto_contracts::providers::ThinkingVariant;
use std::io::{IsTerminal, Read, Write};

/// The line a failed command prints. A refused sign-in names the command that fixes it.
pub fn failure_message(error: &anyhow::Error) -> String {
    use kanto_client::connection::ClientError;

    if let Some(failure) = error.downcast_ref::<ClientError>() {
        if matches!(failure, ClientError::Unauthorized) {
            return "Not signed in to Kanto. Run `kanto login USERNAME`, then try again.".into();
        }
        return run_output::terminal_safe(&format!("error: {error:#}"));
    }
    if let Some(failure) = error.downcast_ref::<kanto_client::local::DaemonStartFailure>() {
        return run_output::terminal_safe(&failure.to_string());
    }
    run_output::terminal_safe(&format!("error: {error}"))
}

/// Runs commands with injected streams. Use `run_with_stdio` for terminal output.
pub async fn run<I, R, W>(args: I, input: R, output: W) -> anyhow::Result<()>
where
    I: IntoIterator<Item = String>,
    R: Read,
    W: Write,
{
    dispatch::run_with_io(args, input, output, std::io::stderr(), false).await
}

/// Runs commands on the process streams, guarding raw attachment output to a terminal.
pub async fn run_with_stdio(args: impl IntoIterator<Item = String>) -> anyhow::Result<()> {
    let output = std::io::stdout();
    let output_is_terminal = output.is_terminal();
    dispatch::run_with_io(
        args,
        std::io::stdin(),
        output,
        std::io::stderr(),
        output_is_terminal,
    )
    .await
}

struct PromptOptions {
    files: Vec<kanto_platform::native_files::SelectedFile>,
    prompt: String,
    chat_id: i64,
    agent: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    account: Option<String>,
    thinking: Option<ThinkingVariant>,
    access: Option<kanto_contracts::runs::access::AccessScope>,
    codemode: kanto_contracts::configuration::Codemode,
    json: bool,
}

struct StartedPrompt {
    run_id: String,
    chat_id: i64,
    json: bool,
}

fn parse_thinking(value: &str) -> anyhow::Result<ThinkingVariant> {
    if value.eq_ignore_ascii_case("default") {
        return Ok(ThinkingVariant::Default);
    }
    ThinkingVariant::from_wire(value).ok_or_else(|| anyhow::anyhow!("Unknown thinking level '{value}'. Use default, none, minimal, low, medium, high, xhigh, or max."))
}
