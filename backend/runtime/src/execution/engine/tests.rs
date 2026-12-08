use super::*;
use std::{fs, process::Command};

fn unique_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("kanto-{name}-{}", uuid::Uuid::new_v4().simple()))
}

fn strings(values: &[OsString]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect()
}

fn has_sequence(values: &[String], sequence: &[&str]) -> bool {
    values.windows(sequence.len()).any(|window| {
        window
            .iter()
            .map(String::as_str)
            .eq(sequence.iter().copied())
    })
}

fn sandbox(private_home: &Path, network: bool) -> Sandbox {
    Sandbox {
        network,
        home: SandboxHome::Private(private_home.to_owned()),
    }
}

#[test]
fn host_runs_the_shell_exactly_as_before() {
    let place = Place {
        granted_roots: vec!["/srv/project".into()],
        cwd: "/srv/project".into(),
    };
    let argv = host().shell_argv(&place, "echo hi").unwrap();
    assert_eq!(strings(&argv), ["/bin/sh", "-c", "echo hi"]);
    assert!(host().health().is_ok());
    assert_eq!(host().file_root().unwrap(), FileRoot::Local);
    assert!(host().unsandboxed_helpers_allowed());
    assert_eq!(host().describe().label, "This computer");
}

#[test]
fn a_vm_that_has_not_landed_refuses_every_action_and_never_falls_back() {
    let place = Place {
        granted_roots: vec!["/srv/project".into()],
        cwd: "/srv/project".into(),
    };
    let not_landed = [EngineConfig::VirtualMachine {}];
    for config in not_landed {
        let engine = for_engine(&config, Some("bot_1"), Path::new("/data")).unwrap();
        assert_eq!(engine.health().unwrap_err().to_string(), "Coming soon");
        assert!(engine
            .shell_argv(&place, "true")
            .unwrap_err()
            .to_string()
            .starts_with("Coming soon"));
        assert!(engine.file_root().is_err());
        assert!(!engine.unsandboxed_helpers_allowed());
    }
}

#[test]
fn chat_access_selects_the_engine_but_a_bot_requires_its_recorded_choice() {
    use AccessScope::*;
    let data = Path::new("/data");
    let pick = |engine, bot, scope| select(engine, bot, Some(scope), true, data, None);
    for scope in [AutoReview, FullAccess] {
        assert_eq!(pick(None, None, scope).unwrap().describe().kind, "host");
    }
    if cfg!(target_os = "macos") {
        for scope in [ReadOnly, WorkspaceWrite] {
            let engine = pick(None, None, scope).unwrap();
            assert_eq!(engine.describe().kind, "sandbox");
            assert_eq!(engine.file_root().unwrap(), FileRoot::Local);
            assert!(!engine.unsandboxed_helpers_allowed());
        }
        return;
    }
    if !cfg!(target_os = "linux") {
        for scope in [ReadOnly, WorkspaceWrite] {
            assert!(pick(None, None, scope).is_err());
        }
        return;
    }
    let place = Place {
        granted_roots: vec!["/srv/project".into()],
        cwd: "/srv/project".into(),
    };
    for (scope, network) in [(ReadOnly, false), (WorkspaceWrite, true)] {
        let engine = pick(None, None, scope).unwrap();
        assert_eq!(engine.describe().kind, "sandbox");
        if bubblewrap().is_some() {
            let argv = engine.shell_argv(&place, "true").unwrap();
            assert_eq!(argv.iter().any(|arg| arg == "--share-net"), network);
        }
    }
    assert_eq!(
        pick(Some(&EngineConfig::Host), None, WorkspaceWrite)
            .unwrap()
            .describe()
            .kind,
        pick(None, None, WorkspaceWrite).unwrap().describe().kind
    );
    assert!(pick(None, Some("bot_1"), WorkspaceWrite).is_err());
    assert_eq!(
        pick(Some(&EngineConfig::Host), Some("bot_1"), WorkspaceWrite)
            .unwrap()
            .describe()
            .kind,
        "sandbox"
    );
    assert!(
        !pick(Some(&EngineConfig::Host), Some("bot_1"), WorkspaceWrite)
            .unwrap()
            .unsandboxed_helpers_allowed()
    );
    let bot_sandbox = EngineConfig::Sandbox { network: false };
    assert_eq!(
        pick(Some(&bot_sandbox), Some("bot_1"), WorkspaceWrite)
            .unwrap()
            .describe()
            .label,
        "Sandbox (bwrap)"
    );
    assert!(pick(Some(&bot_sandbox), None, WorkspaceWrite).is_err());
}

