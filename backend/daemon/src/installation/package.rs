//! Write and verify the bundle shared by packaging, installation and managed startup.
//!
//! The folders beside the daemon, its own libraries (`lib/`), notices (`share/`) and the
//! browser (`browser/`), are listed file by file with their sizes, hashes and execute bits.
//! Packaging and installation check every hash; a managed start checks names, sizes and
//! modes only, since hashing the browser's engine at every start would cost about a
//! second.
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
const FOLDERS: [&str; 3] = ["lib", "share", "browser"];
const MAX_FOLDER_FILES: usize = 8192;
const MAX_FOLDER_BYTES: u64 = 4 * 1024 * 1024 * 1024;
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    folders: BTreeMap<String, FolderFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installer_sha256: Option<String>,
}

/// One file of the folders beside the daemon.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct FolderFile {
    size: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    executable: bool,
}

#[derive(Serialize)]
pub(super) struct InstallFile {
    size: u64,
    pub(super) sha256: String,
    /// The installer keeps the execute bit of the browser's and the libraries' programs.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    executable: bool,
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

/// Whether a browser or library file is a program. Windows has no execute bit.
fn execute_bit(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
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
        executable: false,
    })
}

/// Every file of the folders beside the daemon. With `known` (the manifest's list) each file is
/// only opened and measured and keeps the listed hash; without, each is hashed. A link,
/// a file with more than one name or one not in `known` is refused.
fn folder_inventory(
    package: &Path,
    known: Option<&BTreeMap<String, FolderFile>>,
) -> Result<BTreeMap<String, FolderFile>> {
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    for top in FOLDERS {
        let root = package.join(top);
        if !directory_exists(&root)? {
            continue;
        }
        let mut folders = vec![root];
        while let Some(folder) = folders.pop() {
            for child in fs::read_dir(&folder)? {
                let child = child?;
                let path = child.path();
                if child.file_type()?.is_dir() {
                    folders.push(path);
                    continue;
                }
                ensure!(
                    files.len() < MAX_FOLDER_FILES,
                    "Invalid package folder inventory."
                );
                let name = asset_name(path.strip_prefix(package)?)?;
                let limit = MAX_FILE.min(MAX_FOLDER_BYTES - total);
                let file = match known {
                    Some(known) => {
                        let listed = known
                            .get(&name)
                            .with_context(|| format!("Unlisted package file: {name}"))?;
                        let metadata = open_file(&path, limit)?.metadata()?;
                        FolderFile {
                            size: metadata.len(),
                            sha256: listed.sha256.clone(),
                            executable: execute_bit(&metadata),
                        }
                    }
                    None => {
                        let hashed = digest(&path, limit)?;
                        FolderFile {
                            size: hashed.size,
                            sha256: hashed.sha256,
                            executable: execute_bit(&fs::symlink_metadata(&path)?),
                        }
                    }
                };
                total += file.size;
                files.insert(name, file);
            }
        }
    }
    Ok(files)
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

fn manifest(
    files: &BTreeMap<String, InstallFile>,
    folders: BTreeMap<String, FolderFile>,
) -> Manifest {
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
        folders,
    }
}

pub(super) fn write(package: &Path, executable: &Path) -> Result<()> {
    let manifest = manifest(
        &inventory(package, executable)?,
        folder_inventory(package, None)?,
    );
    let bytes = serde_json::to_vec_pretty(&manifest)?;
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
    let folders = folder_inventory(package, Some(&expected.folders))?;
    ensure!(
        expected == manifest(&files, folders.clone()),
        "Daemon, assets, helpers, libraries or browser do not match the bundle manifest."
    );
    files.extend(folders.into_iter().map(|(name, file)| {
        let file = InstallFile {
            size: file.size,
            sha256: file.sha256,
            executable: file.executable,
        };
        (name, file)
    }));
    files.insert(
        "bundle.json".into(),
        InstallFile {
            size: bytes.len() as u64,
            sha256: data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes)),
            executable: false,
        },
    );
    Ok(files)
}

pub(super) fn install_files(
    package: &Path,
    executable: &Path,
) -> Result<BTreeMap<String, InstallFile>> {
    let mut files = verify(package, executable)?;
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
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_browser_and_libraries_are_listed_file_by_file() {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("kanto-native-test-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(root.join("browser/engine")).unwrap();
        std::fs::create_dir_all(root.join("lib")).unwrap();
        let engine = root.join("browser/engine/agentfox");
        std::fs::write(&engine, b"engine").unwrap();
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("browser/engine/libxul.so"), b"xul").unwrap();
        std::fs::write(root.join("lib/libonnxruntime.so.1"), b"ort").unwrap();
        let listed = folder_inventory(&root, None).unwrap();
        assert_eq!(
            listed.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "browser/engine/agentfox",
                "browser/engine/libxul.so",
                "lib/libonnxruntime.so.1"
            ]
        );
        assert!(listed["browser/engine/agentfox"].executable);
        assert!(!listed["browser/engine/libxul.so"].executable);
        assert_eq!(
            listed["lib/libonnxruntime.so.1"].sha256,
            data_encoding::HEXLOWER.encode(&Sha256::digest(b"ort"))
        );
        // A start only measures: the same size passes, the installer checks the hash.
        assert_eq!(folder_inventory(&root, Some(&listed)).unwrap(), listed);
        std::fs::write(root.join("browser/engine/libxul.so"), b"XUL").unwrap();
        assert_eq!(folder_inventory(&root, Some(&listed)).unwrap(), listed);
        std::fs::write(root.join("browser/engine/libxul.so"), b"changed").unwrap();
        assert_ne!(folder_inventory(&root, Some(&listed)).unwrap(), listed);
        std::fs::write(root.join("browser/engine/libxul.so"), b"xul").unwrap();
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_ne!(folder_inventory(&root, Some(&listed)).unwrap(), listed);
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Links, second names and unlisted files are refused.
        let link = root.join("browser/engine/libxul.so.link");
        std::os::unix::fs::symlink("libxul.so", &link).unwrap();
        assert!(folder_inventory(&root, None).is_err());
        std::fs::remove_file(&link).unwrap();
        std::fs::hard_link(&engine, &link).unwrap();
        assert!(folder_inventory(&root, None).is_err());
        std::fs::remove_file(&link).unwrap();
        std::fs::write(root.join("browser/stray"), b"stray").unwrap();
        assert!(folder_inventory(&root, Some(&listed)).is_err());
        std::fs::remove_file(root.join("browser/stray")).unwrap();
        // A listed file that is gone no longer matches the manifest.
        std::fs::remove_file(root.join("lib/libonnxruntime.so.1")).unwrap();
        assert_ne!(folder_inventory(&root, Some(&listed)).unwrap(), listed);
        std::fs::remove_dir_all(root).unwrap();
    }
}
