//! Attachment to this computer or a paired machine, plus interactive local sign-in.
//! Attaching never starts work; each session carries its verified runtime context.
use anyhow::{ensure, Context};
use kanto_client::connection::{ClientError, ClientSession, ResourceContext};
use kanto_client::local::LocalDaemon;
use kanto_client::machines_client;
use kanto_client::native::NativeConnection;
use kanto_client::projects::ProjectConnection;
use kanto_contracts::machines::SavedMachine;
use std::io::{IsTerminal, Write};

/// Every command and TUI tab calls the selected runtime through this one session type.
pub type Session = ClientSession<NativeConnection>;

/// Which runtime a session is attached to. A paired machine has no local editor
/// handoff: its files live on that machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// This computer's daemon, with the installation identity it verified.
    ThisComputer { installation_id: String },
    /// A machine paired from `kanto machines`, named by its pairing record.
    Paired { machine: String },
}

impl Target {
    /// An example command for this captured machine, never its editable label.
    pub(crate) fn command(&self, args: &str) -> String {
        match self {
            Self::ThisComputer { .. } => format!("kanto {args}"),
            Self::Paired { machine } => {
                let id = if machine.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && machine
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                {
                    machine.as_str()
                } else {
                    "MACHINE_ID"
                };
                format!("kanto --machine {id} {args}")
            }
        }
    }
}

/// A verified session with the label a frontend shows for its runtime.
pub struct Opened {
    pub session: Session,
    pub target: Target,
    pub label: String,
}

pub async fn attach() -> anyhow::Result<LocalDaemon> {
    kanto_client::local::ensure_default_running().await
}

pub async fn authenticated(daemon: &LocalDaemon) -> anyhow::Result<Session> {
    let (principal, connection) = daemon.connection().await?;
    let project_directory_id = connection.selected_project().await?;
    Ok(ClientSession::new(
        NativeConnection::from(connection),
        ResourceContext {
            runtime_id: daemon.ready.installation_id.clone(),
            principal_id: principal.user_id,
            project_directory_id,
        },
    ))
}

/// This computer's verified daemon, as the local root of a frontend.
pub async fn attached(daemon: &LocalDaemon) -> anyhow::Result<Opened> {
    Ok(Opened {
        session: authenticated(daemon).await?,
        target: Target::ThisComputer {
            installation_id: daemon.ready.installation_id.clone(),
        },
        label: "This computer".into(),
    })
}

/// Attaches this computer on demand, for switching a terminal back to it.
pub async fn this_computer() -> anyhow::Result<Opened> {
    let daemon = attach().await?;
    attached(&daemon).await
}

/// Finds a paired machine by its exact ID or, failing that, by a name only one
/// machine has. Reads this computer's pairing records; no machine is contacted.
pub fn find_paired(choice: &str) -> anyhow::Result<SavedMachine> {
    let machines = machines_client::list_machines()?;
    pick_machine(machines, choice)
}

fn pick_machine(machines: Vec<SavedMachine>, choice: &str) -> anyhow::Result<SavedMachine> {
    let choice = choice.trim();
    if let Some(saved) = machines.iter().find(|saved| saved.profile.id == choice) {
        return Ok(saved.clone());
    }
    let mut named = machines
        .into_iter()
        .filter(|saved| saved.profile.label.trim().eq_ignore_ascii_case(choice));
    match (named.next(), named.next()) {
        (Some(saved), None) => Ok(saved),
        (Some(_), Some(_)) => anyhow::bail!(
            "More than one paired machine is called {choice}; use its ID from `kanto machines`."
        ),
        (None, _) => {
            anyhow::bail!("No paired machine is called {choice}; list them with `kanto machines`.")
        }
    }
}

/// Verifies a paired machine as the principal stored for its pairing. An
/// unreachable machine is an error, never a substitute runtime.
pub async fn paired(choice: &str) -> anyhow::Result<Opened> {
    let saved = find_paired(choice)?;
    let machine = saved.profile.id;
    let label = saved.profile.label;
    let connection = machines_client::saved_connection(&machine)?;
    let principal = machines_client::paired_principal(&machine)?;
    let verified =
        connection
            .verify_paired_device(&principal)
            .await
            .map_err(|error| match error {
                ClientError::Forbidden => machine_error(&label, ClientError::Unauthorized),
                error => machine_error(&label, error),
            })?;
    let connection = NativeConnection::from(connection);
    let project_directory_id = connection
        .selected_project()
        .await
        .map_err(|error| machine_error(&label, error))?;
    Ok(Opened {
        session: ClientSession::new(
            connection,
            ResourceContext {
                runtime_id: verified.runtime_id,
                principal_id: verified.principal_id,
                project_directory_id,
            },
        ),
        target: Target::Paired { machine },
        label,
    })
}

