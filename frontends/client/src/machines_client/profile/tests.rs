use super::*;
use crate::connection::ClientError;
use kanto_contracts::machines::{MachineConnectionInfo, PairedDevice, PairingOffer};
use std::cell::{Cell, RefCell};

struct Files(PathBuf);
impl Files {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(random_id("kanto-local-identity"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(CLIENT_PROFILES_FILE), b"protected pairings").unwrap();
        Self(dir)
    }
    fn profile(&self) -> PathBuf {
        self.0.join("device-profile.json")
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        assert_eq!(
            std::fs::read(self.0.join(CLIENT_PROFILES_FILE)).unwrap(),
            b"protected pairings"
        );
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn photo() -> &'static str {
    // Real 8×8 PNG, also used by the attachment transfer fixtures.
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR4nGOQ2+f2Hx9mGBkKAADCiEH62MCDAAAAAElFTkSuQmCC"
}
fn jpeg() -> &'static str {
    // Complete 8x8 gray baseline JPEG; also decoded by platform owner tests.
    "data:image/jpeg;base64,/9j/2wBDAAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQH/wAALCAAIAAgBAREA/8QAJgABAAAAAAAAAAAAAAAAAAAAABABAAAAAAAAAAAAAAAAAAAAAP/aAAgBAQAAPwA//9k="
}
fn peers() -> Vec<String> {
    vec!["pc-a".into(), "pc-b".into()]
}
struct Machine {
    name: RefCell<String>,
    online: Cell<bool>,
    writes: Cell<usize>,
    on_read: RefCell<Option<Box<dyn FnOnce()>>>,
    on_write: RefCell<Option<Box<dyn FnOnce()>>>,
}
impl Machine {
    fn new(name: &str) -> Self {
        Self {
            name: RefCell::new(name.into()),
            online: Cell::new(true),
            writes: Cell::new(0),
            on_read: RefCell::new(None),
            on_write: RefCell::new(None),
        }
    }
}
impl MachinesConnection for Machine {
    async fn device_name(&self) -> Result<String, ClientError> {
        if !self.online.get() {
            return Err(ClientError::Offline);
        }
        let name = self.name.borrow().clone();
        if let Some(edit) = self.on_read.borrow_mut().take() {
            edit();
        }
        Ok(name)
    }
    async fn save_device_name(
        &self,
        expected: String,
        name: String,
    ) -> Result<String, ClientError> {
        if *self.name.borrow() != expected {
            return Err(ClientError::Rejected(409));
        }
        self.writes.set(self.writes.get() + 1);
        *self.name.borrow_mut() = name.clone();
        if let Some(edit) = self.on_write.borrow_mut().take() {
            edit();
        }
        Ok(name)
    }
    async fn machine_connection_info(&self) -> Result<MachineConnectionInfo, ClientError> {
        unreachable!()
    }
    async fn create_pairing_offer(&self) -> Result<PairingOffer, ClientError> {
        unreachable!()
    }
    async fn create_setup_pairing_code(
        &self,
    ) -> Result<kanto_contracts::machines::SetupPairingCode, ClientError> {
        unreachable!()
    }
    async fn redeem_setup_pairing_code(&self, _: &str) -> Result<PairingOffer, ClientError> {
        unreachable!()
    }
    async fn paired_devices(&self) -> Result<Vec<PairedDevice>, ClientError> {
        unreachable!()
    }
    async fn revoke_device(&self, _: String) -> Result<bool, ClientError> {
        unreachable!()
    }
}

fn save_at(path: &Path, name: String, pending: Vec<String>) -> anyhow::Result<DeviceProfile> {
    let current = read_metadata(path)?;
    edit_at(path, current.as_ref(), Some(name), None, pending)
}