#[test]
fn private_homes_are_per_bot_and_bot_ids_cannot_name_other_folders() {
    let data = Path::new("/data");
    assert_eq!(
        private_home(data, "bot_abc").unwrap(),
        Path::new("/data/bots/bot_abc/home")
    );
    for hostile in ["", "../other", "a/b", "bot id"] {
        assert!(private_home(data, hostile).is_err(), "{hostile}");
    }
}

#[test]
fn a_missing_bubblewrap_refuses_chat_commands() {
    let chat = Sandbox {
        network: false,
        home: SandboxHome::Chat {
            data_dir: "/data".into(),
            database: None,
            writable: true,
        },
    };
    let refusal = chat.require_bubblewrap(None).unwrap_err();
    assert!(refusal.is::<BwrapMissing>());
    assert_eq!(refusal.to_string(), BWRAP_MISSING);
}

#[test]
fn bubblewrap_is_found_only_as_an_existing_file_in_a_listed_folder() {
    let directory = unique_dir("bwrap-lookup");
    fs::create_dir_all(&directory).unwrap();
    assert_eq!(locate("bwrap", std::slice::from_ref(&directory)), None);
    fs::write(directory.join("bwrap"), b"").unwrap();
    assert_eq!(
        locate("bwrap", &[PathBuf::new(), directory.clone()]),
        Some(directory.join("bwrap"))
    );
    fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn sandbox_options_expose_only_the_granted_project_and_the_private_home() {
    let place = Place {
        granted_roots: vec!["/srv/work/project".into()],
        cwd: "/srv/work/project/src".into(),
    };
    let home = Path::new("/data/bots/bot_1/home");
    let off = strings(&sandbox(home, false).options(&place).unwrap());
    let on = strings(&sandbox(home, true).options(&place).unwrap());
    assert!(has_sequence(
        &off,
        &["--bind", "/srv/work/project", "/srv/work/project"]
    ));
    assert!(has_sequence(
        &off,
        &["--bind", "/data/bots/bot_1/home", "/home/kanto"]
    ));
    assert!(has_sequence(&off, &["--chdir", "/srv/work/project/src"]));
    assert!(has_sequence(&off, &["--setenv", "HOME", "/home/kanto"]));
    assert!(has_sequence(&off, &["--clearenv"]));
    assert!(off.iter().any(|arg| arg == "--unshare-all"));
    assert!(off.iter().any(|arg| arg == "--die-with-parent"));
    assert!(off.iter().any(|arg| arg == "--new-session"));
    assert!(!off.iter().any(|arg| arg == "--share-net"));
    assert!(on.iter().any(|arg| arg == "--share-net"));
    // The whole host root is never bound, so the user's home is absent unless granted.
    assert!(!has_sequence(&off, &["--ro-bind", "/", "/"]));
}

#[test]
fn sandbox_refuses_a_working_directory_outside_its_project() {
    let place = Place {
        granted_roots: vec!["/srv/work/project".into()],
        cwd: "/srv/elsewhere".into(),
    };
    assert!(sandbox(Path::new("/data/bots/bot_1/home"), false)
        .options(&place)
        .is_err());
}

#[test]
fn sandbox_binds_every_granted_folder_and_refuses_no_folders() {
    let home = Path::new("/data/bots/bot_1/home");
    let both = Place {
        granted_roots: vec!["/srv/work/project".into(), "/srv/work/other".into()],
        cwd: "/srv/work/other/lib".into(),
    };
    let args = strings(&sandbox(home, false).options(&both).unwrap());
    assert!(has_sequence(
        &args,
        &["--bind", "/srv/work/project", "/srv/work/project"]
    ));
    assert!(has_sequence(
        &args,
        &["--bind", "/srv/work/other", "/srv/work/other"]
    ));
    assert!(has_sequence(&args, &["--chdir", "/srv/work/other/lib"]));
    let no_folder = Place {
        granted_roots: Vec::new(),
        cwd: "/srv/work/project".into(),
    };
    assert!(sandbox(home, false).options(&no_folder).is_err());
}

#[test]
fn sandbox_reads_repository_config_and_hooks_but_never_changes_them() {
    let root = unique_dir("sandbox-git");
    fs::create_dir_all(root.join(".git/hooks")).unwrap();
    fs::write(root.join(".git/config"), "[core]\n").unwrap();
    let place = Place {
        granted_roots: vec![root.clone()],
        cwd: root.clone(),
    };
    let args = strings(
        &sandbox(Path::new("/data/bots/bot_1/home"), false)
            .options(&place)
            .unwrap(),
    );
    let config = root.join(".git/config").display().to_string();
    let hooks = root.join(".git/hooks").display().to_string();
    assert!(has_sequence(
        &args,
        &["--ro-bind", config.as_str(), config.as_str()]
    ));
    assert!(has_sequence(
        &args,
        &["--ro-bind", hooks.as_str(), hooks.as_str()]
    ));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn sandbox_reports_its_label_and_never_allows_unsandboxed_helpers() {
    let engine = sandbox(Path::new("/data/bots/bot_1/home"), true);
    assert_eq!(engine.describe().label, "Sandbox (bwrap)");
    assert_eq!(engine.file_root().unwrap(), FileRoot::Local);
    assert!(!engine.unsandboxed_helpers_allowed());
}

/// Runs one shell command through the sandbox directly. The supervisor's systemd
/// scope wraps this same argv in production; these checks exercise the mounts.
fn run_in_sandbox(engine: &Sandbox, place: &Place, command: &str) -> std::process::Output {
    let argv = engine.shell_argv(place, command).expect("sandbox argv");
    Command::new(&argv[0])
        .args(&argv[1..])
        .output()
        .expect("sandbox starts")
}

#[test]
fn sandboxed_commands_write_only_the_project_and_the_private_home() {
    if bubblewrap().is_none() {
        eprintln!("SKIPPED sandbox behavior checks: bubblewrap is not installed");
        return;
    }
    let base = unique_dir("sandbox");
    let project = base.join("project");
    let outside = base.join("outside");
    let home = base.join("bots/bot_1/home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(project.join("visible.txt"), "from the host").unwrap();
    fs::write(outside.join("secret.txt"), "not for the bot").unwrap();
    fs::create_dir_all(project.join(".git/hooks")).unwrap();
    fs::write(project.join(".git/config"), "[core]\n").unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project.clone(),
    };
    let engine = sandbox(&home, false);

    let read = run_in_sandbox(&engine, &place, "cat visible.txt");
    assert!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&read.stdout), "from the host");

    let config_edit = run_in_sandbox(&engine, &place, "echo '[alias]' >> .git/config");
    assert!(
        !config_edit.status.success(),
        "repository config is read-only"
    );
    assert_eq!(
        fs::read_to_string(project.join(".git/config")).unwrap(),
        "[core]\n"
    );
    let write = run_in_sandbox(&engine, &place, "echo made > made.txt");
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    assert_eq!(
        fs::read_to_string(project.join("made.txt")).unwrap(),
        "made\n"
    );

    let private = run_in_sandbox(
        &engine,
        &place,
        "echo kept > \"$HOME/probe.txt\"; echo $HOME",
    );
    assert!(
        private.status.success(),
        "{}",
        String::from_utf8_lossy(&private.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&private.stdout).trim(),
        "/home/kanto"
    );
    assert_eq!(
        fs::read_to_string(home.join("probe.txt")).unwrap(),
        "kept\n"
    );

    let secret = outside.join("secret.txt");
    let escape = run_in_sandbox(
        &engine,
        &place,
        &format!("echo changed > '{}'", secret.display()),
    );
    assert!(!escape.status.success());
    assert_eq!(fs::read_to_string(&secret).unwrap(), "not for the bot");
    let peek = run_in_sandbox(&engine, &place, &format!("cat '{}'", secret.display()));
    assert!(
        !peek.status.success(),
        "folders outside the grant are not visible"
    );

    let environment = run_in_sandbox(
        &engine,
        &place,
        "test -z \"$XDG_RUNTIME_DIR\" && test -z \"$DBUS_SESSION_BUS_ADDRESS\" && echo clean",
    );
    assert_eq!(String::from_utf8_lossy(&environment.stdout).trim(), "clean");

    fs::remove_dir_all(&base).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn sandbox_ignores_an_unreachable_vault_socket_and_still_masks_visible_paths() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let restricted = root.join("other-user-runtime");
    let inaccessible = restricted.join("bus");
    let visible = root.join("visible-bus");
    fs::create_dir(&restricted).unwrap();
    fs::write(&inaccessible, "other user's socket fixture").unwrap();
    fs::write(&visible, "visible socket fixture").unwrap();
    let place = Place {
        granted_roots: vec![root.clone()],
        cwd: root.clone(),
    };
    let mut args = Vec::new();
    fs::set_permissions(&restricted, fs::Permissions::from_mode(0o000)).unwrap();
    let observed = inaccessible.canonicalize();
    let masked = mask_vault_paths(&mut args, &place, [inaccessible, visible.clone()]);
    fs::set_permissions(&restricted, fs::Permissions::from_mode(0o700)).unwrap();
    masked.unwrap();
    // Privileged test runners can search mode 000; exercise the exact errno there too.
    let error = observed.err().unwrap_or_else(|| {
        std::io::Error::from_raw_os_error(rustix::io::Errno::ACCESS.raw_os_error())
    });
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(unavailable_protected_path(&error));
    let refused = std::io::Error::from_raw_os_error(rustix::io::Errno::PERM.raw_os_error());
    assert!(!unavailable_protected_path(&refused));
    assert!(has_sequence(
        &strings(&args),
        &["--ro-bind", "/dev/null", visible.to_str().unwrap()]
    ));

    let invalid = root.join("loop");
    std::os::unix::fs::symlink(&invalid, &invalid).unwrap();
    assert!(mask_vault_paths(&mut args, &place, [invalid]).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn sandbox_masks_ssh_even_when_an_enclosing_project_exposes_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let project = home.join("project");
    let alias = home.join(".ssh");
    let ssh = project.join("private-keys");
    let data = home.join("data");
    let bot = home.join("bot");
    for path in [&ssh, &data, &bot] {
        fs::create_dir_all(path).unwrap();
    }
    std::os::unix::fs::symlink(&ssh, &alias).unwrap();
    fs::write(ssh.join("id_example"), "private key fixture").unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project,
    };
    let direct = Place {
        granted_roots: vec![ssh.clone()],
        cwd: ssh.clone(),
    };
    for mode in [
        SandboxHome::Chat {
            data_dir: data,
            database: None,
            writable: true,
        },
        SandboxHome::Private(bot),
    ] {
        let engine = Sandbox {
            network: false,
            home: mode,
        };
        let options = engine.mount_options(&place, &home).unwrap();
        let path = ssh.to_str().unwrap();
        assert!(has_sequence(
            &strings(&options),
            &["--tmpfs", path, "--remount-ro", path]
        ));
        assert!(engine.mount_options(&direct, &home).is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn chat_sandbox_confines_writes_and_shares_only_tools_from_the_owner_home() {
    use std::os::unix::fs::PermissionsExt;

    let Some(bwrap) = bubblewrap() else {
        eprintln!("SKIPPED chat sandbox behavior checks: bubblewrap is not installed");
        return;
    };
    let temp = unique_dir("chat-sandbox");
    let home = temp.join("home");
    let project = home.join("project");
    let data = home.join(".local/share/kanto");
    let scratch = data
        .join("scratch")
        .join(uuid::Uuid::new_v4().simple().to_string());
    for dir in [
        &project,
        &data,
        &scratch,
        &home.join(".config/chromium"),
        &home.join(".var/app/browser/config/BraveSoftware"),
        &home.join(".ssh"),
    ] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("proof"), "host").unwrap();
    }
    fs::write(home.join("custom.sqlite"), "private database").unwrap();
    fs::write(home.join("custom.sqlite-wal"), "private sidecar").unwrap();
    let private_browser = data.join("private-browser");
    fs::create_dir(&private_browser).unwrap();
    let browser = home.join(".config/google-chrome");
    std::os::unix::fs::symlink(private_browser, browser).unwrap();
    let cargo_bin = home.join(".cargo/bin");
    let local_bin = home.join(".local/bin");
    let toolchains = home.join(".rustup/toolchains");
    for dir in [&cargo_bin, &local_bin, &toolchains] {
        fs::create_dir_all(dir).unwrap();
    }
    for (dir, name) in [(&cargo_bin, "fixture-cargo"), (&local_bin, "fixture-tool")] {
        let executable = dir.join(name);
        fs::write(&executable, "#!/bin/sh\nprintf fixture").unwrap();
        fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(toolchains.join("proof"), "toolchain").unwrap();
    fs::write(home.join(".rustup/settings.toml"), "toolchain settings").unwrap();
    fs::write(
        home.join(".cargo/credentials.toml"),
        "private registry token",
    )
    .unwrap();

    for (project, writable) in [(&project, true), (&project, false), (&scratch, true)] {
        let place = Place {
            granted_roots: vec![project.clone()],
            cwd: project.clone(),
        };
        let engine = Sandbox {
            network: false,
            home: SandboxHome::Chat {
                data_dir: data.clone(),
                database: Some(home.join("custom.sqlite")),
                writable,
            },
        };
        let shadowed = Place {
            granted_roots: vec![SANDBOX_HOME.into()],
            cwd: SANDBOX_HOME.into(),
        };
        let shadowed_options = strings(&engine.mount_options(&shadowed, &home).unwrap());
        assert!(has_sequence(
            &shadowed_options,
            &["--setenv", "HOME", "/kanto-home-0"]
        ));
        let options = engine.mount_options(&place, &home).unwrap();
        assert!(!options.iter().any(|arg| arg == "--share-net"));
        let command = format!(
            "set -e; test -r proof; test \"$HOME\" = /home/kanto; \
             test ! -e '{home}/.ssh/proof'; \
             test ! -e '{home}/.config/chromium/proof'; \
             test ! -e '{home}/.var/app/browser/config/BraveSoftware/proof'; \
             test ! -e '{home}/.local/share/kanto/proof'; \
             test ! -e '{home}/custom.sqlite'; test ! -e '{home}/custom.sqlite-wal'; \
             test \"$(fixture-cargo)\" = fixture; test \"$(fixture-tool)\" = fixture; \
             test -r \"$HOME/.rustup/toolchains/proof\"; test -r \"$HOME/.rustup/settings.toml\"; \
             test ! -e \"$HOME/.cargo/credentials.toml\"; test ! -e '{home}/.cargo/credentials.toml'; \
             if (echo changed > \"$HOME/.cargo/bin/fixture-cargo\"); then exit 1; fi; \
             echo cache > \"$HOME/.cargo/proof\"; \
             if (echo changed > \"$HOME/home-write\"); then exit 1; fi; \
             echo temp > /tmp/kanto-probe; \
             if (echo project > project-write); then test {writable} = true; else test {writable} = false; fi",
            home = home.display(),
        );
        let output = Command::new(&bwrap)
            .args(options)
            .args(["--", "/bin/sh", "-c", &command])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!home.join("home-write").exists());
        assert_eq!(project.join("project-write").exists(), writable);
        if writable {
            fs::remove_file(project.join("project-write")).unwrap();
        }
    }
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn chat_sandbox_refuses_a_project_that_exposes_the_database() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    fs::create_dir(&project).unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project.clone(),
    };
    let engine = Sandbox {
        network: false,
        home: SandboxHome::Chat {
            data_dir: temp.path().join("data"),
            database: Some(project.join("custom.sqlite")),
            writable: true,
        },
    };
    assert!(engine.mount_options(&place, temp.path()).is_err());
}

