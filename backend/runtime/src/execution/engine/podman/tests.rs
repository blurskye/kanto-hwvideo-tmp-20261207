use super::*;
use crate::execution::command;
use crate::storage::db::test_support::TestDirectory;
use kanto_contracts::tools::project::{CommandStatus, RunCommand};
use std::{
    future::{pending, ready},
    os::unix::fs::PermissionsExt,
};

struct Fixture {
    root: TestDirectory,
    live: PathBuf,
    copy: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = TestDirectory::new();
        let live = root.join("live project");
        let copy = crate::bots::grants::copy_path(&root.join("data"), "bot_fixture", "dir_a");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::create_dir_all(&copy).unwrap();
        let script = root.join("podman");
        // The fixture responds like a local rootless installation and runs only
        // fixed test commands. State and argv belong to this test's PATH entry.
        std::fs::write(
            &script,
            r#"#!/bin/sh
set -eu
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/argv"
[ "$1" = --remote=false ]; shift
while test "$#" -gt 0; do
  case "$1" in
    --root|--runroot|--tmpdir) shift 2 ;;
    --storage-driver=*|--storage-opt=*) shift ;;
    *) break ;;
  esac
done
case "$1:$2" in
  info:*)
    if test -f "$dir/rootful"; then
      echo 'false null'
    elif test -f "$dir/single"; then
      echo 'true {"uidmap":[{"container_id":0,"host_id":1001,"size":1}],"gidmap":[{"container_id":0,"host_id":100,"size":1}]}'
    else
      echo 'true {"uidmap":[{"container_id":0,"host_id":1001,"size":1},{"container_id":1,"host_id":100000,"size":65536}],"gidmap":[{"container_id":0,"host_id":100,"size":1},{"container_id":1,"host_id":100000,"size":65536}]}'
    fi ;;
  container:inspect) test -f "$dir/label" || exit 125
    printf '%s %s\n' "$(cat "$dir/label")" "$(cat "$dir/running")" ;;
  container:exists) test -f "$dir/label" ;;
  image:exists) test -f "$dir/image" ;;
  image:inspect) test -f "$dir/image"; printf '%064d\n' "$(cat "$dir/image-id" 2>/dev/null || printf 1)" ;;
  pull:*) test ! -f "$dir/fail-pull"; touch "$dir/image" ;;
  create:*)
    if test -f "$dir/unmapped-image"; then
      echo 'Error: container ID 42 cannot be mapped to a host ID (private detail)' >&2
      exit 125
    fi
    while test "$1" != --label; do shift; done
    shift; printf '%s' "${1#*=}" > "$dir/label"; printf false > "$dir/running" ;;
  start:*) printf true > "$dir/running" ;;
  exec:*)
    while test "$1" != --; do shift; done
    shift 2
    case "$3" in
      wait-for-stop) touch "$dir/executing"; exec sleep 30 ;;
      *) exec "$@" ;;
    esac ;;
  stop:*) printf false > "$dir/running" ;;
  rm:*) rm -f "$dir/label" "$dir/running" ;;
  *) exit 125 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self { root, live, copy }
    }

    fn container(&self, network: bool) -> Container {
        let mut container = Container::with_path(
            &self.root.join("data"),
            "bot_fixture",
            "docker.io/library/alpine",
            network,
            Some(self.root.as_os_str()),
            &[],
        )
        .unwrap();
        container.mounts = [&self.live, &self.copy]
            .into_iter()
            .map(|path| {
                Mount::from_directory(&crate::projects::Directory::at(path).unwrap()).unwrap()
            })
            .collect();
        container
    }

    fn argv(&self) -> String {
        std::fs::read_to_string(self.root.join("argv")).unwrap()
    }
    fn stop_count(&self) -> usize {
        self.argv().matches("--remote=false stop --time=0").count()
    }
    fn stopped(&self) -> bool {
        std::fs::read_to_string(self.root.join("running")).unwrap() == "false"
    }
    fn lease(&self) -> std::fs::File {
        std::fs::File::open(&self.live).unwrap()
    }
    fn run(&self, text: &str) -> command::CheckedCommand {
        command::CheckedCommand::new(RunCommand {
            command: text.into(),
            cwd: ".".into(),
            timeout_seconds: Some(5),
            background: false,
            notify: None,
        })
        .unwrap()
    }
}

#[tokio::test]
async fn missing_and_rootful_podman_refuse() {
    let fixture = Fixture::new();
    let absent = Container::with_path(
        &fixture.root,
        "bot_fixture",
        "alpine",
        false,
        Some(OsStr::new("/does-not-exist:relative")),
        &[],
    )
    .unwrap();
    assert_eq!(absent.check().await.unwrap_err().to_string(), NOT_READY);
    assert!(absent.file_root().is_err());
    std::fs::write(fixture.root.join("rootful"), "").unwrap();
    assert_eq!(
        fixture
            .container(false)
            .client()
            .unwrap()
            .mapping()
            .await
            .unwrap_err()
            .to_string(),
        NOT_READY
    );
}

