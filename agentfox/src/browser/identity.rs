//! Shared owner-scoped persistent identity discovery; CLI and MCP use this registry.
use super::*;
use std::collections::BTreeMap;

const MAX_IDENTITIES: usize = 1024;

#[cfg(all(test, target_os = "linux"))]
mod tests;

pub(super) fn account_root(profile_root: &Path, owner: &str) -> PathBuf {
    if owner == LOCAL_SESSION_OWNER {
        // Preserve the existing CLI account location; no migration or copying.
        profile_root
            .parent()
            .unwrap_or(profile_root)
            .join("restore")
    } else {
        owner_root(profile_root, owner).join("accounts")
    }
}

pub(super) fn account_for_profile(root: &Path, owner: &str, profile: &Path) -> Option<String> {
    let root = crate::bidi::secure_profile_path(&account_root(root, owner)).ok()?;
    let relative = profile.strip_prefix(root).ok()?;
    (relative.components().count() == 1).then(|| relative.to_string_lossy().into_owned())
}

fn private_metadata(path: &Path) -> Option<fs::Metadata> {
    crate::bidi::secure_profile_path(path).ok()?;
    let metadata = fs::symlink_metadata(path).ok()?;
    let private = crate::sys::owned_by_me(path, &metadata).ok()?
        && crate::sys::mode(&metadata).is_none_or(|mode| mode & 0o077 == 0);
    private.then_some(metadata)
}

fn entry(kind: &str, name: &str, path: &Path, metadata: &fs::Metadata) -> Value {
    json!({
        "kind": kind, "name": name, "profile": path,
        "account": if kind == "account" { Some(name) } else { None },
        "active": false, "status": "inactive", "sessions": [],
        "network_options": (kind == "account").then(|| crate::net::Config::load(path).ok().flatten()).flatten().map(|config| config.redacted()),
        "lastUsed": metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_secs()),
    })
}

fn scan(entries: &mut BTreeMap<PathBuf, Value>, root: &Path, kind: &str, truncated: &mut bool) {
    if !private_metadata(root).is_some_and(|metadata| metadata.is_dir()) {
        return;
    }
    let Ok(children) = fs::read_dir(root) else {
        return;
    };
    for (index, child) in children.enumerate() {
        if index == MAX_IDENTITIES {
            *truncated = true;
            break;
        }
        let Ok(child) = child else { continue };
        let path = child.path();
        let Some(metadata) = private_metadata(&path).filter(|metadata| metadata.is_dir()) else {
            continue;
        };
        let name = child.file_name().to_string_lossy().into_owned();
        if kind == "session" && matches!(name.as_str(), "users" | "artifacts") {
            continue;
        }
        let valid = if kind == "account" {
            crate::capabilities::validate_account_name(&name)
        } else {
            crate::capabilities::validate_session_id(&name)
        };
        if valid.is_err() {
            continue;
        }
        entries.insert(path.clone(), entry(kind, &name, &path, &metadata));
    }
}

impl BrowserSessionRegistry {
    pub(super) fn record_profile(&self, session: &BrowserSession) -> Result<(), String> {
        let directory = self
            .profile_root
            .parent()
            .unwrap_or(&self.profile_root)
            .join("identities");
        crate::bidi::secure_profile_path(&directory)?;
        prepare_private_directory(&directory)?;
        let key = Sha1::digest(session.profile.as_os_str().as_encoded_bytes());
        let target = directory.join(format!("{key:x}.json"));
        let temporary = directory.join(format!(".{}.tmp", uuid4()));
        let value = json!({
            "profile": session.profile,
            "lastUsed": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        });
        secure_output(&temporary, value.to_string().as_bytes())?;
        if let Err(error) = fs::rename(&temporary, target) {
            let _ = fs::remove_file(temporary);
            return Err(format!("record profile: {error}"));
        }
        Ok(())
    }