#[test]
fn sandboxed_commands_without_network_see_only_the_loopback_interface() {
    if bubblewrap().is_none() {
        eprintln!("SKIPPED sandbox network check: bubblewrap is not installed");
        return;
    }
    let base = unique_dir("sandbox-net");
    let project = base.join("project");
    fs::create_dir_all(&project).unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project.clone(),
    };
    let engine = sandbox(&base.join("bots/bot_1/home"), false);
    let output = run_in_sandbox(
        &engine,
        &place,
        "while read line; do case \"$line\" in *:*) echo \"$line\";; esac; done < /proc/net/dev",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let interfaces: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_owned())
        .collect();
    assert_eq!(interfaces.len(), 1, "{interfaces:?}");
    assert!(interfaces[0].starts_with("lo:"), "{interfaces:?}");
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn only_engines_that_can_receive_secrets_say_so() {
    assert_eq!(host().secret_delivery(), SecretDelivery::Environment);
    assert_eq!(
        sandbox(Path::new("/data/bots/bot_1/home"), false).secret_delivery(),
        SecretDelivery::ArgsFile
    );
    let unavailable = for_engine(
        &EngineConfig::VirtualMachine {},
        Some("bot_1"),
        Path::new("/data"),
    )
    .unwrap();
    assert_eq!(unavailable.secret_delivery(), SecretDelivery::Unsupported);
    let place = Place {
        granted_roots: vec!["/srv/project".into()],
        cwd: "/srv/project".into(),
    };
    assert_eq!(
        unavailable
            .shell_argv_with_secrets_fd(&place, "true", SECRETS_FD)
            .unwrap_err()
            .to_string(),
        SECRETS_REFUSED
    );
}

