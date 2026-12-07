use super::*;
use kanto_contracts::memory::{MemoryLifecycle, MemoryScope};

fn snapshot(mode: MemoryLayers) -> MemorySettingsSnapshot {
    MemorySettingsSnapshot {
        revision: 1,
        settings: MemorySettings {
            layers: mode,
            ..MemorySettings::default()
        },
    }
}
#[test]
fn saved_settings_do_not_consume_later_edits_or_composition() {
    let mut draft = SettingsDraft::new(snapshot(MemoryLayers::OFF));
    draft.value.layers = MemoryLayers::LEARNER;
    draft.edited();
    let request = draft.request().unwrap();
    draft.value.layers.file = false;
    draft.edited();
    draft.composing = true;
    draft.accept(MemorySettingsSnapshot {
        revision: 2,
        ..request
    });
    assert_eq!(draft.base.settings.layers, MemoryLayers::LEARNER);
    assert_eq!(draft.value.layers.file, false);
    assert!(draft.composing);
}
fn stored_memory() -> StoredMemory {
    StoredMemory {
        id: "record".into(),
        version: 3,
        scope: MemoryScope::Project,
        scope_id: 4,
        owner_id: String::new(),
        title: "Deploy".into(),
        folder: "work".into(),
        kind: MemoryKind::Lesson,
        when: Some("on release day".into()),
        content: "Run the checks".into(),
        pinned: false,
        lifecycle: MemoryLifecycle::Active,
        provenance: "explicit".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    }
}
#[test]
fn keeping_an_edit_on_a_newer_version_keeps_the_other_changes() {
    let mut editor = RecordEditor::new(stored_memory());
    editor.content = "My wording".into();
    let newer = StoredMemory {
        version: 4,
        folder: "work/release".into(),
        when: None,
        kind: MemoryKind::Decision,
        content: "Their wording".into(),
        ..stored_memory()
    };
    editor.rebase(&newer);
    assert_eq!(editor.base, newer);
    let request = editor.correction(4, "mutation".into()).unwrap();
    assert_eq!(request.expected_version, 4);
    assert_eq!(request.folder, "work/release");
    assert_eq!(request.when, None);
    assert_eq!(request.kind, MemoryKind::Decision);
    assert_eq!(request.content, "My wording");
}
#[test]
fn a_saved_correction_leaves_the_row_clean_when_the_store_normalized_it() {
    let mut editor = RecordEditor::new(stored_memory());
    editor.folder = "  Work/Deploy ".into();
    editor.when = "  at the end of the sprint ".into();
    assert!(editor.dirty());
    editor.base = StoredMemory {
        version: 4,
        folder: "work/deploy".into(),
        when: Some("at the end of the sprint".into()),
        ..stored_memory()
    };
    assert!(!editor.dirty());
    assert_eq!(editor.folder, "  Work/Deploy ");
}
#[test]
fn pagination_belongs_to_the_executed_search_not_the_search_input() {
    let records = RecordPages {
        query: "old query".into(),
        after: Some("record".into()),
        page: Some(MemoryPage {
            records: vec![stored_memory()],
            more: true,
        }),
        ..Default::default()
    };
    assert!(records.can_append("old query"));
    assert!(!records.can_append("new query"));
    assert_eq!(records.page.unwrap().records[0].id, "record");
}
#[test]
fn search_visibility_retains_higher_record_version_without_losing_keyed_editors() {
    let memory = StoredMemory {
        id: "record".into(),
        version: 3,
        scope: MemoryScope::Session,
        scope_id: 1,
        owner_id: String::new(),
        title: "原\r\n".into(),
        folder: "personal/health".into(),
        kind: MemoryKind::Decision,
        when: Some("when it rains".into()),
        content: "e\u{301}\r\n\r▎\n".into(),
        pinned: true,
        lifecycle: MemoryLifecycle::Active,
        provenance: "explicit".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    };
    let mut dom = VirtualDom::new_with_props(record_pages, (memory,));
    dom.rebuild_in_place();
}
fn record_pages((memory,): (StoredMemory,)) -> Element {
    use_hook(move || {
        let mut records = RecordPages::default();
        let owner = dioxus::core::current_scope_id();
        records.publish(
            MemoryPage {
                records: vec![memory.clone()],
                more: false,
            },
            false,
            owner,
        );
        let mut retained = records.retained[0].editor;
        retained.write().content = "exact newer\r\n\r▎\n".into();
        retained.write().edited();
        retained.write().composing = true;
        records.publish(
            MemoryPage {
                records: vec![],
                more: false,
            },
            false,
            owner,
        );
        assert_eq!(records.retained[0].observed, memory);
        let mut lower = memory.clone();
        lower.version = 2;
        lower.content = "older".into();
        records.publish(
            MemoryPage {
                records: vec![lower],
                more: false,
            },
            false,
            owner,
        );
        assert_eq!(records.retained[0].observed, memory);
        let mut higher = memory.clone();
        higher.version = 4;
        higher.content = "newer on the server".into();
        records.publish(
            MemoryPage {
                records: vec![higher.clone()],
                more: false,
            },
            false,
            owner,
        );
        assert_eq!(records.retained[0].observed, higher);
        assert_eq!(retained.peek().base, memory);
        assert!(records.retained[0].editor == retained);
        assert_eq!(
            retained.peek().content.as_bytes(),
            b"exact newer\r\n\r\xe2\x96\x8e\n"
        );
        assert!(retained.peek().composing);
        let mut other = memory.clone();
        other.id = "clean".into();
        other.version = 1;
        records.publish(
            MemoryPage {
                records: vec![other.clone()],
                more: false,
            },
            false,
            owner,
        );
        let clean = records.retained[1].editor;
        other.version = 2;
        other.title = "Renamed elsewhere".into();
        records.publish(
            MemoryPage {
                records: vec![other.clone()],
                more: false,
            },
            false,
            owner,
        );
        assert_eq!(clean.peek().base, other);
        assert_eq!(clean.peek().title, "Renamed elsewhere");
        assert!(!clean.peek().dirty());
    });
    rsx! {}
}
#[test]
fn a_match_says_whose_it_is_its_branch_and_its_age() {
    let memory = |scope, folder: &str, at: &str| StoredMemory {
        id: "record".into(),
        version: 7,
        scope,
        scope_id: 0,
        owner_id: "bot-1".into(),
        title: "Coffee".into(),
        folder: folder.into(),
        kind: MemoryKind::Preference,
        when: None,
        content: "Black, no sugar".into(),
        pinned: false,
        lifecycle: MemoryLifecycle::Active,
        provenance: "learned".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: at.into(),
    };
    let now = 1_000 + 3 * 86_400;
    assert_eq!(
        records::where_and_when(
            &memory(MemoryScope::User, "study/ethics", "1000"),
            None,
            now
        ),
        "About you › Study › Ethics · 3d"
    );
    assert_eq!(
        records::where_and_when(&memory(MemoryScope::Bot, "", "1000"), Some("Kanto"), 1_030),
        "Kanto · now"
    );
    assert_eq!(
        records::where_and_when(&memory(MemoryScope::Bot, "", "1000"), None, 1_000 + 7_200),
        "A removed bot · 2h"
    );
    assert_eq!(
        records::where_and_when(&memory(MemoryScope::Project, "", "not a time"), None, now),
        "This project"
    );
}
#[test]
fn correction_sends_normalized_folder_and_blank_when_as_none() {
    let mut editor = RecordEditor::new(StoredMemory {
        id: "record".into(),
        version: 2,
        scope: MemoryScope::Project,
        scope_id: 4,
        owner_id: String::new(),
        title: "Deploy".into(),
        folder: String::new(),
        kind: MemoryKind::Lesson,
        when: Some("old".into()),
        content: "Run the checks".into(),
        pinned: true,
        lifecycle: MemoryLifecycle::Active,
        provenance: "explicit".into(),
        sources: vec![],
        desired_embedding_space: None,
        updated_at: "now".into(),
    });
    editor.folder = "  Work/Deploy ".into();
    editor.when = "  ".into();
    assert!(editor.problem().is_none());
    let request = editor.correction(4, "mutation".into()).unwrap();
    assert_eq!(request.folder, "work/deploy");
    assert_eq!(request.when, None);
    assert!(request.pinned);
    assert_eq!(request.expected_version, 2);
    editor.folder = "no spaces/allowed".into();
    assert!(editor.problem().is_some());
}

