use super::*;
use kanto_contracts::configuration::SearchModel;
use std::sync::Mutex;

fn args(value: Value) -> Arguments {
    serde_json::from_value(value).unwrap()
}
fn result(answer: &str) -> SearchResult {
    SearchResult {
        answer: answer.into(),
        sources: vec![ToolSource {
            title: "Example".into(),
            url: "https://example.com/".into(),
            excerpt: Some("A useful excerpt.".into()),
        }],
        notes: Vec::new(),
    }
}

#[test]
fn precedence_and_model_family_overrides() {
    let available = vec!["own".into(), "other".into()];
    let mut settings = SearchSettings::default();
    let query = args(json!({"query":"question"}));
    assert_eq!(
        resolve(&settings, &query, "claude-sonnet", Some("own"), &available),
        ["own"]
    );
    assert_eq!(
        resolve(&settings, &query, "model", Some("missing"), &available),
        ["own"]
    );
    settings.providers = vec!["other".into(), "own".into()];
    assert_eq!(
        resolve(&settings, &query, "model", Some("own"), &available),
        ["other"]
    );
    settings
        .model_overrides
        .insert("claude-*".into(), "claude".into());
    settings
        .model_overrides
        .insert("claude-sonnet".into(), "exact".into());
    assert_eq!(
        resolve(&settings, &query, "claude-opus", Some("own"), &available),
        ["claude"]
    );
    assert_eq!(
        resolve(&settings, &query, "claude-sonnet", Some("own"), &available),
        ["exact"]
    );
    settings.mode = SearchMode::Raw;
    assert_eq!(
        resolve(&settings, &query, "claude-sonnet", Some("own"), &available),
        ["exact", "other", "own"]
    );
    let explicit = args(json!({"query":"question","provider":"only"}));
    assert_eq!(
        resolve(
            &settings,
            &explicit,
            "claude-sonnet",
            Some("own"),
            &available
        ),
        ["only"]
    );
}

#[tokio::test]
async fn single_queries_one_backend() {
    let calls = Mutex::new(Vec::new());
    let output = search(
        SearchMode::Single,
        &["a".into(), "b".into()],
        "question",
        |provider| {
            calls.lock().unwrap().push(provider);
            async { Ok(result("Answer [1]")) }
        },
        |_| async { panic!("single must not combine") },
    )
    .await
    .unwrap()
    .output;
    assert_eq!(*calls.lock().unwrap(), ["a"]);
    assert!(output.contains("Answer [1]"));
    assert!(output.contains("[1] Example — https://example.com/"));
}

#[tokio::test]
async fn raw_groups_results_and_tolerates_failure() {
    let output = search(
        SearchMode::Raw,
        &["a".into(), "bad".into(), "b".into()],
        "question",
        |provider| async move {
            if provider == "bad" {
                return normalize(
                    "test",
                    crate::tools::presentation::failed("private upstream error"),
                    Vec::new(),
                );
            }
            Ok(result(&format!("Answer from {provider}")))
        },
        |_| async { panic!("raw must not combine") },
    )
    .await
    .unwrap()
    .output;
    assert!(output.contains("## a"));
    assert!(output.contains("## b"));
    assert!(output.contains("bad: search failed"));
    assert!(!output.contains("private upstream"));
    assert!(output.contains("[2] Example"));
    assert!(output.chars().count() <= 6000);
    assert!(search(
        SearchMode::Raw,
        &["bad".into()],
        "question",
        |_| async { Err(SearchFailure::Failed) },
        |_| async { Ok(String::new()) }
    )
    .await
    .is_err());
}