#[test]
fn secret_pairs_are_nul_separated_setenv_arguments() {
    let bytes = secret_pairs([("TOKEN", "a b\nc"), ("OTHER", "x")].into_iter());
    assert_eq!(
        bytes,
        b"--setenv\0TOKEN\0a b\nc\0--setenv\0OTHER\0x\0".to_vec()
    );
}

#[test]
fn a_sandbox_secret_reaches_the_command_and_never_the_argv() {
    use std::io::{Seek, Write};
    use std::os::{fd::AsRawFd, unix::process::CommandExt};
    if bubblewrap().is_none() {
        eprintln!("SKIPPED sandbox secret check: bubblewrap is not installed");
        return;
    }
    let base = unique_dir("sandbox-secret");
    let project = base.join("project");
    fs::create_dir_all(&project).unwrap();
    let place = Place {
        granted_roots: vec![project.clone()],
        cwd: project.clone(),
    };
    let engine = sandbox(&base.join("bots/bot_1/home"), false);
    let value = "hunter2-very-secret";
    let argv = engine
        .shell_argv_with_secrets_fd(&place, "printf %s \"$API_TOKEN\"", SECRETS_FD)
        .unwrap();
    assert!(strings(&argv).iter().all(|part| !part.contains(value)));
    assert!(has_sequence(&strings(&argv), &["--args", "63", "--"]));

    let mut file = fs::File::from(
        rustix::fs::memfd_create("test-secrets", rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    file.write_all(&secret_pairs([("API_TOKEN", value)].into_iter()))
        .unwrap();
    file.rewind().unwrap();
    let source = file.as_raw_fd();
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]);
    // SAFETY: only the async-signal-safe dup2 runs between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(source, SECRETS_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().expect("sandbox starts");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), value);
    fs::remove_dir_all(&base).unwrap();
}

