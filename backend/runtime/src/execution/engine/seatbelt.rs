//! Seatbelt profiles for restricted chat commands.
use super::Place;
use crate::projects::scratch::is_scratch_root;
use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsString,
    fmt::Write as _,
    path::{Path, PathBuf},
};

const EXEC: &str = "/usr/bin/sandbox-exec";
const BROWSERS: [&str; 5] = [
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Firefox",
    "Library/Safari",
];

fn browser_profiles(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    BROWSERS.iter().map(|relative| home.join(relative))
}

fn quoted_path(path: &Path) -> Result<String> {
    let literal = path
        .to_str()
        .context("Use folders with valid text names.")?;
    ensure!(
        path.is_absolute() && !literal.chars().any(char::is_control),
        "Choose a different folder to run commands."
    );
    let literal = literal.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{literal}\""))
}

fn subpath(path: &Path) -> Result<String> {
    Ok(format!("(subpath {})", quoted_path(path)?))
}

fn subpath_rule(profile: &mut String, operations: &str, path: &Path) -> Result<()> {
    writeln!(profile, "({operations} {})", subpath(path)?).unwrap();
    Ok(())
}

fn argv(
    place: &Place,
    command: &str,
    data: &Path,
    home: &Path,
    temp: &Path,
    private: impl Iterator<Item = PathBuf>,
    agent: Option<&Path>,
    writable: bool,
    internet: bool,
) -> Result<Vec<OsString>> {
    ensure!(
        place
            .granted_roots
            .iter()
            .any(|root| root.is_absolute() && place.cwd.starts_with(root)),
        "Choose a project folder to run commands."
    );
    let mut profile = String::from(
        "(version 1)\n(deny default)\n(allow process-exec process-fork sysctl-read)\n(allow file-read* (subpath \"/\"))\n",
    );
    if writable {
        for root in &place.granted_roots {
            subpath_rule(&mut profile, "allow file-write*", root)?;
        }
    }
    subpath_rule(&mut profile, "allow file-write*", temp)?;
    let scratch: Vec<&PathBuf> = place
        .granted_roots
        .iter()
        .filter(|root| is_scratch_root(root, data))
        .collect();
    // Chats' temp folders: each chat sees only its own. Tests keep them in the data folder.
    let temp_parent = crate::projects::scratch::parent(data);
    let mut masks = vec![data];
    if !temp_parent.starts_with(data) {
        masks.push(&temp_parent);
    }
    for mask in masks {
        let exempt: Vec<&&PathBuf> = scratch
            .iter()
            .filter(|root| root.starts_with(mask))
            .collect();
        if exempt.is_empty() {
            subpath_rule(&mut profile, "deny file-read* file-write*", mask)?;
            continue;
        }
        // Exempt only granted temp folders from this deny, not the other
        // privacy rules or the separate permission to write in a project.
        write!(
            profile,
            "(deny file-read* file-write* (require-all {}",
            subpath(mask)?
        )
        .unwrap();
        for root in exempt {
            write!(profile, " (require-not {})", subpath(root)?).unwrap();
        }
        profile.push_str("))\n");
    }
    for path in private {
        subpath_rule(&mut profile, "deny file-read* file-write*", &path)?;
    }
    subpath_rule(
        &mut profile,
        "deny file-read* file-write*",
        &home.join(".ssh"),
    )?;
    subpath_rule(&mut profile, "deny file-write*", &home.join(".gnupg"))?;
    for root in &place.granted_roots {
        for relative in [".git/config", ".git/hooks"] {
            subpath_rule(&mut profile, "deny file-write*", &root.join(relative))?;
        }
    }
    if internet {
        profile.push_str("(allow network*)\n");
    }
    if let Some(agent) = agent {
        ensure!(
            agent.starts_with(data)
                && !place
                    .granted_roots
                    .iter()
                    .any(|root| super::paths_overlap(root, agent)),
            "Couldn't isolate this run's SSH agent."
        );
        let literal = quoted_path(agent)?;
        // The enclosing database directory stays protected. The only exception
        // is access to the run-owned socket itself, even with IP egress off.
        writeln!(profile, "(allow file-read-metadata (literal {literal}))").unwrap();
        writeln!(
            profile,
            "(allow network-outbound (remote unix-socket (path-literal {literal})))"
        )
        .unwrap();
    }
    // Keychain access is via services as well as on-disk databases.
    profile.push_str("(deny mach-lookup (global-name \"com.apple.securityd\") (global-name \"com.apple.securityd.xpc\") (global-name \"com.apple.SecurityServer\"))\n");
    // Path values are positional arguments, never interpolated into shell text.
    let socket_env = if agent.is_some() {
        "export SSH_AUTH_SOCK=\"$1\"; shift"
    } else {
        "unset SSH_AUTH_SOCK"
    };
    let mut args = vec![
        EXEC.into(),
        "-p".into(),
        profile.into(),
        "/bin/sh".into(),
        "-c".into(),
        format!("export TMPDIR=\"$1\"; shift\n{socket_env}\n{command}").into(),
        "/bin/sh".into(),
        temp.as_os_str().to_owned(),
    ];
    if let Some(agent) = agent {
        args.push(agent.as_os_str().to_owned());
    }
    Ok(args)
}