#[tokio::test]
async fn combined_builds_one_utility_request_from_results() {
    let request: AdmittedRunRequest = serde_json::from_value(json!({"chat_id":1,"prompt":"test","preferred_provider_id":"chat","preferred_model_id":"current","preferred_account_id":"account"})).unwrap();
    let settings = SearchSettings::default();
    let query = format!("the query{}", " ".repeat(QUERY_LIMIT - "the query".len()));
    let combined = search(
        SearchMode::Combined,
        &["a".into(), "b".into(), "long".into(), "slow".into()],
        &query,
        |provider| async move {
            match provider.as_str() {
                "slow" => Err(SearchFailure::Unknown),
                "long" => {
                    let mut long = result("");
                    long.sources[0].title = "Uncited title".into();
                    long.sources[0].excerpt = Some("Uncited evidence".into());
                    long.sources[0].url.push_str(&"a".repeat(1000));
                    Ok(long)
                }
                _ => Ok(result(&format!("Evidence from {provider}"))),
            }
        },
        |prompt| async {
            let utility = utility_request(&request, &settings, prompt).unwrap();
            assert_eq!(utility.provider_id, "chat");
            assert_eq!(utility.model_id, "current");
            assert_eq!(utility.account_id.as_deref(), Some("account"));
            assert!(utility.tools.is_empty());
            let text = &utility.messages[0].content;
            assert!(text.contains("the query"));
            assert!(text.contains("Evidence from a"));
            assert!(text.contains("Evidence from b"));
            assert!(text.contains("[2] Example"));
            assert!(text.contains("A useful excerpt."));
            assert!(text.contains("provided results only"));
            assert!(text.contains("Uncited title"));
            assert!(text.contains("Uncited evidence"));
            assert!(!text.contains("[3]"));
            Ok("Short answer [1][2]".into())
        },
    )
    .await
    .unwrap();
    assert_eq!(
        crate::tools::presentation::outcome(&combined),
        kanto_contracts::runs::ToolOutcome::Unknown
    );
    let output = combined.output;
    assert!(output.starts_with("Short answer [1][2]"));
    assert!(output.contains("slow: outcome unknown"));
    assert!(!output.contains("[3]"));
    assert!(output.contains("Sources:"));
    assert!(output.contains("[2] Example"));
    assert!(output.contains("A useful excerpt."));
    let settings = SearchSettings {
        combine_model: Some(SearchModel {
            provider_id: "different".into(),
            model_id: "small".into(),
        }),
        ..Default::default()
    };
    let utility = utility_request(&request, &settings, "evidence".into()).unwrap();
    assert_eq!(utility.provider_id, "different");
    assert_eq!(utility.model_id, "small");
    assert!(utility.account_id.is_none());
}

#[test]
fn unsupported_filters_produce_notes_and_codex_uses_days() {
    let query = args(json!({"query":"question","domains":["example.com"],"recency":"week"}));
    let claude = crate::providers::adapters::find_adapter("claude", "direct")
        .unwrap()
        .exported_tools()
        .into_iter()
        .find(|t| t.definition.name == "anthropic__web_search")
        .unwrap();
    let (mapped, notes) = backend_arguments(&query, &claude.definition);
    assert_eq!(mapped["allowed_domains"], json!(["example.com"]));
    assert_eq!(notes.len(), 1);
    let output = normalize(
        &claude.definition.name,
        ProjectToolResult {
            ok: true,
            output: "Answer".into(),
            sources: None,
            project_details: None,
        },
        notes,
    )
    .unwrap();
    assert!(render(&output, 6000, &mut Vec::new()).contains("cannot apply the time filter"));
    let codex = crate::providers::adapters::find_adapter("openai", "codex_signin")
        .unwrap()
        .exported_tools()
        .into_iter()
        .find(|t| t.definition.name == "openai__web_search")
        .unwrap();
    let (mapped, notes) = backend_arguments(&query, &codex.definition);
    assert_eq!(mapped["recency"], 7);
    assert!(notes.is_empty());
    let xai = crate::providers::adapters::find_adapter("xai", "subscription")
        .unwrap()
        .exported_tools()
        .into_iter()
        .find(|t| t.definition.name == "xai__web_search")
        .unwrap();
    let query = args(
        json!({"query":"question","domains":["a.com","b.com","c.com","d.com","e.com","f.com"]}),
    );
    let (mapped, notes) = backend_arguments(&query, &xai.definition);
    assert_eq!(mapped["allowed_domains"].as_array().unwrap().len(), 5);
    assert!(notes[0].contains("first 5 domains"));

    let mut unsupported = xai.definition;
    unsupported.name = "zai__web_search".into();
    unsupported.parameters = json!({
        "properties": {"search_domain_filter": {"type": "string", "maxItems": 0}}
    });
    let (mapped, notes) = backend_arguments(&query, &unsupported);
    assert!(mapped.get("search_domain_filter").is_none());
    assert!(notes[0].contains("cannot apply the domain filter"));
}

#[test]
fn unicode_queries_and_output_are_bounded() {
    assert!(decode_arguments(&json!({"query":"字".repeat(QUERY_LIMIT)})).is_ok());
    assert!(decode_arguments(&json!({"query":"字".repeat(QUERY_LIMIT + 1)})).is_err());
    let mut large = result(&"字".repeat(10000));
    large.sources = vec![large.sources[0].clone(); 20];
    assert!(render(&large, 6000, &mut Vec::new()).chars().count() <= 6000);
}
