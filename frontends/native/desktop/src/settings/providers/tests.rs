use super::*;

#[gpui::test]
fn providers_settings_empty_list_and_connection_dialog_render(cx: &mut gpui::TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        page.accounts = Some(Vec::new());
        page
    });
    page.update(cx, |page, window, cx| {
        let _ = page.render(window, cx);
        page.adding = Some(AddFlow::default());
        let _ = page.render(window, cx);
        page.close_dialog(cx);
        assert!(page.adding.is_none());
        let _ = page.render(window, cx);
    })
    .unwrap();
}

#[gpui::test]
fn the_dialog_walks_company_then_method_then_the_key_form(cx: &mut gpui::TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        page.accounts = Some(Vec::new());
        page.adding = Some(AddFlow::default());
        page
    });
    page.update(cx, |page, window, cx| {
        let _ = page.render(window, cx);
        page.pending_provider = Some("claude");
        assert!(matches!(
            page.adding.as_ref().unwrap().step(&page.confirmed),
            Step::Provider
        ));
        page.accept_provider(cx);
        // The first method is selected, but sign-in starts only from the footer.
        assert!(matches!(
            page.adding.as_ref().unwrap().step(&page.confirmed),
            Step::Ready(choice) if choice.provider.id == "claude" && choice.method.id == "claude_code"
        ));
        let _ = page.render(window, cx);
        page.add_pick(cx, |flow| flow.pick_method("api_key"));
        // An Official key method opens the key form with the method it was picked with.
        assert!(page.adding.is_some());
        let entry = page.key_entry.as_ref().expect("the key form opens");
        assert_eq!((entry.provider, entry.method.id), ("claude", "api_key"));
        let _ = page.render(window, cx);
        page.open_provider_picker(cx);
        assert!(page.key_entry.is_none());
        assert!(matches!(
            page.adding.as_ref().unwrap().step(&page.confirmed),
            Step::Provider
        ));
    })
    .unwrap();
}

#[gpui::test]
fn an_unofficial_method_waits_for_one_confirm(cx: &mut gpui::TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        page.accounts = Some(Vec::new());
        page.adding = Some(AddFlow::default());
        page
    });
    page.update(cx, |page, window, cx| {
        page.add_pick(cx, |flow| flow.pick_provider("claude"));
        page.add_pick(cx, |flow| flow.pick_method("direct"));
        // Nothing starts until the warning is accepted.
        assert!(page.key_entry.is_none() && page.sign_in.is_none());
        assert!(matches!(
            page.adding.as_ref().unwrap().step(&page.confirmed),
            Step::Confirm(..)
        ));
        let _ = page.render(window, cx);
    })
    .unwrap();
}

#[gpui::test]
fn a_company_with_one_method_shows_its_key_fields(cx: &mut gpui::TestAppContext) {
    let page = cx.add_window(|_, cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        page.adding = Some(AddFlow::default());
        page
    });
    page.update(cx, |page, _, cx| {
        page.pending_provider = Some("deepseek");
        page.accept_provider(cx);
        assert!(page.adding.is_some());
        assert_eq!(page.key_entry.as_ref().unwrap().provider, "deepseek");
    })
    .unwrap();
}

fn account(provider: &str, method: &str) -> ProviderAccountView {
    ProviderAccountView {
        region: String::new(),
        connection_message: None,
        method: method.into(),
        revision: Some(1),
        operation_id: None,
        claim_required: false,
        id: "account".into(),
        provider_id: provider.into(),
        label: "Work".into(),
        enabled: true,
        credential_present: true,
        signed_in_as: None,
        plan: None,
    }
}

#[gpui::test]
fn a_rejected_pause_says_so_in_the_toast_and_keeps_the_accounts(cx: &mut gpui::TestAppContext) {
    crate::settings::tests::runtime(cx);
    let first = account("claude", "api_key");
    let mut second = account("deepseek", "api_key");
    second.id = "another-account".into();
    cx.new(|cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        let accounts = vec![first.clone(), second.clone()];
        page.accounts = Some(accounts.clone());
        assert!(page.begin_account_action(&first));
        page.finish_account_action(false, SAVE_ERROR, cx);
        assert_eq!(crate::toast::shown(cx).as_deref(), Some(SAVE_ERROR));
        assert!(page.busy.is_none());
        assert_eq!(page.accounts, Some(accounts));
        page
    });
}

#[gpui::test]
fn rejected_key_keeps_the_account_and_form_inputs(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
    let page = cx.add_window(|_, cx| {
        let mut page = ProvidersPage::new(crate::settings::tests::session(), cx);
        page.accounts = Some(vec![account("claude", "api_key")]);
        page.adding = Some(AddFlow::default());
        page
    });
    page.update(cx, |page, _, cx| {
        page.add_pick(cx, |flow| flow.pick_provider("deepseek"));
        let entry = page.key_entry.as_ref().unwrap();
        let (key, label) = (entry.key.clone(), entry.label.clone());
        key.update(cx, |input, cx| input.set_text("secret-test", cx));
        label.update(cx, |input, cx| input.set_text("New work connection", cx));

        page.apply_key_connection(&key, KeyConnection::Failed, cx);

        assert_eq!(crate::toast::shown(cx).as_deref(), Some(KEY_FAILED));
        assert_eq!(
            page.accounts.as_deref(),
            Some([account("claude", "api_key")].as_slice())
        );
        assert_eq!(
            page.key_entry.as_ref().unwrap().label.read(cx).text(),
            "New work connection"
        );
        assert_eq!(
            page.key_entry.as_ref().unwrap().key.read(cx).text(),
            "secret-test"
        );
    })
    .unwrap();
}

