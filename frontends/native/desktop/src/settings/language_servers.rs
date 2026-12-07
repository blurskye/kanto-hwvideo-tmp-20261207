//! The language servers the settings page can set up. The daemon lists the servers it knows and where
//! each one is installed on its own machine, so this page never looks at its own search path. The
//! daemon runs a server only after an administrator has registered it, so the user confirms each
//! registration here.

use kanto_contracts::lsp::{KnownLspServer, LspServerConfig};
use kanto_contracts::projects::language::{language_id, server_compatible, TrustedServerView};
use std::collections::BTreeMap;

/// Where a server ID stands on the daemon's machine and with the daemon.
#[derive(Debug, PartialEq, Eq)]
pub enum ServerState {
    /// The daemon has registered it; this does not check whether it still runs.
    Registered { command: String },
    /// The server does not serve the language selected in this row.
    Mismatch { language: String },
    /// It is installed where the daemon runs, but no one has registered it yet.
    Installed { server: KnownLspServer },
    /// A known server that is not installed where the daemon runs.
    Missing { command: String },
    /// Neither registered nor known to the daemon, so it cannot be set up from this page.
    Unknown,
}

/// A row has no file path yet. Check whether the registry allows this language for any of
/// the server's extensions that the editor routes to this row.
fn serves_language(server_language: &str, extensions: &[String], language: &str) -> bool {
    if extensions.is_empty() {
        server_compatible(server_language, extensions, language, "")
    } else {
        extensions.iter().any(|ext| {
            let path = format!("file.{ext}");
            language_id(&path) == language
                && server_compatible(server_language, extensions, language, &path)
        })
    }
}

/// The state of `id` for the language selected in the row.
pub fn server_state(
    id: &str,
    language: &str,
    registered: &[TrustedServerView],
    known: &[KnownLspServer],
) -> ServerState {
    if let Some(view) = registered.iter().find(|view| view.id == id) {
        return if serves_language(&view.language_id, &view.file_extensions, language) {
            ServerState::Registered {
                command: view.command.clone(),
            }
        } else {
            ServerState::Mismatch {
                language: view.language_id.clone(),
            }
        };
    }
    match known.iter().find(|server| server.id == id) {
        Some(server)
            if !serves_language(&server.language_id, &server.file_extensions, language) =>
        {
            ServerState::Mismatch {
                language: server.language_id.clone(),
            }
        }
        Some(server) if server.path.is_some() => ServerState::Installed {
            server: server.clone(),
        },
        Some(server) => ServerState::Missing {
            command: server.command.clone(),
        },
        None => ServerState::Unknown,
    }
}

/// The registration for an installed server, at the path where the daemon found it. None when the
/// server is not installed there.
pub fn registration(server: &KnownLspServer) -> Option<LspServerConfig> {
    let path = server.path.clone()?;
    Some(LspServerConfig {
        id: server.id.clone(),
        language_id: server.language_id.clone(),
        command: path,
        args: server.args.clone(),
        env: BTreeMap::new(),
        file_extensions: server.file_extensions.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(id: &str, command: &str) -> TrustedServerView {
        TrustedServerView {
            id: id.to_owned(),
            language_id: "rust".to_owned(),
            command: command.to_owned(),
            file_extensions: Vec::new(),
            configured_arguments: false,
            configured_environment: false,
        }
    }

    fn known(id: &str, path: Option<&str>) -> KnownLspServer {
        KnownLspServer {
            id: id.to_owned(),
            language_id: "rust".to_owned(),
            command: id.to_owned(),
            args: vec!["--stdio".to_owned()],
            file_extensions: vec!["rs".to_owned()],
            path: path.map(str::to_owned),
        }
    }

    #[test]
    fn registration_does_not_depend_on_the_daemons_executable_search() {
        let state = server_state(
            "rust-analyzer",
            "rust",
            &[view("rust-analyzer", "/opt/ra")],
            &[known("rust-analyzer", None)],
        );
        assert_eq!(
            state,
            ServerState::Registered {
                command: "/opt/ra".into()
            }
        );
    }

    #[test]
    fn a_known_server_installed_on_the_daemon_is_offered_at_its_path() {
        let server = known("rust-analyzer", Some("/usr/bin/rust-analyzer"));
        assert_eq!(
            server_state("rust-analyzer", "rust", &[], std::slice::from_ref(&server)),
            ServerState::Installed { server }
        );
    }

    #[test]
    fn a_known_server_not_installed_on_the_daemon_is_missing() {
        assert_eq!(
            server_state(
                "rust-analyzer",
                "rust",
                &[],
                &[known("rust-analyzer", None)]
            ),
            ServerState::Missing {
                command: "rust-analyzer".into()
            }
        );
    }

    #[test]
    fn a_server_the_daemon_does_not_know_is_unknown() {
        assert_eq!(
            server_state(
                "my-server",
                "rust",
                &[],
                &[known("rust-analyzer", Some("/usr/bin/ra"))]
            ),
            ServerState::Unknown
        );
    }

    #[test]
    fn registration_runs_the_daemons_path_with_the_known_arguments() {
        let config = registration(&known("rust-analyzer", Some("/usr/bin/rust-analyzer"))).unwrap();
        assert_eq!(config.id, "rust-analyzer");
        assert_eq!(config.command, "/usr/bin/rust-analyzer");
        assert_eq!(config.args, vec!["--stdio".to_owned()]);
        assert_eq!(config.file_extensions, vec!["rs".to_owned()]);
        assert!(registration(&known("rust-analyzer", None)).is_none());
    }
}