    pub(super) async fn identities_for(
        &self,
        owner: &str,
        filter: &str,
    ) -> Result<Value, DaemonError> {
        let root = crate::bidi::secure_profile_path(&self.profile_root).map_err(internal)?;
        let sessions_root = if owner == LOCAL_SESSION_OWNER {
            root.clone()
        } else {
            owner_root(&root, owner).join("sessions")
        };
        let accounts = account_root(&root, owner);
        let mut entries = BTreeMap::new();
        let mut truncated = false;
        scan(&mut entries, &sessions_root, "session", &mut truncated);
        scan(&mut entries, &accounts, "account", &mut truncated);
        // Explicit filesystem paths belong only to the trusted local tenant.
        if owner == LOCAL_SESSION_OWNER {
            let directory = root.parent().unwrap_or(&root).join("identities");
            if private_metadata(&directory).is_some_and(|metadata| metadata.is_dir()) {
                if let Ok(markers) = fs::read_dir(directory) {
                    for (index, marker) in markers.enumerate() {
                        if index == MAX_IDENTITIES {
                            truncated = true;
                            break;
                        }
                        let Ok(marker) = marker else { continue };
                        if !private_metadata(&marker.path())
                            .is_some_and(|m| m.is_file() && m.len() <= 64 * 1024)
                        {
                            continue;
                        }
                        let Ok(file) = crate::sys::open_no_follow(
                            fs::OpenOptions::new().read(true),
                            &marker.path(),
                        ) else {
                            continue;
                        };
                        let mut bytes = Vec::new();
                        if file.take(64 * 1024 + 1).read_to_end(&mut bytes).is_err()
                            || bytes.len() > 64 * 1024
                        {
                            continue;
                        }
                        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                            continue;
                        };
                        let Some(path) = value["profile"]
                            .as_str()
                            .filter(|path| Path::new(path).is_absolute())
                        else {
                            continue;
                        };
                        let path = PathBuf::from(path);
                        let Some(metadata) = private_metadata(&path).filter(|m| m.is_dir()) else {
                            continue;
                        };
                        let account = account_for_profile(&root, owner, &path);
                        let kind = if account.is_some() {
                            "account"
                        } else {
                            "profile"
                        };
                        let name = account.unwrap_or_else(|| {
                            path.file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy()
                                .into_owned()
                        });
                        let item = entries
                            .entry(path.clone())
                            .or_insert_with(|| entry(kind, &name, &path, &metadata));
                        if let Some(last_used) = value["lastUsed"].as_u64() {
                            item["lastUsed"] = json!(last_used);
                        }
                    }
                }
            }
        }
        let sessions = self.list_sessions_for(owner).await?;
        for session in sessions["sessions"].as_array().into_iter().flatten() {
            let Some(profile) = session["profile"].as_str() else {
                continue;
            };
            let path = PathBuf::from(profile);
            let item = entries.entry(path).or_insert_with(|| json!({
                "kind": if session["account"].is_string() { "account" } else { "profile" },
                "name": session["account"].as_str().unwrap_or(profile),
                "account": session["account"], "profile": profile, "sessions": [], "lastUsed": null,
            }));
            item["active"] = json!(true);
            item["status"] = json!("active");
            let options = &session["launch_options"];
            if let Some(options) = options.as_object() {
                item["network_options"] = Value::Object(
                    options
                        .iter()
                        .filter(|(key, _)| crate::net::OPTIONS.contains(&key.as_str()))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                );
            }
            item["sessions"]
                .as_array_mut()
                .expect("identity sessions")
                .push(session["id"].clone());
        }
        let identities = entries
            .into_values()
            .filter(|entry| match filter {
                "active" => entry["active"] == true,
                "inactive" => entry["active"] == false,
                _ => true,
            })
            .collect::<Vec<_>>();
        let active = identities
            .iter()
            .filter(|entry| entry["active"] == true)
            .count();
        Ok(
            json!({"success":true,"filter":filter,"counts":{"total":identities.len(),"active":active,"inactive":identities.len()-active},"identities":identities,"truncated":truncated}),
        )
    }
}
