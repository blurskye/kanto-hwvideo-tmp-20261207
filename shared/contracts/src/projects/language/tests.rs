use super::*;
use serde_json::json;
#[test]
fn public_open_cannot_supply_principal_or_process_authority() {
    let mut intent = json!({"scope":{"runtime_id":"r","project_directory_id":"p","client_epoch":"e","chat_id":null},"path":"main.rs","language":"rust","revision":9,"content":"é🙂"});
    assert!(serde_json::from_value::<OpenDocument>(intent.clone()).is_ok());
    intent["principal"] = json!("forged-admin");
    assert!(serde_json::from_value::<OpenDocument>(intent.clone()).is_err());
    intent.as_object_mut().unwrap().remove("principal");
    intent["scope"]["principal_id"] = json!("forged-admin");
    assert!(serde_json::from_value::<OpenDocument>(intent).is_err());
}
#[test]
fn definition_and_diagnostic_contracts_roundtrip_without_authority_or_wire_uris() {
    let document = DocumentVersion {
        scope: LanguageScope {
            runtime_id: "r".into(),
            project_directory_id: "p".into(),
            client_epoch: "e".into(),
            chat_id: Some(1),
        },
        document_id: "d".into(),
        revision: u64::MAX,
    };
    let definition = DefinitionLocation {
        document: document.clone(),
        path: "src/main.rs".into(),
        range: ByteRange { start: 2, end: 6 },
    };
    let diagnostic = LanguageDiagnostic {
        range: ByteRange { start: 2, end: 6 },
        severity: Some(1),
        message: "é🙂\nexact".into(),
        source: Some("fixture".into()),
        code: Some("42".into()),
    };
    for result in [
        LanguageResult::Definitions(vec![definition.clone()]),
        LanguageResult::Diagnostics {
            items: vec![diagnostic.clone()],
            incomplete: false,
        },
    ] {
        let reply = LanguageReply {
            document: document.clone(),
            request_id: "request".into(),
            result,
        };
        assert_eq!(
            serde_json::from_value::<LanguageReply>(serde_json::to_value(&reply).unwrap()).unwrap(),
            reply
        );
    }
    let mut value = serde_json::to_value(definition).unwrap();
    value["uri"] = json!("file:///unauthorized");
    assert!(serde_json::from_value::<DefinitionLocation>(value).is_err());
    let mut value = serde_json::to_value(diagnostic).unwrap();
    value["edit"] = json!({});
    assert!(serde_json::from_value::<LanguageDiagnostic>(value).is_err());
    let request = LanguageRequest {
        document,
        server_id: String::new(),
        request_id: "default".into(),
        operation: LanguageOperation::Diagnostics,
    };
    assert!(
        serde_json::from_value::<LanguageRequest>(serde_json::to_value(request).unwrap())
            .unwrap()
            .server_id
            .is_empty()
    );
}
#[test]
fn revisions_remain_exact_u64_and_byte_ranges_are_explicit() {
    let version = DocumentVersion {
        scope: LanguageScope {
            runtime_id: "r".into(),
            project_directory_id: "p".into(),
            client_epoch: "e".into(),
            chat_id: None,
        },
        document_id: "d".into(),
        revision: u64::MAX,
    };
    assert_eq!(
        serde_json::from_slice::<DocumentVersion>(&serde_json::to_vec(&version).unwrap()).unwrap(),
        version
    );
    assert!(serde_json::from_value::<ByteRange>(json!({"start":-1,"end":3})).is_err());
}