#[tokio::test]
async fn commands_mount_only_the_current_runs_agent_and_never_reuse_its_mount_for_another_run() {
    let fixture = Fixture::new();
    let owner = RuntimeLifecycle::new_shared();
    let place = command::place_of_lease(&fixture.lease()).unwrap();
    let container = fixture.container(false);
    let sockets = ["agent-a", "agent-b"].map(|name| fixture.root.join("data").join(name));
    let _first = std::os::unix::net::UnixListener::bind(&sockets[0]).unwrap();
    let _second = std::os::unix::net::UnixListener::bind(&sockets[1]).unwrap();
    for socket in [Some(sockets[0].clone()), Some(sockets[1].clone()), None] {
        let mounted = socket.is_some();
        super::super::ssh_agent::for_command(socket, async {
            let lock = container.lock(&owner).await.unwrap();
            let mut session = container.claim(&owner, lock).await.unwrap();
            assert!(container
                .prepare(&mut session, &place, std::pin::pin!(pending()))
                .await
                .unwrap());
            let exec = container
                .exec(&session, &place, "true", false, None)
                .unwrap();
            let env = format!(
                "SSH_AUTH_SOCK={}",
                super::super::ssh_agent::SOCKET_IN_SANDBOX
            );
            assert_eq!(
                exec.as_std().get_args().any(|arg| arg == env.as_str()),
                mounted
            );
            assert!(session.settle().await);
        })
        .await;
    }
    let log = fixture.argv();
    let creates: Vec<_> = log
        .lines()
        .filter(|line| line.contains(" create "))
        .collect();
    assert_eq!(creates.len(), 3, "{log}");
    for (line, path) in creates.iter().zip(sockets) {
        assert!(line.contains(&format!(
            "{}:{}:ro,Z,private,nosuid,nodev",
            path.display(),
            super::super::ssh_agent::SOCKET_IN_SANDBOX
        )));
    }
    assert!(!creates[2].contains(super::super::ssh_agent::SOCKET_IN_SANDBOX));
}

#[tokio::test]
async fn create_reuse_network_change_and_idle_stop() {
    let fixture = Fixture::new();
    let owner = RuntimeLifecycle::new_shared();
    let place = command::place_of_lease(&fixture.lease()).unwrap();
    let EngineConfig::Container {
        network: default, ..
    } = serde_json::from_value(
        serde_json::json!({"kind":"container","network":true,"desktop":true}),
    )
    .unwrap()
    else {
        panic!("expected a container engine")
    };
    assert!(default);
    for (network, image_id) in [(default, "1"), (default, "1"), (false, "1"), (false, "2")] {
        std::fs::write(fixture.root.join("image-id"), image_id).unwrap();
        let container = fixture.container(network);
        let lock = container.lock(&owner).await.unwrap();
        let mut session = container.claim(&owner, lock).await.unwrap();
        assert!(container
            .prepare(&mut session, &place, std::pin::pin!(pending()))
            .await
            .unwrap());
    }
    assert!(!fixture.stopped());
    let stops_before_idle = fixture.stop_count();
    tokio::time::pause();
    tokio::time::advance(IDLE + Duration::from_secs(1)).await;
    tokio::time::resume();
    for _ in 0..100 {
        if fixture.stop_count() > stops_before_idle && fixture.stopped() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(fixture.stop_count() > stops_before_idle);
    assert!(fixture.stopped());
    let argv = fixture.argv();
    assert_eq!(argv.matches("--remote=false create ").count(), 3);
    assert!(argv.contains(&format!(" -- {:064} -c exec sleep infinity", 2)));
    assert_eq!(argv.matches("--remote=false pull ").count(), 1);
    assert!(!argv.contains("--storage-opt"));
    assert!(!argv.contains("--user=0:0"));
    for flag in [
        "--userns=keep-id",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        "--read-only",
        "--network=none",
        "--network=private",
    ] {
        assert!(argv.contains(flag), "{flag}: {argv}");
    }
    for path in [&fixture.live, &fixture.copy] {
        let path = path.display();
        assert!(argv.contains(&format!("{path}:{path}:rw,z")));
    }
    assert!(argv.contains("/home:/home/kanto:rw,Z"));
}

#[tokio::test]
async fn single_id_uses_default_rootless_mapping_and_private_storage() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join("single"), "").unwrap();
    let owner = RuntimeLifecycle::new_shared();
    let container = fixture.container(true);
    let place = command::place_of_lease(&fixture.lease()).unwrap();
    let lock = container.lock(&owner).await.unwrap();
    let mut session = container.claim(&owner, lock).await.unwrap();
    assert_eq!(session.mapping, Mapping::SingleId);
    assert!(container
        .prepare(&mut session, &place, std::pin::pin!(pending()))
        .await
        .unwrap());
    let output = container
        .exec(&session, &place, "echo fixture", false, None)
        .unwrap()
        .output()
        .await
        .unwrap();
    assert!(output.status.success());

    let argv = fixture.argv();
    assert!(!argv.contains("--userns=keep-id"));
    let graph = container.single_id_storage.display();
    let mut private_commands = 0;
    for line in argv.lines() {
        if line.starts_with("--remote=false info ") {
            assert!(!line.contains("--storage-opt"));
        } else {
            assert!(line.starts_with(&format!("--remote=false --root {graph} ")));
            assert!(
                line.contains("--storage-driver=vfs --storage-opt=vfs.ignore_chown_errors=true")
            );
            private_commands += 1;
        }
    }
    assert!(private_commands >= 6); // Inspect, existence checks, pull, create, start, exec.
    let create = argv.lines().find(|line| line.contains(" create ")).unwrap();
    assert!(create.contains("--userns=host --user=0:0"));
}