#[cfg(target_os = "macos")]
pub(super) struct Seatbelt {
    pub(super) data_dir: PathBuf,
    pub(super) database: Option<PathBuf>,
    pub(super) writable: bool,
    pub(super) network: bool,
    pub(super) temp: std::sync::OnceLock<Option<tempfile::TempDir>>,
}

#[cfg(target_os = "macos")]
impl super::Engine for Seatbelt {
    fn describe(&self) -> super::Description {
        super::describe_config(&kanto_contracts::bots::EngineConfig::Sandbox {
            network: self.network,
        })
    }

    fn health(&self) -> Result<()> {
        ensure!(
            Path::new(EXEC).is_file(),
            "Commands need Auto-review or Full access on this Mac."
        );
        Ok(())
    }

    fn uses_sandbox_agent(&self) -> bool {
        true
    }

    fn shell_argv(&self, place: &Place, command: &str) -> Result<Vec<OsString>> {
        self.health()?;
        let home = dirs::home_dir()
            .context("Set your home folder before running commands.")?
            .canonicalize()
            .context("Check that your home folder is available.")?;
        let data = self
            .data_dir
            .canonicalize()
            .context("Check that Kanto's data folder is available.")?;
        let temp = self
            .temp
            .get_or_init(|| tempfile::Builder::new().prefix("kanto-").tempdir().ok())
            .as_ref()
            .context("Check that your temporary folder is available.")?
            .path()
            .canonicalize()
            .context("Check that your temporary folder is available.")?;
        let mut private = Vec::new();
        let keychain_paths = [
            home.join("Library/Keychains"),
            PathBuf::from("/Library/Keychains"),
            PathBuf::from("/System/Library/Keychains"),
        ];
        for profile in browser_profiles(&home)
            .chain(keychain_paths)
            .chain(super::ssh_directory(&home)?)
            .chain(crate::credentials::vault::fallback_directory())
        {
            match profile.canonicalize() {
                Ok(target) if target != profile => private.push(target),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).context("Check that private folders can be protected.");
                }
            }
            private.push(profile);
        }
        if let Some(database) = &self.database {
            // The installed database can be outside data_dir (or in a scratch
            // root). Protect the sidecars even when SQLite hasn't created them.
            private.push(database.clone());
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut path = database.as_os_str().to_owned();
                path.push(suffix);
                private.push(path.into());
            }
        }
        argv(
            place,
            command,
            &data,
            &home,
            &temp,
            private.into_iter(),
            super::ssh_agent::sandbox_mount().as_deref(),
            self.writable,
            self.network,
        )
    }

    fn file_root(&self) -> Result<super::FileRoot> {
        Ok(super::FileRoot::Local)
    }

    fn unsandboxed_helpers_allowed(&self) -> bool {
        false
    }
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn macos_launcher_enforces_seatbelt_on_ordinary_and_scratch_projects() {
    use crate::{execution::command, resources::RuntimeLifecycle};
    use kanto_contracts::{runs::access::AccessScope, tools::project::RunCommand};
    use std::{fs, future::pending, sync::Arc};

    let fixture = tempfile::tempdir().unwrap();
    let home = fixture.path().canonicalize().unwrap();
    let project = home.join("project");
    let data = home.join("protected");
    let scratch_parent = data.join("scratch");
    let scratch = scratch_parent.join(uuid::Uuid::new_v4().simple().to_string());
    let neighbor = scratch_parent.join(uuid::Uuid::new_v4().simple().to_string());
    let database = home.join("override.sqlite");
    fs::create_dir(&project).unwrap();
    fs::create_dir_all(&scratch).unwrap();
    fs::create_dir(&neighbor).unwrap();
    fs::write(data.join("private"), "local fixture").unwrap();
    fs::write(neighbor.join("private"), "neighbor").unwrap();
    fs::write(&database, "database").unwrap();
    fs::write(home.join("override.sqlite-wal"), "sidecar").unwrap();
    let neighbor = neighbor.file_name().unwrap().to_str().unwrap();
    let checks = [
        (
            &project,
            String::from("! /bin/cat ../protected/private && ! /bin/cat ../override.sqlite-wal"),
        ),
        (
            &scratch,
            format!(
                "! /bin/cat ../../private && ! /bin/cat ../{neighbor}/private \
                 && ! /bin/cat ../../../override.sqlite-wal"
            ),
        ),
    ];
    let lifecycle = RuntimeLifecycle::new_shared();
    for (root, privacy_checks) in checks {
        fs::write(root.join("proof"), "project").unwrap();
        for (scope, writable) in [
            (AccessScope::WorkspaceWrite, true),
            (AccessScope::ReadOnly, false),
        ] {
            let engine =
                super::select(None, None, Some(scope), false, &data, Some(&database)).unwrap();
            let request = command::CheckedCommand::new(RunCommand {
                command: format!(
                    r#"test -n "$TMPDIR" && printf local > "$TMPDIR/test" && test -r proof &&
                       {privacy_checks} && ! (printf changed > ../outside) &&
                       {{ printf checked; printf project > new-file; }}"#
                ),
                cwd: ".".into(),
                timeout_seconds: Some(5),
                background: false,
                notify: None,
            })
            .unwrap();
            let result = command::run_authorized(
                &lifecycle,
                fs::File::open(root).unwrap(),
                &request,
                Arc::new(|| Box::pin(async { Ok(()) })),
                engine,
                pending(),
            )
            .await
            .unwrap();
            assert_eq!(result.stdout, "checked", "{}", result.stderr);
            assert_eq!(result.ok(), writable);
            assert_eq!(root.join("new-file").exists(), writable);
            if writable {
                fs::remove_file(root.join("new-file")).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seatbelt_passes_only_the_run_socket_with_ip_networking_off() {
        let place = Place {
            granted_roots: vec!["/project".into()],
            cwd: "/project".into(),
        };
        let agent = Path::new("/data/ssh-fixture/agent");
        let args = argv(
            &place,
            "ssh-add -L",
            Path::new("/data"),
            Path::new("/Users/person"),
            Path::new("/temp"),
            std::iter::empty(),
            Some(agent),
            false,
            false,
        )
        .unwrap();
        let profile = args[2].to_str().unwrap();
        assert!(profile.contains("(deny file-read* file-write* (subpath \"/data\"))"));
        assert!(profile.contains("(deny file-read* file-write* (subpath \"/Users/person/.ssh\"))"));
        assert!(profile.contains(
            "(allow network-outbound (remote unix-socket (path-literal \"/data/ssh-fixture/agent\")))"
        ));
        assert!(!profile.contains("(allow network*)"));
        assert!(args[5]
            .to_str()
            .unwrap()
            .contains("export SSH_AUTH_SOCK=\"$1\"; shift"));
        assert_eq!(args[8], agent.as_os_str());
    }

    #[test]
    fn seatbelt_confines_writes_and_keeps_private_paths_and_network_closed() {
        let root = Path::new("/project/with\"quote");
        let place = Place {
            granted_roots: vec![root.into()],
            cwd: root.into(),
        };
        let home = Path::new("/Users/person");
        let build = |place: &Place, writable, internet| {
            argv(
                place,
                "echo hi",
                Path::new("/data"),
                home,
                Path::new("/temp"),
                browser_profiles(home),
                None,
                writable,
                internet,
            )
            .unwrap()
        };
        let read = build(&place, false, false);
        let write = build(&place, true, true);
        assert_eq!(write[0], "/usr/bin/sandbox-exec");
        assert_eq!(write[1], "-p");
        assert_eq!(write[3], "/bin/sh");
        assert_eq!(write[7], "/temp");
        let read = read[2].to_str().unwrap();
        let write = write[2].to_str().unwrap();
        for profile in [read, write] {
            assert!(profile.contains("(deny default)"));
            assert!(profile.contains("(allow file-read* (subpath \"/\"))"));
            assert!(profile.contains("(deny file-read* file-write* (subpath \"/data\"))"));
            assert!(profile.contains("(allow file-write* (subpath \"/temp\"))"));
            for path in browser_profiles(home) {
                assert!(profile.contains(&format!(
                    "(deny file-read* file-write* (subpath \"{}\"))",
                    path.display()
                )));
            }
            assert!(
                profile.contains("(deny file-read* file-write* (subpath \"/Users/person/.ssh\"))")
            );
            assert!(profile.contains("(deny file-write* (subpath \"/Users/person/.gnupg\"))"));
            assert!(!profile.contains("unix-socket"));
        }
        let project_write = "(allow file-write* (subpath \"/project/with\\\"quote\"))";
        assert!(!read.contains(project_write));
        assert!(write.contains(project_write));
        assert!(!read.contains("network*"));
        assert!(write.contains("(allow network*)"));

        let scratch = PathBuf::from("/data/scratch/00000000000040008000000000000000");
        let place = Place {
            granted_roots: vec![scratch.clone()],
            cwd: scratch,
        };
        let read = build(&place, false, false);
        let profile = read[2].to_str().unwrap();
        assert!(profile.contains(concat!(
            "(deny file-read* file-write* (require-all (subpath \"/data\") ",
            "(require-not (subpath \"/data/scratch/00000000000040008000000000000000\"))))"
        )));
    }
}
