//! Write and verify the bundle shared by packaging, installation and managed startup.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::Path,
};

const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_ASSETS: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const SDK_DIR: &str = "providers/claude_agent_sdk";
const SDK_FILES: [&str; 5] = [
    "bridge.py",
    "install.py",
    "requirements.txt",
    "requirements.lock",
    "README.md",
];

#[derive(Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    api_version: u32,
    server_sha256: String,
    files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    claude_sdk_helper: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    browser_toolchain_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installer_sha256: Option<String>,
}

#[derive(Serialize)]
pub(super) struct InstallFile {
    size: u64,
    pub(super) sha256: String,
}

#[cfg(unix)]
fn open_file(path: &Path, limit: u64) -> Result<File> {
    use rustix::fs::{open, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    let file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .with_context(|| format!("Open {}", path.display()))?,
    );
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1 && metadata.len() <= limit,
        "Expected a bounded, singly linked regular file: {}",
        path.display()
    );
    Ok(file)
}

/// Windows has no stable link count, so a bundle file is a bounded regular
/// file opened without following a link or junction in its place.
#[cfg(windows)]
fn open_file(path: &Path, limit: u64) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("Open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && metadata.len() <= limit,
        "Expected a bounded regular file: {}",
        path.display()
    );
    Ok(file)
}

