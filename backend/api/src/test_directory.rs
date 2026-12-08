//! Owned disposable installation directories for API tests.
use std::{
    fs::{self, DirBuilder, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) struct TestDirectory(PathBuf);
impl TestDirectory {
    pub(crate) fn new(prefix: &str) -> Self {
        let builder = DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        loop {
            let path =
                std::env::temp_dir().join(format!("{prefix}-{:032x}", rand::random::<u128>()));
            match builder.create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("Couldn't create fixture directory: {error}"),
            }
        }
    }
}
impl std::ops::Deref for TestDirectory {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run fixture work only in a fresh directory explicitly prepared by the parent.
pub(crate) fn run_in_child(
    marker: &str,
    filter: &str,
    environment: &[(&str, &str)],
    check: impl FnOnce(&Path),
) {
    const MARKER_FILE: &str = ".kanto-test";
    if let Some(root) = std::env::var_os(marker).map(PathBuf::from) {
        assert!(root.is_absolute(), "fixture directory must be absolute");
        assert_eq!(
            root.canonicalize().unwrap(),
            std::env::current_dir().unwrap().canonicalize().unwrap(),
            "fixture directory must be the child working directory"
        );
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(root.as_os_str()));
        let mut entries = fs::read_dir(&root).unwrap();
        let entry = entries.next().expect("fixture marker is required").unwrap();
        assert!(entries.next().is_none(), "fixture directory must be unused");
        assert!(entry.file_type().unwrap().is_file());
        assert_eq!(entry.file_name(), std::ffi::OsStr::new(MARKER_FILE));
        assert_eq!(fs::read_to_string(entry.path()).unwrap(), filter);
        fs::remove_file(entry.path()).unwrap();
        check(&root);
        return;
    }

    let directory = TestDirectory::new("kanto-child");
    let root = directory.canonicalize().unwrap().join("workspace");
    fs::create_dir(&root).unwrap();
    fs::write(root.join(MARKER_FILE), filter).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    for name in [
        "PATH",
        "LD_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
        "SYSTEMROOT",
        "WINDIR",
        "SSL_CERT_FILE",
        "NIX_SSL_CERT_FILE",
        "LANG",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for name in [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "KANTO_DATA_DIR",
        "TMPDIR",
        "TEMP",
        "TMP",
    ] {
        command.env(name, &root);
    }
    let stdout = directory.join("stdout");
    let stderr = directory.join("stderr");
    let mut child = command
        .args(["--exact", filter, "--nocapture"])
        .envs(environment.iter().copied())
        .env(marker, &root)
        .env("NO_PROXY", "*")
        .current_dir(&root)
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).unwrap())
        .stderr(File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => break Err("fixture timed out".to_owned()),
            Err(error) => break Err(error.to_string()),
        }
    };
    if result.is_err() {
        let _ = child.kill();
        child.wait().expect("reap fixture child");
    }
    let stdout = fs::read(stdout).unwrap();
    let stderr = fs::read(stderr).unwrap();
    let stdout = String::from_utf8_lossy(&stdout);
    assert!(
        result.as_ref().is_ok_and(|status| status.success())
            && stdout.contains("test result: ok. 1 passed;"),
        "{filter}: {result:?}\n{stdout}\n{}",
        String::from_utf8_lossy(&stderr)
    );
}

pub(crate) async fn pairing_caller(
    store: &kanto_runtime::storage::installed::DurableStore,
) -> (
    TestDirectory,
    kanto_runtime::identity::caller::AuthenticatedCaller,
) {
    let root = TestDirectory::new("kanto-pairing-caller");
    let resources = crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
    let caller = kanto_runtime::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    (root, caller)
}

#[test]
fn removes_unique_directories_on_drop_and_unwind() {
    let first = TestDirectory::new("kanto-api-cleanup");
    let second = TestDirectory::new("kanto-api-cleanup");
    assert_ne!(first.0, second.0);
    let path = first.0.clone();
    drop(first);
    assert!(!path.exists());
    let path = second.0.clone();
    let _ = std::panic::catch_unwind(move || {
        let _directory = second;
        panic!("fixture assertion");
    });
    assert!(!path.exists());
}
