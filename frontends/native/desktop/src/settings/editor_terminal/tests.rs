use super::*;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn cancelling_a_new_language_restores_the_saved_commands(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    cx.update(|cx| cx.set_global(crate::net::Runtime(runtime.handle().clone())));
    let page = cx.new(|cx| {
        EditorTerminalPage::new(
            Session {
                machine: None,
                connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
                    .unwrap()
                    .into(),
                runtime_id: "test".into(),
            },
            cx,
        )
    });
    page.update(cx, |page, cx| {
        let command = EditorCommand {
            executable: "code".into(),
            arguments: vec!["--wait".into(), "path with spaces".into()],
        };
        let mut saved = Configuration {
            revision: 1,
            ..Default::default()
        };
        saved.preferences.editor.external_editor = Some(command.clone());
        page.show_saved(saved, cx);
        page.add_language(cx);
        assert!(matches!(page.dialog, Some(EditorDialog::Language(Some(_)))));
        assert_eq!(page.languages.len(), 1);
        assert_eq!(
            read_command(&page.external_editor, cx),
            Some(command.clone())
        );
        page.dialog = None;
        page.discard(cx);
        assert!(page.languages.is_empty());
        assert_eq!(read_command(&page.external_editor, cx), Some(command));
        assert!(page.matches_saved(page.saved.as_ref().unwrap(), cx));
    });
}

#[gpui::test]
fn an_empty_program_restores_the_system_default(cx: &mut TestAppContext) {
    let page = cx.new(|cx| {
        EditorTerminalPage::new(
            Session {
                machine: None,
                connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
                    .unwrap()
                    .into(),
                runtime_id: "test".into(),
            },
            cx,
        )
    });
    page.update(cx, |page, cx| {
        set_command(
            &page.shell,
            Some(&EditorCommand {
                executable: "/bin/zsh".into(),
                arguments: vec!["-l".into()],
            }),
            cx,
        );
        assert_eq!(read_command(&page.shell, cx).unwrap().arguments, vec!["-l"]);
        page.shell
            .executable
            .update(cx, |input, cx| input.set_text("  ", cx));
        assert_eq!(read_command(&page.shell, cx), None);
    });
}

#[gpui::test]
fn server_read_failure_keeps_the_registered_options_quiet(cx: &mut TestAppContext) {
    let page = cx.new(|cx| EditorTerminalPage::new(crate::settings::tests::session(), cx));
    page.update(cx, |page, _| {
        let servers = vec![TrustedServerView {
            id: "rust".into(),
            language_id: "rust".into(),
            command: "rust-analyzer".into(),
            file_extensions: vec!["rs".into()],
            configured_arguments: false,
            configured_environment: false,
        }];
        page.apply_servers(Some(servers.clone()), None);
        page.apply_servers(None, None);
        assert_eq!(page.servers, servers);
        assert!(page.message.is_none());
    });
}

#[gpui::test]
fn rejected_editor_save_and_trust_keep_draft_and_say_so_in_the_toast(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
    let page = cx.new(|cx| EditorTerminalPage::new(crate::settings::tests::session(), cx));
    page.update(cx, |page, cx| {
        let saved = Configuration::default();
        page.show_saved(saved.clone(), cx);
        page.add_language(cx);
        let row = &page.languages[0];
        row.server_id
            .clone()
            .update(cx, |input, cx| input.set_text("rust", cx));
        page.finish_registration(None, Err("private details".into()), cx);
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't set up the language server.")
        );
        assert!(page.message.is_none());
        page.finish_save(
            Err(ClientError::InvalidRequest),
            None,
            &saved,
            SaveKind::Form,
            true,
            cx,
        );
        assert_eq!(
            crate::toast::shown(cx).as_deref(),
            Some("Couldn't save the editor settings.")
        );
        assert_eq!(page.languages[0].server_id.read(cx).text(), "rust");
        assert!(matches!(page.dialog, Some(EditorDialog::Language(Some(_)))));
    });
}

#[gpui::test]
fn dirty_editor_keeps_its_original_revision(cx: &mut TestAppContext) {
    let page = cx.new(|cx| {
        EditorTerminalPage::new(
            Session {
                machine: None,
                connection: kanto_client::http::HttpConnection::new("http://localhost:9", "test")
                    .unwrap()
                    .into(),
                runtime_id: "test".into(),
            },
            cx,
        )
    });
    page.update(cx, |page, cx| {
        page.show_saved(
            Configuration {
                revision: 1,
                ..Default::default()
            },
            cx,
        );
        page.vim_mode = !page.vim_mode;
        let mut newer = page.saved.clone().unwrap();
        newer.revision = 2;
        newer.preferences.editor.code_tools = !newer.preferences.editor.code_tools;
        page.show(newer, cx);
        assert_eq!(page.saved.as_ref().unwrap().revision, 1);
        assert_ne!(
            page.vim_mode,
            page.saved.as_ref().unwrap().preferences.editor.vim_mode
        );
    });
}