#[test]
fn provider_selection_requires_separate_explicit_consent_and_preserves_exact_request() {
    let mut draft = SettingsDraft::new(snapshot(MemoryLayers::LEARNER));
    draft.value.embedding_descriptor = Some("provider-owned-space".into());
    draft.edited();
    assert!(draft.request().is_none());
    let binding = kanto_contracts::memory::ProviderEmbeddingConsent {
        provider_id: "openai".into(),
        account_id: "my-account".into(),
        model_id: "text-embedding-3-small".into(),
        protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
        dimensions: 1536,
        consented_revision: draft.base.revision + 1,
    };
    draft.value.provider_embedding = Some(binding.clone());
    draft.edited();
    assert_eq!(
        draft.request().unwrap().settings.provider_embedding,
        Some(binding)
    );
}
#[test]
fn download_progress_reads_as_a_share_once_the_size_is_known() {
    use kanto_contracts::memory::EmbeddingDownloadProgress;
    assert_eq!(page::download_meta(None), "Downloading");
    let unsized_file = EmbeddingDownloadProgress {
        files_completed: 0,
        files_total: 2,
        bytes_received: 10,
        bytes_total: None,
    };
    assert_eq!(page::download_meta(Some(&unsized_file)), "Downloading");
    let half_of_second = EmbeddingDownloadProgress {
        files_completed: 1,
        files_total: 2,
        bytes_received: 50,
        bytes_total: Some(100),
    };
    assert_eq!(
        page::download_meta(Some(&half_of_second)),
        "Downloading 75%"
    );
    let overrun = EmbeddingDownloadProgress {
        files_completed: 3,
        files_total: 2,
        bytes_received: 500,
        bytes_total: Some(100),
    };
    assert_eq!(page::download_meta(Some(&overrun)), "Downloading 100%");
}
#[test]
fn a_rebuild_shows_its_share_until_nothing_waits() {
    use kanto_contracts::memory::MemoryIndexState;
    let index = |pending, leased, committed| MemoryIndexState {
        unknown: 0,
        pending,
        leased,
        failed: 0,
        committed,
    };
    assert_eq!(page::embedded_share(&index(3, 1, 4)), Some(50));
    assert_eq!(page::embedded_share(&index(1, 0, 999)), Some(99));
    assert_eq!(page::embedded_share(&index(0, 0, 8)), None);
    assert_eq!(
        page::embed_ask(1),
        "1 memory. Embed them to search by meaning, or start over with nothing learned."
    );
    assert!(page::embed_ask(12).starts_with("12 memories."));
}
