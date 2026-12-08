use super::*;
use kanto_contracts::{
    configuration::{Configuration, StoredAgent},
    conversations::sessions::DefaultRuntimeSelection,
};
#[test]
fn discarding_agent_edits_does_not_discard_composer_preferences_defaults_or_configuration_bytes() {
    fn root() -> Element {
        let app = use_signal(|| {
            let mut s = AppState::default();
            let profile = StoredAgent {
                tools: Some(vec!["file_read".into()]),
                id: "disabled".into(),
                name: "Original".into(),
                is_main_agent: false,
                is_subagent: false,
                description: " 原\r\n ".into(),
                icon: "agent".into(),
                provider: "missing-provider".into(),
                model: "missing/exact-model".into(),
                model_selection: None,
                default_thinking_variant: "Future-effort".into(),
                prompt: "日本語\r\n👩‍💻\n\n".into(),
                tail: Some(kanto_contracts::configuration::TailFile::default()),
            };
            let default = DefaultRuntimeSelection {
                model_selection: None,
                agent_id: "unavailable-agent".into(),
                provider_id: "unavailable-provider".into(),
                model_id: "exact/pin".into(),
                thinking_variant: kanto_contracts::providers::ThinkingVariant::High,
            };
            s.configuration = Some(Configuration {
                revision: 17,
                machine_name: Some("Unchanged machine".into()),
                preferences: s.preferences.clone(),
                agents: vec![profile.clone()],
                default_runtime: Some(default.clone()),
            });
            let mut draft = state::agent_from_store(profile);
            draft.prompt = "Draft only\r\n".into();
            s.agents.items = vec![draft];
            s.chat.input = "Mounted composer\r\n🙂\n\n".into();
            s.preferences.prompts.set_personal_text(
                kanto_contracts::configuration::SISYPHUS_AGENT_ID,
                "Unrelated unsaved instructions\r\n".into(),
            );
            s.empty_runtime = Some(default);
            s.runtime.provider = "composer-provider".into();
            s.runtime.selected_model = "composer-exact".into();
            s
        });
        use_hook(move || {
            let saved = app.peek().configuration.clone();
            saving::discard(app);
            let s = app.peek();
            assert_eq!(
                s.configuration, saved,
                "discard never rewrites the canonical snapshot"
            );
            assert_eq!(s.chat.input, "Mounted composer\r\n🙂\n\n");
            assert_eq!(
                s.preferences
                    .prompts
                    .personal_text(kanto_contracts::configuration::SISYPHUS_AGENT_ID),
                "Unrelated unsaved instructions\r\n"
            );
            assert_eq!(s.runtime.provider, "composer-provider");
            assert_eq!(s.runtime.selected_model, "composer-exact");
            assert_eq!(s.empty_runtime.as_ref().unwrap().model_id, "exact/pin");
            assert_eq!(s.agents.items[0].prompt, "日本語\r\n👩‍💻\n\n");
            assert_eq!(s.agents.items[0].tools, Some(vec!["file_read".into()]));
            assert!(!s.agents.items[0].is_main_agent && !s.agents.items[0].is_subagent);
            assert_eq!(
                s.configuration.as_ref().unwrap().agents[0].default_thinking_variant,
                "Future-effort"
            );
        });
        rsx! {}
    }
    VirtualDom::new(root).rebuild_in_place();
}
