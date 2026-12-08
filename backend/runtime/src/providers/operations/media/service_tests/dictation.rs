use super::MediaProject;
use crate::configuration::media_settings::{self, Failure};
use crate::providers::operations::media::dictation::dictate;
use crate::storage::db::queries::projects::chat_workspace;
use kanto_contracts::media_settings::{Dictation, SaveMediaSettings};

fn clip(revision: i64, audio_base64: &str) -> Dictation {
    Dictation {
        operation_id: "media-dictation-1".into(),
        settings_revision: revision,
        content_type: "audio/wav".into(),
        audio_base64: audio_base64.into(),
        language: None,
    }
}

async fn saved_folder(project: &MediaProject) -> Option<String> {
    let mut tx = project.fixture.database.transaction().await.unwrap();
    let folder = chat_workspace::dictation_folder_in(&mut tx, "owner")
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    folder
}

/// Without the microphone choice nothing is stored, and the hidden folder is made once,
/// reused, never tied to a chat and never listed as a project.
#[tokio::test]
async fn dictation_needs_the_microphone_choice_and_keeps_one_hidden_folder() {
    let project = MediaProject::unaccepted().await;
    let database = &project.fixture.database;
    let principal = project.caller.principal();
    let saved = media_settings::load(database, principal).await.unwrap();
    let mut settings = saved.settings.clone();
    settings.privacy.allow_microphone = false;
    media_settings::save(
        &project.caller,
        SaveMediaSettings {
            expected_revision: saved.revision,
            settings,
        },
    )
    .await
    .unwrap();
    let revision = media_settings::load(database, principal)
        .await
        .unwrap()
        .revision;
    let refused = dictate(
        &project.resources,
        &project.caller,
        clip(revision, "UklGRg=="),
    )
    .await;
    assert!(
        matches!(refused, Err(Failure::Forbidden)),
        "no microphone choice"
    );
    assert_eq!(
        saved_folder(&project).await,
        None,
        "nothing is stored before consent"
    );
    let garbled = dictate(
        &project.resources,
        &project.caller,
        clip(revision, "not base64!"),
    )
    .await;
    assert!(matches!(garbled, Err(Failure::Invalid)));
    let stale = dictate(
        &project.resources,
        &project.caller,
        clip(revision - 1, "UklGRg=="),
    )
    .await;
    assert!(matches!(stale, Err(Failure::Conflict)));

    let data = &project.resources.data_dir;
    let first = crate::projects::scratch::dictation_folder(database, data, principal)
        .await
        .unwrap();
    let again = crate::projects::scratch::dictation_folder(database, data, principal)
        .await
        .unwrap();
    assert_eq!(first, again, "one folder per person");
    assert_eq!(saved_folder(&project).await, Some(first.clone()));
    let mut tx = database.transaction().await.unwrap();
    let unbound = chat_workspace::unbound_scratch_path(&mut tx, "owner", &first)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(unbound.is_some(), "a hidden scratch folder with no chat");
    let listed = crate::projects::Projects::new(database.clone())
        .list(principal)
        .await
        .unwrap();
    assert!(listed.iter().all(|project| project.id != first));
}