#[test]
fn local_profile_is_atomic_bounded_and_preserves_pairing() {
    let files = Files::new();
    let path = files.profile();
    assert!(read(&path).unwrap().is_none());
    for name in [
        String::new(),
        " ".into(),
        "My\nphone".into(),
        "x".repeat(65),
    ] {
        assert!(save_at(&path, name.clone(), peers()).is_err());
        assert!(pairing_name(&path, name, false).is_err());
        assert!(!path.exists());
    }
    let profile = save_at(&path, "\n My phone\t ".into(), peers()).unwrap();
    assert_eq!(profile.name, "My phone");
    assert_eq!(read(&path).unwrap(), Some(profile.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let mut padded = profile.clone();
    padded.name = format!("\n{}My phone\t", " ".repeat(64));
    std::fs::write(&path, serde_json::to_vec(&padded).unwrap()).unwrap();
    assert_eq!(read(&path).unwrap(), Some(profile));
    std::fs::write(&path, vec![b' '; 65537]).unwrap();
    assert!(read(&path).is_err());
    assert!(save_at(&path, "Replacement".into(), peers()).is_err());
    assert!(adopt(&path, "Server".into(), peers()).is_err());
    assert!(pairing_name(&path, "Pairing".into(), true).is_err());
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 65537);
}

#[tokio::test]
async fn migration_is_once_only_and_never_overwrites_local_edits() {
    let files = Files::new();
    let path = files.profile();
    let migrated = adopt(&path, "Xioami".into(), peers()).unwrap();
    assert_eq!(migrated.name, "Xioami");
    assert_eq!(
        adopt(&path, "Another PC".into(), peers()).unwrap(),
        migrated
    );
    let edited = save_at(&path, "My phone".into(), peers()).unwrap();
    assert_eq!(
        adopt(&path, "Late migration".into(), peers()).unwrap(),
        edited
    );
    // No network or selected-machine context required on subsequent launches.
    assert_eq!(initialize_at(&path, &[]).await.unwrap(), Some(edited));
}

#[test]
fn every_new_pairing_uses_the_persisted_name_not_form_or_server_labels() {
    let files = Files::new();
    let path = files.profile();
    assert!(
        pairing_name(&path, "Generic".into(), true).is_err(),
        "must preserve old pairings' name through migration"
    );
    assert_eq!(
        pairing_name(&path, "\n My phone\t ".into(), false).unwrap(),
        "My phone"
    );
    assert_eq!(
        read(&path).unwrap().unwrap().name,
        "My phone",
        "durable before invitation sent"
    );
    for i in 0..100 {
        assert_eq!(
            pairing_name(&path, format!("Stale form {i}"), true).unwrap(),
            "My phone"
        );
    }
}

#[tokio::test]
async fn multiple_peers_offline_restart_retry_and_server_divergence() {
    let files = Files::new();
    let path = files.profile();
    let original = save_at(&path, "Phone owns this".into(), peers()).unwrap();
    let a = Machine::new("PC A opinion");
    let b = Machine::new("PC B opinion");
    b.online.set(false);
    synchronize(&path, &original, "pc-a", &a).await.unwrap();
    assert!(synchronize(&path, &original, "pc-b", &b).await.is_err());
    let restarted = read(&path).unwrap().unwrap();
    assert_eq!(restarted.name, "Phone owns this");
    assert_eq!(restarted.pending, vec!["pc-b"]);
    b.online.set(true);
    synchronize(&path, &restarted, "pc-b", &b).await.unwrap();
    assert!(read(&path).unwrap().unwrap().pending.is_empty());
    assert_eq!(*a.name.borrow(), restarted.name);
    assert_eq!(*b.name.borrow(), restarted.name);
    // A machine editing its copy cannot redefine the device's identity.
    *a.name.borrow_mut() = "PC changed its copy".into();
    synchronize(&path, &restarted, "pc-a", &a).await.unwrap();
    assert_eq!(*a.name.borrow(), restarted.name);
    assert_eq!(read(&path).unwrap().unwrap().name, restarted.name);
}

#[tokio::test]
async fn rename_during_network_read_does_not_push_an_obsolete_name() {
    let files = Files::new();
    let path = files.profile();
    let old = save_at(&path, "Old".into(), peers()).unwrap();
    let machine = Machine::new("Existing copy");
    let target = path.clone();
    *machine.on_read.borrow_mut() = Some(Box::new(move || {
        save_at(&target, "Newest".into(), peers()).unwrap();
    }));
    synchronize(&path, &old, "pc-a", &machine).await.unwrap();
    assert_eq!(machine.writes.get(), 0);
    assert_eq!(read(&path).unwrap().unwrap().name, "Newest");
    assert_eq!(read(&path).unwrap().unwrap().pending, peers());
}

#[tokio::test]
async fn late_acknowledgement_cannot_clear_newer_delivery_even_for_aba_names() {
    let files = Files::new();
    let path = files.profile();
    let old = save_at(&path, "A".into(), peers()).unwrap();
    let machine = Machine::new("Original copy");
    let target = path.clone();
    *machine.on_write.borrow_mut() = Some(Box::new(move || {
        save_at(&target, "B".into(), peers()).unwrap();
        save_at(&target, "A".into(), peers()).unwrap();
    }));
    synchronize(&path, &old, "pc-a", &machine).await.unwrap();
    let latest = read(&path).unwrap().unwrap();
    assert_ne!(latest.revision, old.revision);
    assert_eq!(latest.pending, peers());
    synchronize(&path, &latest, "pc-a", &machine).await.unwrap();
    assert_eq!(read(&path).unwrap().unwrap().pending, vec!["pc-b"]);
}

#[test]
fn existing_user_profile_keeps_its_name_and_pending_work() {
    let files = Files::new();
    let path = files.profile();
    write_private(
        &path,
        br#"{"name":"Existing user choice","pending":["offline"]}"#,
    )
    .unwrap();
    let old = read(&path).unwrap().unwrap();
    assert_eq!(old.name, "Existing user choice");
    assert_eq!(old.pending, vec!["offline"]);
    assert_eq!(old.avatar, None);
    assert_eq!(old.revision, "");
    assert_eq!(old.avatar_revision, "");
    assert_eq!(adopt(&path, "Server value".into(), peers()).unwrap(), old);
}

#[test]
fn direct_validation_requires_real_pixels_but_no_ui_decoder_registration() {
    assert!(validate_avatar(None).is_ok());
    assert!(validate_avatar(Some(photo())).is_ok());
    assert!(validate_avatar(Some(jpeg())).is_ok());
    assert!(validate_avatar(Some("data:image/png;base64,eA==")).is_err());
    assert!(validate_avatar(Some(&photo().replace("image/png", "image/jpeg"))).is_err());
    assert!(validate_avatar(Some(&jpeg().replace("image/jpeg", "image/png"))).is_err());
}

#[tokio::test]
async fn avatar_profiles_survive_pre_ui_restart_rename_pairing_and_name_acknowledgement() {
    // No decoder injection, UI, environment mutation, canonical path or network.
    for value in [photo(), jpeg()] {
        let files = Files::new();
        let path = files.profile();
        let original = save_at(&path, "Phone".into(), peers()).unwrap();
        let saved = edit_at(
            &path,
            Some(&original),
            None,
            Some(Some(value.into())),
            vec![],
        )
        .unwrap();
        assert_eq!(read(&path).unwrap(), Some(saved.clone()));
        assert_eq!(
            initialize_at(&path, &[]).await.unwrap(),
            Some(saved.clone())
        );
        assert_eq!(
            adopt(&path, "Remote opinion".into(), vec![]).unwrap(),
            saved
        );
        assert_eq!(
            pairing_name(&path, "Stale form".into(), true).unwrap(),
            "Phone"
        );
        mark_pending(&path, &saved, "pc-c").unwrap();
        mark_pending(&path, &saved, "pc-c").unwrap();
        let paired = read(&path).unwrap().unwrap();
        assert_eq!(paired.pending, vec!["pc-a", "pc-b", "pc-c"]);
        assert_eq!(paired.avatar, saved.avatar);
        assert_eq!(paired.avatar_revision, saved.avatar_revision);
        assert_eq!(paired.revision, saved.revision);
        let renamed = save_at(&path, "New phone name".into(), vec!["pc-d".into()]).unwrap();
        assert_eq!(renamed.avatar.as_deref(), Some(value));
        assert_eq!(renamed.avatar_revision, saved.avatar_revision);
        assert_eq!(renamed.pending, vec!["pc-a", "pc-b", "pc-c", "pc-d"]);
        let machine = Machine::new("Previous name");
        synchronize(&path, &renamed, "pc-c", &machine)
            .await
            .unwrap();
        let acknowledged = read(&path).unwrap().unwrap();
        assert_eq!(acknowledged.avatar, saved.avatar);
        assert_eq!(acknowledged.avatar_revision, saved.avatar_revision);
        assert_eq!(acknowledged.pending, vec!["pc-a", "pc-b", "pc-d"]);
        assert_eq!(
            pairing_name(&path, "Other stale form".into(), true).unwrap(),
            renamed.name
        );
    }
}

#[test]
fn avatar_round_trip_remove_and_disjoint_name_edits_preserve_latest_fields() {
    let files = Files::new();
    let path = files.profile();
    let initial = save_at(&path, "My phone".into(), peers()).unwrap();
    let image = edit_at(
        &path,
        Some(&initial),
        None,
        Some(Some(photo().into())),
        vec![],
    )
    .unwrap();
    assert_eq!(image.name, initial.name);
    assert_eq!(image.pending, initial.pending);
    assert_eq!(
        image.revision, initial.revision,
        "name acknowledgement remains eligible"
    );
    assert_ne!(image.avatar_revision, initial.avatar_revision);
    assert_eq!(read(&path).unwrap(), Some(image.clone()));
    let renamed = edit_at(
        &path,
        Some(&initial),
        Some("New name".into()),
        None,
        vec!["pc-c".into()],
    )
    .unwrap();
    assert_eq!(renamed.avatar.as_deref(), Some(photo()));
    assert_eq!(renamed.avatar_revision, image.avatar_revision);
    assert_ne!(renamed.revision, image.revision);
    assert_eq!(renamed.pending, vec!["pc-a", "pc-b", "pc-c"]);
    assert_eq!(
        pairing_name(&path, "Stale pairing".into(), true).unwrap(),
        "New name"
    );
    // An image-only removal opened before the rename merges with its new name.
    let removed = edit_at(&path, Some(&image), None, Some(None), vec![]).unwrap();
    assert_eq!(removed.name, renamed.name);
    assert_eq!(removed.revision, renamed.revision);
    assert_eq!(removed.pending, renamed.pending);
    assert!(removed.avatar.is_none());
    assert_ne!(removed.avatar_revision, image.avatar_revision);
    assert_eq!(read(&path).unwrap(), Some(removed.clone()));
    let before = std::fs::read(&path).unwrap();
    assert!(
        edit_at(
            &path,
            Some(&image),
            None,
            Some(Some(photo().into())),
            vec![]
        )
        .is_err(),
        "stale image edit cannot overwrite removal"
    );
    assert!(edit_at(
        &path,
        Some(&image),
        Some("Stale name".into()),
        None,
        peers()
    )
    .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // Existing name-only callers do not replace a saved image.
    let restored = edit_at(
        &path,
        Some(&removed),
        None,
        Some(Some(photo().into())),
        vec![],
    )
    .unwrap();
    let name_only = save_at(&path, "Name-only caller".into(), peers()).unwrap();
    assert_eq!(name_only.avatar, restored.avatar);
    assert_eq!(name_only.avatar_revision, restored.avatar_revision);
    assert_eq!(name_only.pending, restored.pending);
}

#[tokio::test]
async fn avatar_edit_during_name_reconciliation_keeps_pixels_and_acknowledges_only_the_name() {
    let files = Files::new();
    let path = files.profile();
    let sent = save_at(&path, "Local phone".into(), peers()).unwrap();
    let machine = Machine::new("Old machine copy");
    let target = path.clone();
    let expected = sent.clone();
    *machine.on_read.borrow_mut() = Some(Box::new(move || {
        edit_at(
            &target,
            Some(&expected),
            None,
            Some(Some(photo().into())),
            vec![],
        )
        .unwrap();
    }));
    synchronize(&path, &sent, "pc-a", &machine).await.unwrap();
    let saved = read(&path).unwrap().unwrap();
    assert_eq!(saved.avatar.as_deref(), Some(photo()));
    assert_eq!(saved.revision, sent.revision);
    assert_eq!(saved.pending, vec!["pc-b"]);
    assert_eq!(*machine.name.borrow(), sent.name);
    assert_eq!(machine.writes.get(), 1);
}

#[tokio::test]
async fn avatar_and_new_pairing_during_name_ack_merge_with_a_newer_rename() {
    let files = Files::new();
    let path = files.profile();
    let sent = save_at(&path, "Original phone".into(), peers()).unwrap();
    let machine = Machine::new("Old machine copy");
    let target = path.clone();
    let expected = sent.clone();
    *machine.on_write.borrow_mut() = Some(Box::new(move || {
        edit_at(
            &target,
            Some(&expected),
            None,
            Some(Some(photo().into())),
            vec![],
        )
        .unwrap();
        let current = read_metadata(&target).unwrap().unwrap();
        mark_pending(&target, &current, "newly-paired").unwrap();
        save_at(&target, "Newest phone".into(), vec!["pc-d".into()]).unwrap();
    }));
    synchronize(&path, &sent, "pc-a", &machine).await.unwrap();
    let latest = read(&path).unwrap().unwrap();
    assert_eq!(latest.name, "Newest phone");
    assert_eq!(latest.avatar.as_deref(), Some(photo()));
    assert_ne!(latest.revision, sent.revision);
    assert_ne!(latest.avatar_revision, sent.avatar_revision);
    assert_eq!(latest.pending, vec!["pc-a", "pc-b", "newly-paired", "pc-d"]);
    synchronize(&path, &latest, "pc-a", &machine).await.unwrap();
    let acknowledged = read(&path).unwrap().unwrap();
    assert_eq!(acknowledged.pending, vec!["pc-b", "newly-paired", "pc-d"]);
    assert_eq!(acknowledged.avatar, latest.avatar);
    assert_eq!(acknowledged.avatar_revision, latest.avatar_revision);
    assert_eq!(acknowledged.name, latest.name);
}

/// Run `mutation` while another handle holds the profile lock, as a second
/// process in the middle of its own edit would, and let `other_process`
/// publish that edit before the lock is released. The mutation must wait for
/// the lock instead of building on a profile it read earlier.
fn mutate_beside_another_process<T: Send>(
    path: &Path,
    mutation: impl FnOnce() -> T + Send,
    other_process: impl FnOnce(),
) -> T {
    std::thread::scope(|scope| {
        let held = lock_private(&path.with_file_name("device-profile.lock")).unwrap();
        let (finished, done) = std::sync::mpsc::channel();
        let waiting = scope.spawn(move || {
            let result = mutation();
            finished.send(()).unwrap();
            result
        });
        assert!(
            done.recv_timeout(Duration::from_millis(200)).is_err(),
            "the change did not wait for the lock another process held"
        );
        other_process();
        drop(held);
        waiting.join().unwrap()
    })
}

/// The other process's own edit: save an image on the profile it read, or make
/// the profile when it found none.
fn save_image_elsewhere(path: &Path) {
    let mut profile = read(path)
        .unwrap()
        .unwrap_or_else(|| new_profile("Phone".into(), vec![]).unwrap());
    profile.avatar = Some(photo().into());
    profile.avatar_revision = random_id("avatar");
    write(path, &profile).unwrap();
}

#[test]
fn name_and_image_edits_from_two_processes_both_survive() {
    let files = Files::new();
    let path = files.profile();
    let opened = save_at(&path, "Phone".into(), peers()).unwrap();
    // Both processes opened the same profile. The name edit starts while the
    // other process is still saving an image, and neither may overwrite the other.
    let renamed = mutate_beside_another_process(
        &path,
        || edit_at(&path, Some(&opened), Some("New name".into()), None, vec![]).unwrap(),
        || save_image_elsewhere(&path),
    );
    assert_eq!(renamed.name, "New name");
    assert_eq!(renamed.avatar.as_deref(), Some(photo()));
    assert_eq!(read(&path).unwrap(), Some(renamed));
}

#[test]
fn background_name_updates_retry_after_other_processes_release_the_lock() {
    let files = Files::new();
    let path = files.profile();
    let sent = save_at(&path, "Phone".into(), peers()).unwrap();
    let held = lock(&path).unwrap();
    assert!(mark_pending(&path, &sent, "pc-c").is_err());
    assert!(acknowledge(&path, &sent, "pc-a").is_err());
    save_image_elsewhere(&path);
    drop(held);

    mark_pending(&path, &sent, "pc-c").unwrap();
    acknowledge(&path, &sent, "pc-a").unwrap();
    let saved = read(&path).unwrap().unwrap();
    assert_eq!(saved.pending, vec!["pc-b", "pc-c"]);
    assert_eq!(saved.avatar.as_deref(), Some(photo()));
}

#[test]
fn first_profile_made_by_another_process_is_never_replaced() {
    // Nothing existed when this process looked: the other process's profile wins.
    let files = Files::new();
    let path = files.profile();
    let held = lock(&path).unwrap();
    assert!(adopt(&path, "Server".into(), peers()).is_err());
    save_image_elsewhere(&path);
    drop(held);
    let adopted = adopt(&path, "Server".into(), peers()).unwrap();
    assert_eq!(adopted.name, "Phone");
    assert_eq!(adopted.avatar.as_deref(), Some(photo()));
    assert_eq!(read(&path).unwrap(), Some(adopted));

    let files = Files::new();
    let path = files.profile();
    let name = mutate_beside_another_process(
        &path,
        || pairing_name(&path, "Stale form".into(), false).unwrap(),
        || save_image_elsewhere(&path),
    );
    assert_eq!(name, "Phone");
    assert_eq!(read(&path).unwrap().unwrap().name, "Phone");
}

fn truncated_raster(value: &str) -> String {
    use base64::Engine as _;
    let (prefix, encoded) = value.split_once(',').unwrap();
    let mut bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    bytes.truncate(16);
    format!(
        "{prefix},{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

#[test]
fn invalid_persisted_or_submitted_images_never_replace_or_truncate_the_profile() {
    let files = Files::new();
    let path = files.profile();
    let original = save_at(&path, "Local name".into(), peers()).unwrap();
    let before = std::fs::read(&path).unwrap();
    for invalid in [
        "https://remote.invalid/avatar.png".to_owned(),
        "/private/photo.png".into(),
        "<svg/>".into(),
        "data:image/svg+xml;base64,PHN2Zy8+".into(),
        "data:image/png;base64,!!!".into(),
        "data:image/png;base64,eA==".into(),
        photo().replace("image/png", "image/jpeg"),
        jpeg().replace("image/jpeg", "image/png"),
        truncated_raster(photo()),
        truncated_raster(jpeg()),
        format!(
            "data:image/png;base64,{}",
            "A".repeat(kanto_contracts::avatars::MAX_BYTES)
        ),
    ] {
        assert!(edit_at(
            &path,
            Some(&original),
            None,
            Some(Some(invalid.clone())),
            vec![]
        )
        .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let mut corrupt = original.clone();
        corrupt.avatar = Some(invalid);
        let corrupt_bytes = serde_json::to_vec(&corrupt).unwrap();
        std::fs::write(&path, &corrupt_bytes).unwrap();
        assert!(read(&path).is_err());
        if corrupt_bytes.len() <= 65536 {
            assert_eq!(
                read_name(&path).unwrap().as_deref(),
                Some("Local name"),
                "invalid pixels may not replace the saved display-name fallback"
            );
        }
        assert_eq!(std::fs::read(&path).unwrap(), corrupt_bytes);
        if corrupt_bytes.len() <= 65536 {
            assert_eq!(
                pairing_name(&path, "Stale form".into(), true).unwrap(),
                "Local name"
            );
            let renamed = save_at(&path, "Replacement".into(), peers()).unwrap();
            assert_eq!(renamed.avatar, corrupt.avatar);
            assert!(read(&path).is_err());
        } else {
            assert!(save_at(&path, "Replacement".into(), peers()).is_err());
        }
        std::fs::write(&path, &before).unwrap();
    }
}

#[test]
fn rejected_saved_avatar_can_be_replaced_or_removed_without_losing_metadata() {
    for replacement in [None, Some(photo().to_owned())] {
        let files = Files::new();
        let path = files.profile();
        let mut original = save_at(&path, "Local name".into(), peers()).unwrap();
        original.avatar = Some("data:image/png;base64,eA==".into());
        std::fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
        assert!(read(&path).is_err());
        let snapshot = read_metadata(&path).unwrap().unwrap();
        assert!(snapshot.display_avatar().is_none());
        let repaired = edit_at(
            &path,
            Some(&snapshot),
            None,
            Some(replacement.clone()),
            vec![],
        )
        .unwrap();
        assert_eq!(repaired.name, original.name);
        assert_eq!(repaired.pending, original.pending);
        assert_eq!(repaired.revision, original.revision);
        assert_eq!(repaired.avatar, replacement);
        assert_eq!(read(&path).unwrap(), Some(repaired));
        assert!(edit_at(&path, Some(&snapshot), None, Some(None), vec![]).is_err());
    }
}

#[test]
fn total_profile_limit_rejects_image_without_dropping_pending_peers() {
    let files = Files::new();
    let path = files.profile();
    let original = save_at(&path, "Local name".into(), vec!["p".repeat(65400)]).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(before.len() <= 65536);
    assert!(edit_at(
        &path,
        Some(&original),
        None,
        Some(Some(photo().into())),
        vec![]
    )
    .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(read(&path).unwrap(), Some(original));
}

#[test]
fn failed_atomic_publish_cleans_the_private_temp_and_preserves_existing_target() {
    let files = Files::new();
    let path = files.profile();
    // Rename-over-directory deterministically fails even for privileged tests.
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("kept"), b"existing device data").unwrap();
    let profile = new_profile("Phone".into(), peers()).unwrap();
    assert!(write(&path, &profile).is_err());
    assert_eq!(
        std::fs::read(path.join("kept")).unwrap(),
        b"existing device data"
    );
    let entries: Vec<_> = std::fs::read_dir(&files.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        entries.len(),
        2,
        "failed publication must remove its temp file"
    );
}

#[cfg(unix)]
#[test]
fn avatar_atomic_replacement_retains_private_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let files = Files::new();
    let path = files.profile();
    let original = save_at(&path, "Phone".into(), peers()).unwrap();
    // Private files may be read-only. Replacement still publishes a new 0600 inode.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    edit_at(
        &path,
        Some(&original),
        None,
        Some(Some(photo().into())),
        vec![],
    )
    .unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