/// The installer is run by hand on Unix, so it must carry the execute bit.
/// Windows has no such bit; there it only has to be a regular file.
fn executable_file(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

/// A manifest asset name always uses `/`, whatever the platform separator.
fn asset_name(relative: &Path) -> Result<String> {
    let parts = relative
        .components()
        .map(|part| match part {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .context("Invalid or non-UTF-8 asset path.")?;
    Ok(parts.join("/"))
}

fn directory_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_dir(),
                "Expected a directory: {}",
                path.display()
            );
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

fn digest(path: &Path, limit: u64) -> Result<InstallFile> {
    let mut file = open_file(path, limit)?.take(limit + 1);
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    ensure!(
        file.limit() > 0,
        "Bundle file grew beyond its bound: {}",
        path.display()
    );
    Ok(InstallFile {
        size: limit + 1 - file.limit(),
        sha256: data_encoding::HEXLOWER.encode(&hash.finalize()),
    })
}

fn public_inventory(public: &Path) -> Result<BTreeMap<String, InstallFile>> {
    ensure!(directory_exists(public)?, "Bundle is missing public/.");
    let mut files = BTreeMap::new();
    let mut folders = vec![public.to_owned()];
    let mut entries = 0;
    let mut total = 0;
    while let Some(folder) = folders.pop() {
        let mut children = fs::read_dir(&folder)?.peekable();
        ensure!(
            children.peek().is_some(),
            "Empty public directory: {}",
            folder.display()
        );
        for child in children {
            let child = child?;
            entries += 1;
            ensure!(entries <= MAX_ENTRIES, "Invalid bundle file inventory.");
            let path = child.path();
            if child.file_type()?.is_dir() {
                folders.push(path);
                continue;
            }
            let name = asset_name(path.strip_prefix(public)?)?;
            let file = digest(&path, MAX_FILE.min(MAX_ASSETS - total))?;
            total += file.size;
            files.insert(format!("public/{name}"), file);
        }
    }
    ensure!(
        files.contains_key("public/index.html")
            && files.keys().any(|p| p.ends_with(".js"))
            && files.keys().any(|p| p.ends_with(".wasm"))
            && files.keys().any(|p| p.ends_with(".css")),
        "Bundle lacks required HTML/JS/Wasm/CSS assets."
    );
    Ok(files)
}

fn inventory(package: &Path, executable: &Path) -> Result<BTreeMap<String, InstallFile>> {
    let mut files = public_inventory(&package.join("public"))?;
    files.insert("kanto-daemon".into(), digest(executable, MAX_FILE)?);
    let browser = package.join("browser");
    if directory_exists(&browser)? {
        files.insert(
            "browser/toolchain.json".into(),
            digest(&browser.join("toolchain.json"), 4096)?,
        );
    }
    if directory_exists(&package.join("providers"))? && directory_exists(&package.join(SDK_DIR))? {
        for name in SDK_FILES {
            let relative = format!("{SDK_DIR}/{name}");
            let file = digest(&package.join(&relative), MAX_FILE)?;
            files.insert(relative, file);
        }
    }
    let installer = package.join("install-user-daemon.py");
    if let Ok(metadata) = installer.symlink_metadata() {
        ensure!(
            executable_file(&metadata),
            "Daemon installer must be an executable regular file."
        );
        files.insert(
            "install-user-daemon.py".into(),
            digest(&installer, MAX_MANIFEST)?,
        );
    }
    Ok(files)
}

fn manifest(files: &BTreeMap<String, InstallFile>) -> Manifest {
    Manifest {
        installer_sha256: files
            .get("install-user-daemon.py")
            .map(|file| file.sha256.clone()),
        api_version: kanto_contracts::daemon::API_VERSION,
        server_sha256: files["kanto-daemon"].sha256.clone(),
        files: files
            .iter()
            .filter_map(|(name, file)| {
                let asset = name.strip_prefix("public/")?;
                Some((asset.to_owned(), file.sha256.clone()))
            })
            .collect(),
        claude_sdk_helper: files
            .iter()
            .filter(|(name, _)| name.starts_with("providers/"))
            .map(|(name, file)| (name.clone(), file.sha256.clone()))
            .collect(),
        browser_toolchain_sha256: files
            .get("browser/toolchain.json")
            .map(|file| file.sha256.clone()),
    }
}

pub(super) fn write(package: &Path, executable: &Path) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(&manifest(&inventory(package, executable)?))?;
    ensure!(
        bytes.len() as u64 <= MAX_MANIFEST,
        "Bundle manifest exceeds its bound."
    );
    use std::io::Write as _;
    File::create_new(package.join("bundle.json"))?.write_all(&bytes)?;
    Ok(())
}

pub(super) fn verify(package: &Path, executable: &Path) -> Result<BTreeMap<String, InstallFile>> {
    let path = package.join("bundle.json");
    let mut bytes = Vec::new();
    open_file(&path, MAX_MANIFEST)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_MANIFEST,
        "Bundle manifest exceeds its bound."
    );
    let expected: Manifest = serde_json::from_slice(&bytes)?;
    ensure!(
        expected.api_version == kanto_contracts::daemon::API_VERSION,
        "Bundle API version mismatch."
    );
    let mut files = inventory(package, executable)?;
    ensure!(
        expected == manifest(&files),
        "Daemon, assets or helpers do not match the bundle manifest."
    );
    files.insert(
        "bundle.json".into(),
        InstallFile {
            size: bytes.len() as u64,
            sha256: data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes)),
        },
    );
    Ok(files)
}