/// One plain sentence; the transport detail is never useful to a person here.
fn machine_error(label: &str, error: ClientError) -> anyhow::Error {
    match error {
        ClientError::Unauthorized | ClientError::StaleContext => anyhow::anyhow!(
            "{label} no longer accepts this computer; pair it again with `kanto machines pair`."
        ),
        ClientError::Offline => anyhow::anyhow!(
            "Couldn't reach {label}, so nothing was sent; check that it's running and online, then try again."
        ),
        error => anyhow::anyhow!("{label} couldn't be opened: {error}"),
    }
}

/// CLI Auto captures a persisted selection at attachment. Only this computer may
/// register its invocation directory; a paired machine needs its own selection.
pub fn project_for_run(
    session: &Session,
) -> impl std::future::Future<Output = anyhow::Result<String>> + Send + 'static {
    let selected = session.context().project_directory_id.clone();
    let local = session.connection().uses_cookie_identity();
    let directory = if selected.is_none() && local {
        Some(std::env::current_dir())
    } else {
        None
    };
    let connection = session.connection().clone();
    async move {
        if let Some(id) = selected {
            return Ok(id);
        }
        anyhow::ensure!(
            local,
            "This machine has no project selected; choose one with `kanto --machine NAME project --select ID`."
        );
        let directory = directory.context("Couldn't read the current directory.")??;
        let path = directory
            .to_str()
            .context("The current directory path must be UTF-8.")?
            .to_owned();
        Ok(connection.register_project(path).await?.id)
    }
}

/// Opens the web app in the default browser with a one-time sign-in link. The
/// link works once and expires in three minutes; it is printed only if no browser opens.
pub async fn open_web(daemon: &LocalDaemon, output: &mut impl Write) -> anyhow::Result<()> {
    let url = daemon.web_link().await?;
    let opened = tokio::process::Command::new("xdg-open")
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
    match opened {
        Ok(status) if status.success() => writeln!(output, "Opened {}.", daemon.ready.origin)?,
        _ => writeln!(
            output,
            "Couldn't open a browser. Open this one-time link within three minutes:\n{url}"
        )?,
    }
    Ok(())
}

pub async fn login(
    daemon: &LocalDaemon,
    username: &str,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    ensure!(
        std::io::stdin().is_terminal(),
        "Login needs a terminal. Passwords can't be passed as arguments or environment variables."
    );
    let password = read_password(error)?;
    writeln!(error)?;
    daemon.login(username, &password).await?;
    writeln!(error, "Signed in to {}.", daemon.ready.origin)?;
    Ok(())
}

pub(crate) fn read_password(error: &mut impl Write) -> anyhow::Result<String> {
    use crossterm::{
        event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
        terminal,
    };
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
        }
    }
    terminal::enable_raw_mode()?;
    let _restore = Restore;
    // Publish the prompt only after echo is disabled; a fast paste must not leak.
    write!(error, "Password: ")?;
    error.flush()?;
    let mut password = String::new();
    loop {
        if let Event::Key(key) = event::read()? {
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Enter => return Ok(password),
                KeyCode::Esc => anyhow::bail!("Sign-in cancelled."),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    anyhow::bail!("Sign-in cancelled.")
                }
                KeyCode::Backspace => {
                    password.pop();
                }
                KeyCode::Char(c)
                    if !c.is_control()
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    ensure!(
                        password.len() + c.len_utf8() <= 4096,
                        "Password exceeds 4096 bytes."
                    );
                    password.push(c);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::machines::RemoteServerProfile;

    fn machine(id: &str, label: &str) -> SavedMachine {
        SavedMachine {
            profile: RemoteServerProfile {
                id: id.into(),
                label: label.into(),
                endpoint_id: format!("endpoint-{id}"),
                endpoint_fingerprint: "endpoint…".into(),
                device_id: format!("device-{id}"),
                user_id: "owner".into(),
                role: "admin".into(),
            },
            is_default: false,
        }
    }

    #[test]
    fn machines_are_chosen_by_id_or_a_unique_name() {
        let roster = || {
            vec![
                machine("srv_a", "Build box"),
                machine("srv_b", "Laptop"),
                machine("srv_c", "laptop"),
            ]
        };
        assert_eq!(pick_machine(roster(), "srv_b").unwrap().profile.id, "srv_b");
        assert_eq!(
            pick_machine(roster(), " build BOX ").unwrap().profile.id,
            "srv_a"
        );
        let shared = pick_machine(roster(), "Laptop").unwrap_err().to_string();
        assert!(shared.contains("use its ID"), "{shared}");
        let missing = pick_machine(roster(), "Phone").unwrap_err().to_string();
        assert_eq!(
            missing,
            "No paired machine is called Phone; list them with `kanto machines`."
        );
    }

    #[test]
    fn machine_errors_are_one_plain_sentence() {
        for error in [
            ClientError::Offline,
            ClientError::Unauthorized,
            ClientError::Incompatible,
        ] {
            let message = machine_error("Build box", error).to_string();
            assert!(message.contains("Build box"), "{message}");
            assert_eq!(message.matches(". ").count(), 0, "{message}");
            assert!(message.ends_with('.'), "{message}");
        }
    }
}
