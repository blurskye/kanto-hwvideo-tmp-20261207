//! Actual native descriptor executor boundaries for delegated file capabilities.
//! Uses disposable fixture files only; no commands, network or engines are involved.
#[cfg(unix)]
#[test]
fn granted_file_names_never_authorize_foreign_absolute_traversal_or_symlink_paths() {
    use crate::projects::Directory;
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!(
        "kanto-connector-files-{}",
        uuid::Uuid::new_v4().simple()
    ));
    struct Owned(std::path::PathBuf);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    std::fs::create_dir_all(root.join("allowed")).unwrap();
    let _owned = Owned(root.clone());
    std::fs::create_dir(root.join("denied")).unwrap();
    std::fs::write(root.join("allowed/text.txt"), "保持\r\n👩‍💻\n").unwrap();
    std::fs::write(
        root.join("denied/secret.txt"),
        "denied private project fixture",
    )
    .unwrap();
    symlink(root.join("denied"), root.join("allowed/escape")).unwrap();
    symlink(
        root.join("denied/secret.txt"),
        root.join("allowed/link.txt"),
    )
    .unwrap();
    let path = root.join("allowed");
    let path = path.to_str().unwrap();
    let (device, inode) = Directory::identity(path).unwrap();
    let directory = Directory::open(path, &device, &inode).unwrap();
    assert_eq!(
        directory.read("text.txt").unwrap().as_bytes(),
        "保持\r\n👩‍💻\n".as_bytes()
    );
    let absolute = root.join("denied/secret.txt");
    for path in [
        "../denied/secret.txt",
        "escape/secret.txt",
        "link.txt",
        absolute.to_str().unwrap(),
    ] {
        assert!(directory.read(path).is_err(), "{path}");
        assert!(directory.write(path, "never published").is_err(), "{path}");
    }
    assert_eq!(
        std::fs::read_to_string(root.join("denied/secret.txt")).unwrap(),
        "denied private project fixture"
    );
}

#[test]
fn saved_restrictions_cannot_deserialize_commands_network_or_secret_expansion() {
    use crate::integrations::communication::ConnectorRestrictions;
    let restrictions = serde_json::json!({
        "destination":{"source_id":"-100","conversation_id":"-100","thread_id":null,"direct":false},
        "sender_id":"42","project_directory_id":null,"inference":{"provider_id":"p","account_id":"a","model_id":"m"},
        "tools":[],"limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}
    });
    assert!(serde_json::from_value::<ConnectorRestrictions>(restrictions.clone()).is_ok());
    for name in [
        "command_run",
        "mcp_invoke",
        "extension_read",
        "read_secret",
        "read_attachment",
        "create_project",
        "subagent_start",
    ] {
        let mut expanded = restrictions.clone();
        expanded["tools"] = serde_json::json!([name]);
        assert!(
            serde_json::from_value::<ConnectorRestrictions>(expanded).is_err(),
            "{name}"
        );
    }
    for field in [
        "principal_id",
        "role",
        "secret_ids",
        "network_rules",
        "private_chat_ids",
        "instructions",
    ] {
        let mut expanded = restrictions.clone();
        expanded[field] = serde_json::json!(["forged"]);
        assert!(
            serde_json::from_value::<ConnectorRestrictions>(expanded).is_err(),
            "{field}"
        );
    }
    let mut workers = restrictions;
    workers["limits"]["parallel_workers"] = serde_json::json!(1);
    assert!(serde_json::from_value::<ConnectorRestrictions>(workers)
        .unwrap()
        .validate()
        .is_err());
}