pub(super) fn install_files(
    package: &Path,
    executable: &Path,
) -> Result<BTreeMap<String, InstallFile>> {
    let mut files = verify(package, executable)?;
    let licence = "quickjs-LICENSE.txt";
    files.insert(
        licence.into(),
        digest(&package.join(licence), MAX_MANIFEST)?,
    );
    let icons = "lobe-icons-LICENSE.txt";
    if package.join(icons).symlink_metadata().is_ok() {
        files.insert(icons.into(), digest(&package.join(icons), MAX_MANIFEST)?);
    }
    let report = "runtime-dependencies.txt";
    let report_path = package.join(report);
    if report_path.symlink_metadata().is_ok() {
        files.insert(report.into(), digest(&report_path, MAX_MANIFEST)?);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_use_forward_slashes() {
        assert_eq!(
            asset_name(&Path::new("assets").join("app.js")).unwrap(),
            "assets/app.js"
        );
        assert_eq!(asset_name(Path::new("index.html")).unwrap(), "index.html");
        assert!(asset_name(&Path::new("..").join("outside")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_requires_matching_executable_and_complete_unlinked_assets() {
        let root =
            std::env::temp_dir().join(format!("kanto-bundle-test-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(root.join("public")).unwrap();
        let executable = root.join("kanto-daemon");
        std::fs::write(&executable, b"fixture executable").unwrap();
        let mut files = BTreeMap::new();
        for name in ["index.html", "app.js", "app.wasm", "app.css"] {
            let path = root.join("public").join(name);
            std::fs::write(&path, name).unwrap();
            files.insert(name.to_owned(), digest(&path, MAX_FILE).unwrap().sha256);
        }
        let manifest = serde_json::json!({
            "api_version": kanto_contracts::daemon::API_VERSION,
            "server_sha256": digest(&executable, MAX_FILE).unwrap().sha256,
            "files": files,
        });
        let save = |value: &serde_json::Value| {
            std::fs::write(root.join("bundle.json"), serde_json::to_vec(value).unwrap()).unwrap()
        };
        save(&manifest);
        verify(&root, &executable).unwrap();
        let stray = root.join("public/stray");
        std::os::unix::fs::symlink(&executable, &stray).unwrap();
        assert!(verify(&root, &executable).is_err());
        fs::remove_file(&stray).unwrap();
        fs::write(&stray, b"unlisted regular file").unwrap();
        assert!(verify(&root, &executable).is_err());
        fs::remove_file(&stray).unwrap();
        for field in ["installed", "licences_sha256"] {
            let mut former = manifest.clone();
            former[field] = serde_json::json!({});
            save(&former);
            assert!(verify(&root, &executable).is_err(), "accepted {field}");
        }
        save(&manifest);
        std::fs::write(&executable, b"wrong executable").unwrap();
        assert!(verify(&root, &executable).is_err());
        std::fs::write(&executable, b"fixture executable").unwrap();
        std::fs::remove_file(root.join("public/app.wasm")).unwrap();
        assert!(verify(&root, &executable).is_err());
        std::fs::write(root.join("public/app.wasm"), b"app.wasm").unwrap();
        std::fs::write(root.join("public/app.css"), b"wrong CSS").unwrap();
        assert!(verify(&root, &executable).is_err());
        std::fs::remove_file(root.join("public/app.css")).unwrap();
        std::os::unix::fs::symlink(&executable, root.join("public/app.css")).unwrap();
        assert!(verify(&root, &executable).is_err());
        std::fs::remove_file(root.join("public/app.css")).unwrap();
        std::fs::write(root.join("public/app.css"), b"app.css").unwrap();
        for missing in ["index.html", "app.js", "app.css", "app.wasm"] {
            let mut incomplete = manifest.clone();
            incomplete["files"].as_object_mut().unwrap().remove(missing);
            save(&incomplete);
            assert!(verify(&root, &executable).is_err());
        }
        let mut traversal = manifest.clone();
        traversal["files"]["../outside"] = "invalid".into();
        save(&traversal);
        assert!(verify(&root, &executable).is_err());
        for version in [0, 1, kanto_contracts::daemon::API_VERSION + 1] {
            let mut incompatible = manifest.clone();
            incompatible["api_version"] = version.into();
            save(&incompatible);
            assert!(
                verify(&root, &executable).is_err(),
                "bundle version {version} must not attach"
            );
        }
        save(&manifest);
        verify(&root, &executable).unwrap();
        std::fs::create_dir(root.join("browser")).unwrap();
        let descriptor = root.join("browser/toolchain.json");
        std::fs::write(&descriptor, b"{\"version\":1}").unwrap();
        assert!(
            verify(&root, &executable).is_err(),
            "Undeclared browser toolchain must be refused"
        );
        let mut with_browser = manifest.clone();
        with_browser["browser_toolchain_sha256"] = digest(&descriptor, 4096).unwrap().sha256.into();
        save(&with_browser);
        verify(&root, &executable).unwrap();
        std::fs::write(&descriptor, b"changed toolchain").unwrap();
        assert!(verify(&root, &executable).is_err());
        std::fs::remove_dir_all(root.join("browser")).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
