//! Actual multiprocess lock/start/auth/restart tests. This headless fixture is
//! intentionally distinct from production bundle and browser acceptance.
use super::*;
use kanto_client::connection::GoalConnection;
use kanto_client::local::{LocalDaemon, LocalInstallation};
use kanto_client::projects::{language::LanguageConnection, ProjectConnection};
use kanto_contracts::projects::language::*;
use std::{
    fs::File,
    os::{
        linux::net::SocketAddrExt,
        unix::{
            fs::{DirBuilderExt, PermissionsExt},
            net::{SocketAddr, UnixListener},
        },
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

#[test]
fn successful_fixture_removes_its_installation() {
    let fixture = Fixture::new();
    let root = fixture.root.clone();
    drop(fixture);
    assert!(!root.exists());
}

#[test]
fn optional_ipv6_accepts_missing_family_but_not_occupied_ports() {
    for errno in [
        rustix::io::Errno::AFNOSUPPORT,
        rustix::io::Errno::PROTONOSUPPORT,
        rustix::io::Errno::ADDRNOTAVAIL,
    ] {
        assert!(optional_ipv6_unavailable(
            &std::io::Error::from_raw_os_error(errno.raw_os_error())
        ));
    }
    assert!(!optional_ipv6_unavailable(&std::io::Error::from(
        std::io::ErrorKind::AddrInUse
    )));
    assert!(!optional_ipv6_unavailable(&std::io::Error::from(
        std::io::ErrorKind::PermissionDenied
    )));
}

#[test]
fn child_server() {
    if std::env::var_os("KANTO_DAEMON_FIXTURE").is_none() {
        return;
    }
    let directory =
        Arc::new(Directory::open(&kanto_platform::paths::default_data_dir().unwrap()).unwrap());
    std::fs::write(
        directory.path.join("fixture.pid"),
        std::process::id().to_string(),
    )
    .unwrap();
    let port = std::env::var("KANTO_DAEMON_PORT").unwrap().parse().unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(run(directory, port, kanto_api::host::headless_frontend()))
        .unwrap();
}
#[test]
fn child_client() {
    if std::env::var_os("KANTO_DAEMON_FIXTURE_CLIENT").is_none() {
        return;
    }
    let installation = LocalInstallation::open(
        &kanto_platform::paths::default_data_dir().unwrap(),
        std::env::var("KANTO_DAEMON_PORT").unwrap().parse().unwrap(),
    )
    .unwrap();
    let daemon = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(installation.ensure_running(Path::new(
            &std::env::var("KANTO_DAEMON_FIXTURE_EXE").unwrap(),
        )))
        .unwrap();
    std::fs::write(
        std::env::var("KANTO_DAEMON_FIXTURE_RESULT").unwrap(),
        serde_json::to_vec(&daemon.ready).unwrap(),
    )
    .unwrap();
}
use std::path::Path;
struct ClientProcess(Child);
impl std::ops::Deref for ClientProcess {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}
impl std::ops::DerefMut for ClientProcess {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}
impl Drop for ClientProcess {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}
struct Fixture {
    root: std::path::PathBuf,
    port: u16,
    _port_reservation: Option<UnixListener>,
}
impl Fixture {
    fn new() -> Self {
        for _ in 0..128 {
            let tcp = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = tcp.local_addr().unwrap().port();
            let _tcp6 = match std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
                Ok(listener) => Some(listener),
                Err(error) if optional_ipv6_unavailable(&error) => None,
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => continue,
                Err(error) => panic!("Could not bind fixture IPv6 loopback: {error}"),
            };
            // Keep other fixture processes off this port through launches and
            // restarts without leaving reservations behind on process exit.
            let uid = rustix::process::geteuid().as_raw();
            let name = format!("kanto-daemon-fixture-{uid}-{port}");
            let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
            match UnixListener::bind_addr(&addr) {
                Ok(reservation) => {
                    let mut fixture = Self::new_on_port(port);
                    fixture._port_reservation = Some(reservation);
                    return fixture;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => continue,
                Err(error) => panic!("Could not reserve fixture port {port}: {error}"),
            }
        }
        panic!("Could not reserve a fixture port on both loopback families");
    }

    /// Builds the fixture for a port the caller already owns. The caller keeps
    /// its bound socket alive for the whole test, so an intentionally occupied
    /// port never goes through a release-and-rebind window that another test
    /// could acquire.
    fn new_on_port(port: u16) -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-daemon-test-{:032x}", rand::random::<u128>()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        Directory::open(&root.join("data")).unwrap();
        let executable = std::env::current_exe().unwrap();
        // The launcher invokes an installed executable. Only the test wrapper
        // maps that call onto the actual test process's registered headless host.
        let wrapper = root.join("fixture-daemon");
        use std::io::Write;
        let mut file = File::create(&wrapper).unwrap();
        writeln!(
            file,
            "#!/bin/sh\nexec '{}' --exact installation::tests::child_server --nocapture",
            executable.display()
        )
        .unwrap();
        file.set_permissions(std::fs::Permissions::from_mode(0o700))
            .unwrap();
        Self {
            root,
            port,
            _port_reservation: None,
        }
    }
    fn installation(&self) -> LocalInstallation {
        LocalInstallation::open(&self.root.join("data"), self.port).unwrap()
    }
    async fn record_owned_pid(&self) {
        let stream = tokio::net::UnixStream::connect(self.root.join("data/daemon.sock"))
            .await
            .unwrap();
        let peer = stream.peer_cred().unwrap();
        assert_eq!(peer.uid(), rustix::process::geteuid().as_raw());
        let pid = peer.pid().unwrap();
        assert_eq!(
            std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap(),
            self.root.join("data")
        );
        std::fs::write(self.root.join("data/fixture.pid"), pid.to_string()).unwrap();
    }
    fn client(&self, number: usize) -> ClientProcess {
        ClientProcess(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "installation::tests::child_client",
                    "--nocapture",
                ])
                .env("KANTO_DAEMON_FIXTURE_CLIENT", "1")
                .env("KANTO_DAEMON_FIXTURE", "1")
                .env("KANTO_DATA_DIR", self.root.join("data"))
                .env("KANTO_DAEMON_PORT", self.port.to_string())
                .env_remove("KANTO_DATABASE_URL")
                .env_remove("KANTO_STORAGE_PATH")
                .env_remove("KANTO_STORAGE_KIND")
                .env("HOME", &self.root)
                .env("XDG_CONFIG_HOME", &self.root)
                .env("XDG_DATA_HOME", &self.root)
                .env("XDG_CACHE_HOME", &self.root)
                .env("XDG_RUNTIME_DIR", &self.root)
                .env(
                    "KANTO_DAEMON_FIXTURE_EXE",
                    std::env::var_os("KANTO_TEST_PACKAGED_DAEMON")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| self.root.join("fixture-daemon")),
                )
                .env_remove("LD_LIBRARY_PATH")
                .env(
                    "KANTO_DAEMON_FIXTURE_RESULT",
                    self.root.join(format!("client-{number}.json")),
                )
                .stdout(Stdio::null())
                .stderr(File::create(self.root.join(format!("client-{number}.log"))).unwrap())
                .spawn()
                .unwrap(),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Client guards have already killed and joined launchers. Include the packaged
        // daemon, which does not write fixture.pid, and wait before releasing its root.
        for entry in std::fs::read_dir("/proc").unwrap().flatten() {
            let Ok(raw) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            if std::fs::read_link(entry.path().join("cwd")).ok().as_ref()
                != Some(&self.root.join("data"))
            {
                continue;
            }
            let Some(pid) = rustix::process::Pid::from_raw(raw) else {
                continue;
            };
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
            for _ in 0..750 {
                if std::fs::read_link(entry.path().join("cwd")).ok().as_ref()
                    != Some(&self.root.join("data"))
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if std::fs::read_link(entry.path().join("cwd")).ok().as_ref()
                == Some(&self.root.join("data"))
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                for _ in 0..100 {
                    if std::fs::read_link(entry.path().join("cwd")).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        if std::thread::panicking() {
            eprintln!("Failed daemon fixture: {}", self.root.display());
        } else {
            std::fs::remove_dir_all(&self.root).expect("remove successful daemon fixture");
        }
    }
}
#[test]
fn concurrent_processes_share_authority_auth_and_restart_persistence() {
    let f = Fixture::new();
    let mut clients: Vec<_> = (0..6).map(|n| f.client(n)).collect();
    for child in &mut clients {
        assert!(
            child.wait().unwrap().success(),
            "inspect {}",
            f.root.display()
        );
    }
    let first: DaemonReady =
        serde_json::from_slice(&std::fs::read(f.root.join("client-0.json")).unwrap()).unwrap();
    for n in 1..6 {
        let ready: DaemonReady = serde_json::from_slice(
            &std::fs::read(f.root.join(format!("client-{n}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(first, ready);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let installation = f.installation();
        let daemon = installation.connect().await.unwrap();
        f.record_owned_pid().await;
        // The first local attach created the owner: no setup screen and no password.
        assert!(!daemon.ready.setup_required);
        let (_principal, connection) = daemon.connection().await.unwrap();
        let tcp = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(5)).build().unwrap();
        let origin = installation.origin();
        for path in ["/api/daemon/session","/api/daemon/shutdown","/api/conversations/goal"] {
            assert_eq!(tcp.post(format!("{origin}{path}")).header("origin",&origin).json(&serde_json::json!({})).send().await.unwrap().status(),401);
        }
        assert_eq!(tcp.post(format!("{origin}/api/daemon/ready")).header("origin",&origin).json(&serde_json::json!({})).send().await.unwrap().status(),404,"private identity is not public TCP readiness");
        // The local owner retired the remote first-owner proof, and a passwordless
        // owner has no password for remote sign-in.
        assert!(!f.root.join("data/initialization-token").exists());
        assert_ne!(tcp.post(format!("{origin}/api/provider/setup/complete")).header("origin",&origin)
            .json(&serde_json::json!({"request":{"initialization_token":"stale","username":"fixture","password":"private fixture password"}}))
            .send().await.unwrap().status(),200);
        let saved_owner: serde_json::Value = serde_json::from_slice(&std::fs::read(f.root.join("data/native-session.json")).unwrap()).unwrap();
        let status: serde_json::Value = tcp.post(format!("{origin}/api/auth/status")).header("origin",&origin).bearer_auth(saved_owner["token"].as_str().unwrap()).json(&serde_json::json!({})).send().await.unwrap().json().await.unwrap();
        let owner = status["username"].as_str().unwrap().to_owned();
        assert!(daemon.login(&owner,"private fixture password").await.is_err(), "a passwordless owner cannot sign in with a password");
        let goal = connection.create_goal("Survives actual daemon restart".into()).await.unwrap();
        assert_eq!(goal.revision,1);
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(f.root.join("data/native-session.json")).unwrap()).unwrap();
        let bearer = raw["token"].as_str().unwrap();
        // Private Unix ingress and public loopback HTTP must share the actual
        // installed parser cache, not construct one service per transport.
        let project = f.root.join("data/project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("a.rs"), "fn saved() {}\n").unwrap();
        let selected = connection.open_project(
            kanto_contracts::projects::ProjectTarget::Directory(project.to_string_lossy().into_owned()), None,
        ).await.unwrap();
        let opened = connection.open_language_document(OpenDocument {
            scope: LanguageScope {
                runtime_id: first.installation_id.clone(), project_directory_id: selected.directory.unwrap().id,
                client_epoch: "managed-fixture-epoch".into(), chat_id: None,
            },
            path: "a.rs".into(), language: "rust".into(), revision: 3, content: "fn unsaved() {}\n".into(),
        }).await.unwrap();
        let network = kanto_client::http::HttpConnection::new(&origin, bearer).unwrap();
        let syntax = SyntaxRequest { document: opened.document, range: ByteRange { start: 0, end: 15 } };
        let view = network.project_syntax(syntax.clone()).await.unwrap();
        assert_eq!(view.document, syntax.document);
        assert_eq!(view.support, SyntaxSupport::TreeSitter);
        assert!(!view.highlights.is_empty());
        assert_eq!(std::fs::read_to_string(project.join("a.rs")).unwrap(), "fn saved() {}\n");
        for (header,value,status) in [("origin","https://hostile.test",403),("host","hostile.test",421)] {
            assert_eq!(tcp.post(format!("{origin}/api/daemon/shutdown")).bearer_auth(bearer).header(header,value).json(&serde_json::json!({})).send().await.unwrap().status(),status);
        }
        assert_eq!(tcp.post(format!("{origin}/api/auth/logout")).header("origin",&origin).bearer_auth(bearer).json(&serde_json::json!({})).send().await.unwrap().status(),200);
        assert_eq!(connection.project_syntax(syntax.clone()).await, Err(kanto_client::connection::ClientError::Unauthorized));
        assert_eq!(network.project_syntax(syntax.clone()).await, Err(kanto_client::connection::ClientError::Unauthorized));
        // Logout revoked the saved session; the local socket mints a fresh one on demand.
        let (_, connection) = daemon.connection().await.unwrap();
        // Expire only this disposable installation's sessions without waiting
        // for wall-clock expiry or mutating the application's clock/policy.
        rusqlite::Connection::open(f.root.join("data/kanto.sqlite3")).unwrap()
            .execute("update auth_sessions set expires_at=0", []).unwrap();
        assert!(connection.project_syntax(syntax.clone()).await.is_err(), "expired sessions are refused");
        let (_, connection) = daemon.connection().await.unwrap();
        assert!(connection.project_syntax(syntax.clone()).await.is_ok(), "an expired local session is replaced on demand");
        daemon.shutdown().await.unwrap();
        for _ in 0..100 {
            let lock = Directory::open(&f.root.join("data")).unwrap().file("daemon.lock",false).unwrap();
            if lock.try_lock().is_ok() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // New launcher process, not a client-owned server task.
        assert!(f.client(6).wait().unwrap().success());
        let restarted = installation.connect().await.unwrap();
        f.record_owned_pid().await;
        assert_eq!(restarted.ready.installation_id,first.installation_id);
        assert_ne!(restarted.ready.instance_id,first.instance_id);
        assert!(!restarted.ready.setup_required);
        let (_, connection) = restarted.connection().await.unwrap();
        assert_eq!(connection.goal(goal.chat_id).await.unwrap(),goal);
        // Abrupt death leaves metadata/socket but the OS releases the lock.
        let pid: i32 = std::fs::read_to_string(f.root.join("data/fixture.pid")).unwrap().parse().unwrap();
        assert_eq!(std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap(), f.root.join("data"));
        rustix::process::kill_process(rustix::process::Pid::from_raw(pid).unwrap(), rustix::process::Signal::KILL).unwrap();
        for _ in 0..100 {
            let lock = Directory::open(&f.root.join("data")).unwrap().file("daemon.lock",false).unwrap();
            if lock.try_lock().is_ok() { break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let stale_socket = f.root.join("data/daemon.sock");
        assert!(stale_socket.exists());
        // A crash can leave the socket at its initial mode, before chmod.
        std::fs::set_permissions(&stale_socket, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(f.client(7).wait().unwrap().success());
        let recovered = installation.connect().await.unwrap();
        f.record_owned_pid().await;
        assert_eq!(recovered.ready.installation_id, first.installation_id);
        assert_ne!(recovered.ready.instance_id, restarted.ready.instance_id);
        let (_, connection) = recovered.connection().await.unwrap();
        assert_eq!(connection.goal(goal.chat_id).await.unwrap(), goal);
        recovered.shutdown().await.unwrap();
    });
}
#[tokio::test]
async fn foreign_port_is_not_contacted_and_private_files_reject_links_and_permissions() {
    // Own the occupied socket before the fixture exists, for the whole test:
    // the port can never be lost to another fixture between an ephemeral probe
    // and this bind.
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let f = Fixture::new_on_port(port);
    let installation = f.installation();
    assert!(installation
        .ensure_running(&f.root.join("fixture-daemon"))
        .await
        .is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err(),
        "foreign listener must receive no connection or bearer"
    );
    assert!(!f.root.join("data/installation-id").exists());
    let directory = Directory::open(&f.root.join("data")).unwrap();
    let outside = f.root.join("outside");
    std::fs::write(&outside, "unchanged").unwrap();
    std::os::unix::fs::symlink(&outside, f.root.join("data/native-session.json")).unwrap();
    assert!(directory.read("native-session.json").is_err());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "unchanged");
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::hard_link(&outside, f.root.join("data/linked-secret")).unwrap();
    assert!(directory.read("linked-secret").is_err());
    std::os::unix::fs::symlink(f.root.join("data"), f.root.join("alias")).unwrap();
    assert!(Directory::open(&f.root.join("alias/child")).is_err());
    std::fs::set_permissions(f.root.join("data"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(f.installation_result().is_ok());
    assert_eq!(
        std::fs::metadata(f.root.join("data"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    std::fs::set_permissions(f.root.join("data"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(f.installation_result().is_err());
}

/// The managed composition path shares the standalone installation authority:
/// a second managed start on a held root refuses before binding, bootstrap or
/// any pending database transition.
#[tokio::test]
async fn managed_run_refuses_a_second_daemon_on_a_held_root() {
    let f = Fixture::new();
    let directory = Arc::new(Directory::open(&f.root.join("data")).unwrap());
    let authority =
        crate::lifecycle::InstallationAuthority::acquire_at(Arc::clone(&directory)).unwrap();
    let error = run(directory, f.port, kanto_api::host::headless_frontend())
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("Another daemon owns this installation"),
        "managed run must refuse at the shared authority, got: {error:#}"
    );
    drop(authority);
}

#[tokio::test]
async fn failed_spawn_is_bounded_and_does_not_claim_an_authority() {
    let f = Fixture::new();
    let executable = f.root.join("failed-daemon");
    std::fs::write(&executable, "#!/bin/sh\nexit 9\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let started = std::time::Instant::now();
    assert!(f.installation().ensure_running(&executable).await.is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(!f.root.join("data/installation-id").exists());
    Directory::open(&f.root.join("data"))
        .unwrap()
        .file("daemon.lock", false)
        .unwrap()
        .try_lock()
        .unwrap();
}

/// Starts this fixture's daemon through a real client process, which is the first
/// local attach, and then attaches in this process like the desktop apps do.
async fn start_daemon(f: &Fixture, client: usize) -> LocalDaemon {
    assert!(f.client(client).wait().unwrap().success());
    f.installation().connect().await.unwrap()
}

fn tcp_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

#[tokio::test]
async fn first_local_attach_signs_in_the_owner_without_setup_or_password() {
    let f = Fixture::new();
    let daemon = start_daemon(&f, 90).await;
    assert!(
        !daemon.ready.setup_required,
        "no setup screen for this user"
    );
    assert!(!f.root.join("data/initialization-token").exists());
    let session_file = f.root.join("data/native-session.json");
    assert_eq!(
        std::fs::metadata(&session_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let (principal, connection) = daemon.connection().await.unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&session_file).unwrap()).unwrap();
    assert_eq!(saved["user_id"].as_str(), Some(principal.user_id.as_str()));
    // A later attach reuses the saved owner session instead of minting another.
    let attached = f.installation().connect().await.unwrap();
    let (again, _) = attached.connection().await.unwrap();
    assert_eq!(again, principal);
    let saved_again: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&session_file).unwrap()).unwrap();
    assert!(
        saved["token"].as_str().is_some() && saved["token"] == saved_again["token"],
        "the reattach must reuse the original session token"
    );
    assert!(connection.selected_project().await.is_ok());
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn tcp_origin_and_forged_headers_never_sign_the_owner_in() {
    let f = Fixture::new();
    let daemon = start_daemon(&f, 91).await;
    let origin = daemon.ready.origin.clone();
    let tcp = tcp_client();
    let sessions = || {
        rusqlite::Connection::open(f.root.join("data/kanto.sqlite3"))
            .unwrap()
            .query_row("select count(*) from auth_sessions", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    let before = sessions();
    // Local-only routes answer as absent over TCP; API routes refuse anonymous callers.
    for (path, expected) in [
        ("/api/daemon/local-session", 404u16),
        ("/api/daemon/web-link", 401u16),
        ("/api/daemon/shutdown", 401u16),
    ] {
        let response = tcp
            .post(format!("{origin}{path}"))
            .header("origin", &origin)
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        assert!(response.headers().get("set-cookie").is_none(), "{path}");
    }
    let guessed = tcp
        .post(format!("{origin}/api/auth/link"))
        .header("origin", &origin)
        .header("content-type", "application/x-www-form-urlencoded")
        .body("token=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        .send()
        .await
        .unwrap();
    assert_eq!(guessed.status(), 401);
    assert!(guessed.headers().get("set-cookie").is_none());
    let status: serde_json::Value = tcp
        .post(format!("{origin}/api/auth/status"))
        .header("origin", &origin)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["authenticated"], false);
    assert_eq!(sessions(), before, "no TCP request created a session");
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn one_time_web_link_signs_a_browser_in_once_and_expires() {
    let f = Fixture::new();
    let daemon = start_daemon(&f, 92).await;
    let origin = daemon.ready.origin.clone();
    let tcp = tcp_client();
    let link = daemon.web_link().await.unwrap();
    assert!(
        link.starts_with(&format!("{origin}/api/auth/link?token=")),
        "{link}"
    );
    for method in [reqwest::Method::HEAD, reqwest::Method::GET] {
        let preview = tcp.request(method, link.as_str()).send().await.unwrap();
        assert_eq!(preview.status(), 200);
        assert_eq!(preview.headers()["cache-control"], "no-store");
        assert!(preview.headers().get("set-cookie").is_none());
    }
    let submit = |link: &str| {
        let (_, token) = link.split_once("?token=").unwrap();
        tcp.post(format!("{origin}/api/auth/link"))
            .header("origin", &origin)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("token={token}"))
    };
    let response = submit(&link).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert!(cookie.starts_with("kanto_session="), "{cookie}");
    let page = response.text().await.unwrap();
    assert!(
        page.contains("content=\"0; url=/\""),
        "the page moves on without the token"
    );
    let status: serde_json::Value = tcp
        .post(format!("{origin}/api/auth/status"))
        .header("origin", &origin)
        .header("cookie", &cookie)
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        status["authenticated"], true,
        "the cookie is an ordinary owner session"
    );
    assert_eq!(
        submit(&link).send().await.unwrap().status(),
        401,
        "a link is single use"
    );
    let expired = daemon.web_link().await.unwrap();
    rusqlite::Connection::open(f.root.join("data/kanto.sqlite3"))
        .unwrap()
        .execute("update auth_links set expires_at=0", [])
        .unwrap();
    assert_eq!(
        submit(&expired).send().await.unwrap().status(),
        401,
        "an expired link fails"
    );
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn owner_password_is_set_over_the_socket_then_signs_in_remotely() {
    use kanto_client::identity::IdentityConnection;
    let f = Fixture::new();
    let daemon = start_daemon(&f, 94).await;
    let origin = daemon.ready.origin.clone();
    let tcp = tcp_client();
    let (_principal, connection) = daemon.connection().await.unwrap();
    let status = connection.auth_status().await.unwrap();
    let username = status.username.clone().expect("the owner has a username");
    assert!(!status.has_password, "a new owner has no password yet");
    let login = |password: &str| {
        tcp.post(format!("{origin}/api/auth/login"))
            .header("origin", &origin)
            .json(&serde_json::json!({"username": username, "password": password}))
            .send()
    };
    assert_eq!(
        login("owner password one").await.unwrap().status(),
        401,
        "no password, no remote sign-in"
    );
    connection
        .set_password("owner password one".into(), None)
        .await
        .unwrap();
    assert!(connection.auth_status().await.unwrap().has_password);
    let accepted = login("owner password one").await.unwrap();
    assert_eq!(accepted.status(), 200);
    assert!(accepted.headers().get("set-cookie").is_some());
    // Replacing the password needs the current one, so a session alone cannot.
    assert!(connection
        .set_password("owner password two".into(), None)
        .await
        .is_err());
    assert!(connection
        .set_password("owner password two".into(), Some("not the password".into()))
        .await
        .is_err());
    connection
        .set_password(
            "owner password two".into(),
            Some("owner password one".into()),
        )
        .await
        .unwrap();
    assert_eq!(login("owner password one").await.unwrap().status(), 401);
    assert_eq!(login("owner password two").await.unwrap().status(), 200);
    // Another account's session is refused by the admin gate.
    let reader_token = "r".repeat(43);
    rusqlite::Connection::open(f.root.join("data/kanto.sqlite3"))
        .unwrap()
        .execute_batch(&format!(
            "insert into users(id,username,role,enabled,created_at,updated_at) values('reader-id','reader','user',1,1,1);\
             insert into auth_sessions(token_hash,user_id,expires_at,created_at) values('{}','reader-id',9999999999,1);",
            kanto_runtime::identity::token_hash(&reader_token)
        ))
        .unwrap();
    let refused = tcp
        .post(format!("{origin}/api/auth/password"))
        .header("origin", &origin)
        .bearer_auth(&reader_token)
        .json(&serde_json::json!({"password": "reader password one"}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 403, "only the owner can set the password");
    daemon.shutdown().await.unwrap();
}

impl Fixture {
    fn installation_result(&self) -> Result<LocalInstallation> {
        LocalInstallation::open(&self.root.join("data"), self.port)
    }
}