/// A bot-made project outside the bot's home, or a home not made yet, is a refusal
/// that run admission answers with 400 and this reason, never a storage fault (500).
#[test]
fn bot_made_project_outside_its_home_is_a_refusal_not_a_fault() {
    let temp = tempfile::tempdir().unwrap();
    let data_dir = temp.path().join("data");
    let outside = temp.path().join("launch-plan");
    fs::create_dir_all(&outside).unwrap();
    let missing_home = require_bot_project_home(&data_dir, "bot_1", &outside).unwrap_err();
    assert_eq!(
        missing_home.to_string(),
        "The bot's home folder is unavailable."
    );
    assert!(crate::runs::admission::is_refusal(&missing_home));

    let home = private_home(&data_dir, "bot_1").unwrap();
    fs::create_dir_all(&home).unwrap();
    let elsewhere = require_bot_project_home(&data_dir, "bot_1", &outside).unwrap_err();
    assert!(crate::runs::admission::is_refusal(&elsewhere));
    let gone = require_bot_project_home(&data_dir, "bot_1", &home.join("gone")).unwrap_err();
    assert_eq!(gone.to_string(), "Choose an existing project folder.");
    assert!(crate::runs::admission::is_refusal(&gone));

    let inside = home.join("launch-plan");
    fs::create_dir(&inside).unwrap();
    assert_eq!(
        require_bot_project_home(&data_dir, "bot_1", &inside).unwrap(),
        inside.canonicalize().unwrap()
    );
}