fn waiting_sign_in() -> SignIn {
    SignIn {
        provider: "claude",
        attempt: "attempt".into(),
        account: None,
        name: None,
        phase: SignInPhase::Browser(
            OAuthVerificationUrl::decode(&oauth_view("browser_authorization_required", None))
                .unwrap(),
        ),
        submitting_redirect: false,
    }
}

fn oauth_view(status: &str, error: Option<String>) -> OAuthAttemptView {
    OAuthAttemptView {
        id: "attempt".into(),
        provider_id: "claude".into(),
        status: status.into(),
        verification_uri: (status == "browser_authorization_required")
            .then(|| "https://claude.ai/oauth/authorize".into()),
        user_code: None,
        account_id: None,
        error,
    }
}

#[gpui::test]
fn sign_in_read_failure_keeps_instructions_and_can_recover(cx: &mut gpui::TestAppContext) {
    let page = cx.add_window(|_, cx| ProvidersPage::new(crate::settings::tests::session(), cx));
    page.update(cx, |page, _, cx| {
        page.sign_in = Some(waiting_sign_in());

        assert!(!page.apply_sign_in(Err(ClientError::Offline), cx));
        let sign_in = page.sign_in.as_ref().unwrap();
        assert!(matches!(&sign_in.phase, SignInPhase::Browser(uri)
                if uri.as_str() == "https://claude.ai/oauth/authorize"));

        assert!(page.apply_sign_in(Ok(oauth_view("connected", None)), cx));
        assert!(page.sign_in.is_none());
    })
    .unwrap();
}

#[test]
fn naming_a_signed_in_account_only_edits_its_label() {
    let mut connected = account("claude", "claude_code");
    connected.enabled = false;
    let edit = account_name_edit(connected, "Team".into()).unwrap();
    assert_eq!(
        (
            edit.provider_id.as_str(),
            edit.id.as_str(),
            edit.label.as_str()
        ),
        ("claude", "account", "Team")
    );
    assert_eq!((edit.expected_revision, edit.enabled), (1, false));
    assert!(edit.method.is_empty() && edit.region.is_empty());
}

#[gpui::test]
fn a_sign_in_keeps_its_own_name_when_the_picker_opens_again(cx: &mut gpui::TestAppContext) {
    crate::settings::tests::runtime(cx);
    let page = cx.new(|cx| ProvidersPage::new(crate::settings::tests::session(), cx));
    page.update(cx, |page, cx| {
        page.open_provider_picker(cx);
        page.pending_provider = Some("claude");
        page.accept_provider(cx);
        let Step::Ready(choice) = page.adding.as_ref().unwrap().step(&page.confirmed) else {
            panic!("the sign-in method is selected");
        };
        page.add_name
            .update(cx, |input, cx| input.set_text("  Team  ", cx));
        page.start_new_sign_in(choice, cx);
        page.open_provider_picker(cx);
        assert_eq!(page.sign_in.as_ref().unwrap().name.as_deref(), Some("Team"));
        page.start_new_sign_in(choice, cx);
        assert_eq!(page.sign_in.as_ref().unwrap().name, None);
    });
}

#[gpui::test]
fn expired_sign_in_says_so_in_the_toast_and_keeps_the_address(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        crate::toast::install(cx);
    });
    let page = cx.add_window(|_, cx| ProvidersPage::new(crate::settings::tests::session(), cx));
    page.update(cx, |page, _, cx| {
        page.sign_in = Some(waiting_sign_in());
        page.redirect = Some(cx.new(|cx| {
            let mut input = TextInput::new(cx, "", false, false);
            input.set_text("test address", cx);
            input
        }));

        page.apply_sign_in(
            Ok(oauth_view(
                "expired",
                Some("private provider details".into()),
            )),
            cx,
        );

        let sign_in = page.sign_in.as_ref().unwrap();
        assert!(matches!(sign_in.phase, SignInPhase::Ended));
        assert_eq!(crate::toast::shown(cx).as_deref(), Some(SIGN_IN_ERROR));
        assert_eq!(
            page.redirect.as_ref().unwrap().read(cx).text(),
            "test address"
        );
    })
    .unwrap();
}

#[test]
fn reconnect_uses_the_accounts_stored_method_never_the_default() {
    let stored = reconnect_method(&account("claude", "agent_sdk")).unwrap();
    assert_eq!(stored.id, "agent_sdk");
    let unofficial = reconnect_method(&account("google", "gemini_signin")).unwrap();
    assert_eq!(unofficial.id, "gemini_signin");
    // A key method has nothing to sign in to, and an empty one is the company's default.
    assert!(reconnect_method(&account("claude", "api_key")).is_none());
    assert!(reconnect_method(&account("google", "api_key")).is_none());
    assert_eq!(
        reconnect_method(&account("claude", "")).unwrap().id,
        "claude_code"
    );
    assert!(reconnect_method(&account("unlisted", "")).is_none());
}