#[tokio::test]
async fn single_id_image_mapping_failure_returns_only_setup_guidance() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join("single"), "").unwrap();
    std::fs::write(fixture.root.join("unmapped-image"), "").unwrap();
    let owner = RuntimeLifecycle::new_shared();
    let container = fixture.container(false);
    let place = command::place_of_lease(&fixture.lease()).unwrap();
    let lock = container.lock(&owner).await.unwrap();
    let mut session = container.claim(&owner, lock).await.unwrap();
    let error = container
        .prepare(&mut session, &place, std::pin::pin!(pending()))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), SUBIDS_REQUIRED);
    assert!(!fixture.argv().lines().any(|line| line.contains(" start ")));
}

#[tokio::test]
async fn failed_pull_does_not_create_a_container() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join("fail-pull"), "").unwrap();
    let owner = RuntimeLifecycle::new_shared();
    let container = fixture.container(false);
    let place = command::place_of_lease(&fixture.lease()).unwrap();
    let lock = container.lock(&owner).await.unwrap();
    let mut session = container.claim(&owner, lock).await.unwrap();
    let error = container
        .prepare(&mut session, &place, std::pin::pin!(pending()))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), PULL_FAILED);
    assert!(!fixture.argv().contains("--remote=false create "));
}

#[test]
fn shell_home_and_file_tools_share_a_checked_directory() {
    let fixture = Fixture::new();
    let container = fixture.container(false);
    ensure_private_home(&container.home).unwrap();
    std::fs::write(container.home.join("shared"), "bot file").unwrap();
    std::os::unix::fs::symlink(&*fixture.root, container.home.join("outside")).unwrap();
    let home = crate::projects::Directory::at(&container.home).unwrap();
    let place = command::place_of_lease(&home.listing_directory(".").unwrap()).unwrap();
    assert_eq!(container.cwd(&place).unwrap(), Path::new(SANDBOX_HOME));
    assert!(home.read("shared").unwrap().contains("bot file"));
    assert!(home.read("outside/podman").is_err());
    assert!(home.read("../home/shared").is_err());
}

#[tokio::test]
async fn exec_secrets_and_cancel_through_command_owner() {
    if rustix::process::getuid().is_root() {
        return;
    }
    let fixture = Fixture::new();
    let owner = RuntimeLifecycle::new_shared();
    let engine = Arc::new(fixture.container(false));
    let secret = "fixture value\nline\n";
    let report = command::run_authorized_with_secrets(
        &owner,
        fixture.lease(),
        &fixture.run(r#"printf '%s' "$TOKEN""#),
        ready(Ok(SecretEnvironment::for_tests(&[("TOKEN", secret)]))),
        Arc::new(|| Box::pin(ready(Ok(())))),
        engine.clone(),
        pending(),
    )
    .await
    .unwrap();
    assert!(report.ok(), "{}", report.render());
    assert_eq!(report.stdout, "[REDACTED]");
    assert!(fixture.stopped());
    let argv = fixture.argv();
    assert!(!argv.contains("fixture value"));
    assert!(argv.contains(&format!(
        "exec --workdir {} --env HOME=/home/kanto",
        fixture.live.display()
    )));

    let stops_before_cancel = fixture.stop_count();
    let report = command::run_authorized(
        &owner,
        fixture.lease(),
        &fixture.run("wait-for-stop"),
        Arc::new(|| Box::pin(ready(Ok(())))),
        engine,
        async {
            while !fixture.root.join("executing").is_file() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(report.outcome.status, CommandStatus::Cancelled);
    assert!(report.outcome.cleanup_confirmed);
    assert!(fixture.stop_count() > stops_before_cancel);
    assert!(fixture.stopped());
}
