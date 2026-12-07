//! Model favorites are a device choice, like the desktop's appearance settings.
use kanto_client::native::private_file::{
    lock_private, read_private, was_published, write_private,
};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 256 * 1024;
const SAVE_ERROR: &str = "Couldn't save the favorite.";

pub(super) type Models = BTreeSet<String>;

#[derive(Debug)]
pub(super) struct Saved {
    pub models: Models,
    pub warning: Option<&'static str>,
}

fn file() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no desktop config directory"))?;
    Ok(base.join("kanto").join("desktop-favorite-models.json"))
}

pub(super) fn load() -> io::Result<Models> {
    load_from(&file()?)
}

fn load_from(path: &Path) -> io::Result<Models> {
    match read_private(path, MAX_BYTES)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::from),
        None => Ok(Models::new()),
    }
}

pub(super) fn toggle(key: &str) -> Result<Saved, &'static str> {
    toggle_at(file().ok(), key)
}

fn toggle_at(path: Option<PathBuf>, key: &str) -> Result<Saved, &'static str> {
    let path = path.ok_or(SAVE_ERROR)?;
    std::fs::create_dir_all(path.parent().ok_or(SAVE_ERROR)?).map_err(|_| SAVE_ERROR)?;
    let _lock = lock_private(&path.with_extension("lock")).map_err(|_| SAVE_ERROR)?;
    let mut models = load_from(&path).map_err(|_| SAVE_ERROR)?;
    if !models.remove(key) {
        models.insert(key.to_owned());
    }
    let bytes = serde_json::to_vec(&models).map_err(|_| SAVE_ERROR)?;
    if bytes.len() > MAX_BYTES {
        return Err(SAVE_ERROR);
    }
    let warning = match write_private(&path, &bytes) {
        Ok(()) => None,
        Err(error) if was_published(&error) => Some("The favorite changed but may not be saved."),
        Err(_) => return Err(SAVE_ERROR),
    };
    Ok(Saved { models, warning })
}

#[cfg(test)]
mod tests {
    #[test]
    fn save_failures_use_the_picker_action_message() {
        let blocked = std::env::current_exe().unwrap().join("favorites.json");
        for path in [None, Some(blocked)] {
            assert_eq!(
                super::toggle_at(path, "provider/model").unwrap_err(),
                "Couldn't save the favorite."
            );
        }
    }

    #[test]
    fn favorites_keep_exact_provider_and_pool_identity() {
        let dir = std::env::temp_dir().join(format!(
            "kanto-desktop-favorites-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("favorites.json");
        std::fs::write(&path, br#"["provider/model","provider/model"]"#).unwrap();
        for key in ["other/model", "Pools/pool/alias", "provider/model"] {
            super::toggle_at(Some(path.clone()), key).unwrap();
        }
        assert_eq!(
            super::load_from(&path).unwrap(),
            ["other/model".to_owned(), "Pools/pool/alias".to_owned()].into()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
