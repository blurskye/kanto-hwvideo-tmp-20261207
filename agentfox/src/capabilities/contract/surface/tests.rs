use super::*;

#[test]
fn mcp_identity_and_session_lifecycle_share_the_native_contract() {
    for action in ["open", "list", "info", "close", "net-check"] {
        let mut args = json!({"op":"session","session":"task","action":action});
        if action == "open" {
            args["launch_options"] = json!({"account":"work"});
        }
        let call = normalize_mcp_call("browser.state", &args).unwrap();
        assert_eq!(call.command, Some("session"));
        assert_eq!(call.session, "task");
        assert_eq!(call.payload["action"], action);
        assert!(call.terminal.is_none());
        assert!(prepare_native_invocation("session", &call.payload).is_ok());
    }
    let legacy = normalize_mcp_call("browser.state", &json!({"op":"session"})).unwrap();
    assert_eq!(legacy.payload["action"], "list");
    for op in ["close", "tab-close"] {
        assert_eq!(
            normalize_mcp_call("browser.state", &json!({"op":op}))
                .unwrap()
                .command,
            Some("tab-close")
        );
    }
    let identity = normalize_mcp_call(
        "browser.state",
        &json!({"op":"identity","filter":"inactive"}),
    )
    .unwrap();
    assert_eq!(identity.command, Some("identity"));
    assert_eq!(identity.payload["filter"], "inactive");
    let run = normalize_mcp_call(
        "browser.run",
        &json!({"session":"task","steps":[
            {"op":"session","action":"open","launch_options":{"account":"work"}},
            {"op":"session","action":"info"},
            {"op":"session","action":"close"}
        ]}),
    )
    .unwrap();
    assert_eq!(run.run.len(), 3);
    assert!(run
        .run
        .iter()
        .all(|call| call.command == Some("session") && call.session == "task"));
    for action in ["list", "info", "close", "net-check"] {
        assert!(normalize_mcp_call(
            "browser.state",
            &json!({"op":"session","action":action,"launch_options":{"account":"work"}})
        )
        .is_err());
    }
}

#[test]
fn event_wait_and_tab_resources_have_strict_typed_payloads() {
    let events = normalize_mcp_call(
        "browser.state",
        &json!({"op":"events","action":"wait","kinds":["browser.notification"]}),
    )
    .unwrap();
    assert_eq!(events.command, Some("events"));
    assert_eq!(events.payload["wait_ms"], 10_000);
    assert_eq!(events.payload["limit"], 16);
    for args in [
        json!({"op":"events","wait_ms":10}),
        json!({"op":"events","limit":33}),
        json!({"op":"events","kinds":["unknown"]}),
        json!({"op":"tab-resource","action":"restore"}),
        json!({"op":"tab-resource","action":"status","target":0,"resource":"r"}),
        json!({"op":"tab-resource","action":"set-policy","frozen":"true"}),
    ] {
        assert!(
            normalize_mcp_call("browser.state", &args).is_err(),
            "{args}"
        );
    }
    let restore = normalize_mcp_call(
        "browser.state",
        &json!({"op":"tab-resource","action":"restore","resource":"r"}),
    )
    .unwrap();
    assert_eq!(restore.command, Some("tab-resource"));

    let binding = MCP_BINDINGS
        .iter()
        .find(|binding| binding.discriminator == "events")
        .unwrap();
    let schema = binding_schema(binding, true);
    for (args, valid, wait_ms) in [
        (json!({"op":"events"}), true, Value::Null),
        (json!({"op":"events","action":"wait"}), true, json!(10_000)),
        (
            json!({"op":"events","options":{"action":"wait","wait_ms":25}}),
            true,
            json!(25),
        ),
        (json!({"op":"events","wait_ms":25}), false, Value::Null),
        (
            json!({"op":"events","action":"read","options":{"action":"wait","wait_ms":25}}),
            false,
            Value::Null,
        ),
    ] {
        assert_eq!(schema_accepts(&schema, &args), valid, "schema: {args}");
        let result = normalize_mcp_call("browser.state", &args);
        assert_eq!(result.is_ok(), valid, "runtime: {args}: {result:?}");
        if let Ok(call) = result {
            assert_eq!(call.payload["wait_ms"], wait_ms, "{args}");
        }
    }

    let spec = native_command_spec("tab-resource").unwrap();
    let payload = action_fixture(spec, "restore");
    assert_eq!(payload, json!({"action":"restore","resource":"x"}));
    assert!(validate_native_payload(
        "tab-resource",
        &json!({"action":"restore","resource":"r","target":"tab"})
    )
    .is_err());
    let size = mcp_tools().to_string().len();
    assert!(
        size < 40_000,
        "MCP tools/list tool definitions are {size} bytes"
    );
}

#[test]
fn network_launch_options_use_the_shared_contract() {
    let proxy = json!({"proxy":"socks5h://u:p@proxy.example:1080","timezone":"UTC","locale":"en-GB","accept_languages":"en-GB,en","geo_consistency":"auto","persist_network":true,"account":"test"});
    let accepted = normalize_mcp_call(
        "browser.state",
        &json!({"op":"session","action":"open","launch_options":proxy}),
    )
    .unwrap();
    assert_eq!(accepted.payload["launch_options"], proxy);
    let stored = json!({"account":"test","use_account_network":true});
    assert_eq!(
        normalize_mcp_call(
            "browser.state",
            &json!({"op":"session","action":"open","launch_options":stored})
        )
        .unwrap()
        .payload["launch_options"],
        stored
    );
    assert!(prepare_native_invocation(
        "open",
        &json!({"launch_options":{"proxy":"direct","vpn":"wireguard:/a.conf"}})
    )
    .is_err());
}

use std::collections::HashSet;

#[test]
fn typed_registry_is_complete_and_exact() {
    assert_eq!(NATIVE_COMMAND_SPECS.len(), 61);
    assert_eq!(native_daemon_commands().len(), 61);
    assert_eq!(
        NATIVE_COMMAND_SPECS
            .iter()
            .map(|s| s.name)
            .collect::<Vec<_>>(),
        native_daemon_commands()
    );
    for spec in NATIVE_COMMAND_SPECS {
        let mut names = HashSet::new();
        for field in spec.fields {
            assert!(names.insert(field.name));
            assert!(!field.description.ends_with(" input"));
            assert!(field.description.len() > 3);
            assert!(!field.caveat.is_empty());
            assert!(!field.provenance.is_empty());
            assert!(matches!(
                field.required_when,
                RequiredWhen::Never
                    | RequiredWhen::Always
                    | RequiredWhen::Equals(_, _)
                    | RequiredWhen::In(_, _)
            ));
            let schema = field_manifest_schema(field);
            assert_eq!(
                schema.get("default").is_some(),
                field.default != DefaultValue::None
            );
            assert_eq!(
                schema["x-agentfox-hasDefault"],
                field.default != DefaultValue::None
            );
            assert_eq!(
                schema["x-agentfox-defaultState"],
                if field.default == DefaultValue::None {
                    "none"
                } else {
                    "value"
                }
            );
            assert!(schema.get("x-agentfox-requiredWhen").is_some());
        }
        for field in spec.fields {
            match field.required_when {
                RequiredWhen::Equals(discriminator, value) => {
                    let discriminator = spec
                        .fields
                        .iter()
                        .find(|candidate| candidate.name == discriminator)
                        .expect("requiredness discriminator field");
                    assert!(scalar_parts(&discriminator.schema)
                        .is_some_and(|(_, values, _)| values.contains(&value)));
                }
                RequiredWhen::In(discriminator, values) => {
                    let discriminator = spec
                        .fields
                        .iter()
                        .find(|candidate| candidate.name == discriminator)
                        .expect("requiredness discriminator field");
                    assert!(
                        scalar_parts(&discriminator.schema).is_some_and(|(_, variants, _)| values
                            .iter()
                            .all(|value| variants.contains(value)))
                    );
                }
                RequiredWhen::Never | RequiredWhen::Always => {}
            }
        }
        for rule in spec.rules {
            assert!(rule.when.iter().all(|condition| spec
                .fields
                .iter()
                .any(|field| field.name == condition.field)));
            assert!(rule
                .require
                .iter()
                .copied()
                .chain(rule.cardinality.fields().iter().copied())
                .chain(rule.field_schemas.iter().map(|constraint| constraint.field))
                .chain(rule.defaults.iter().map(|default| default.field))
                .chain(rule.forbid.iter().copied())
                .all(|name| spec.fields.iter().any(|field| field.name == name)));
        }
        assert!(
            validate_native_payload(spec.name, &serde_json::from_str(spec.example).unwrap())
                .is_ok(),
            "{} example",
            spec.name
        );
    }
}

fn assert_standard_schema_keyword_shapes(schema: &Value) {
    let Some(object) = schema.as_object() else {
        return;
    };
    if let Some(required) = object.get("required") {
        let required = required.as_array().expect("required must be an array");
        assert!(required.iter().all(Value::is_string));
    }
    if let Some(properties) = object.get("properties") {
        assert!(properties.is_object(), "properties must be an object");
    }
    if let Some(items) = object.get("items") {
        assert!(
            items.is_object() || items.is_boolean(),
            "items must be a schema"
        );
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(branches) = object.get(keyword) {
            assert!(branches.is_array(), "{keyword} must be an array");
        }
    }
    for keyword in ["additionalProperties", "if", "then", "else", "not"] {
        if let Some(branch) = object.get(keyword) {
            assert!(
                branch.is_object() || branch.is_boolean(),
                "{keyword} must be a schema"
            );
        }
    }
    for value in object.values() {
        match value {
            Value::Array(values) => {
                for value in values {
                    assert_standard_schema_keyword_shapes(value);
                }
            }
            Value::Object(_) => assert_standard_schema_keyword_shapes(value),
            _ => {}
        }
    }
}

#[test]
fn every_emitted_schema_uses_standard_keyword_shapes() {
    for spec in NATIVE_COMMAND_SPECS {
        assert_standard_schema_keyword_shapes(&object_schema(spec));
    }
    for tool in mcp_tools().as_array().unwrap() {
        assert_standard_schema_keyword_shapes(&tool["inputSchema"]);
    }
    let emitted = json!({
        "native": NATIVE_COMMAND_SPECS.iter().map(object_schema).collect::<Vec<_>>(),
        "mcp": mcp_tools(),
    });
    let emitted = emitted.to_string();
    assert!(!emitted.contains("\"required\":true"));
    assert!(!emitted.contains("\"required\":false"));
}

fn schema_failure(schema: &Value, instance: &Value, path: &str) -> Option<String> {
    if schema_accepts(schema, instance) {
        return None;
    }
    let Some(object) = schema.as_object() else {
        return Some(path.into());
    };
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(branches) = object.get(keyword).and_then(Value::as_array) {
            for (index, branch) in branches.iter().enumerate() {
                if !schema_accepts(branch, instance) {
                    return schema_failure(branch, instance, &format!("{path}/{keyword}/{index}"))
                        .or_else(|| Some(format!("{path}/{keyword}/{index}")));
                }
            }
        }
    }
    Some(path.into())
}

fn schema_accepts(schema: &Value, instance: &Value) -> bool {
    fn type_accepts(name: &str, instance: &Value) -> bool {
        match name {
            "object" => instance.is_object(),
            "array" => instance.is_array(),
            "string" => instance.is_string(),
            "boolean" => instance.is_boolean(),
            "integer" => {
                instance.as_i64().is_some()
                    || instance.as_u64().is_some()
                    || instance
                        .as_f64()
                        .is_some_and(|number| number.is_finite() && number.fract() == 0.0)
            }
            "number" => instance.is_number(),
            _ => false,
        }
    }
    if let Some(reference) = schema.as_bool() {
        return reference;
    }
    let Some(schema) = schema.as_object() else {
        return true;
    };
    if let Some(type_name) = schema.get("type").and_then(Value::as_str) {
        if !type_accepts(type_name, instance) {
            return false;
        }
    }
    if schema.get("const").is_some_and(|value| value != instance) {
        return false;
    }
    if schema
        .get("enum")
        .and_then(Value::as_array)
        .is_some_and(|values| !values.contains(instance))
    {
        return false;
    }
    if let Some(value) = instance.as_f64() {
        if schema
            .get("minimum")
            .and_then(Value::as_f64)
            .is_some_and(|minimum| value < minimum)
            || schema
                .get("maximum")
                .and_then(Value::as_f64)
                .is_some_and(|maximum| value > maximum)
        {
            return false;
        }
    }
    if let Some(value) = instance.as_str() {
        if schema
            .get("pattern")
            .and_then(Value::as_str)
            .is_some_and(|pattern| {
                pattern == "^[A-Za-z0-9._-]+$"
                    && !value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    })
            })
            || schema
                .get("minLength")
                .and_then(Value::as_u64)
                .is_some_and(|minimum| value.chars().count() < minimum as usize)
            || schema
                .get("maxLength")
                .and_then(Value::as_u64)
                .is_some_and(|maximum| value.chars().count() > maximum as usize)
        {
            return false;
        }
    }
    if let Some(values) = instance.as_array() {
        if schema
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|minimum| values.len() < minimum as usize)
            || schema
                .get("maxItems")
                .and_then(Value::as_u64)
                .is_some_and(|maximum| values.len() > maximum as usize)
            || schema
                .get("items")
                .is_some_and(|items| values.iter().any(|value| !schema_accepts(items, value)))
        {
            return false;
        }
    }
    if let Some(object) = instance.as_object() {
        if schema
            .get("minProperties")
            .and_then(Value::as_u64)
            .is_some_and(|minimum| object.len() < minimum as usize)
            || schema
                .get("maxProperties")
                .and_then(Value::as_u64)
                .is_some_and(|maximum| object.len() > maximum as usize)
        {
            return false;
        }
        if schema
            .get("required")
            .and_then(Value::as_array)
            .is_some_and(|required| {
                required
                    .iter()
                    .any(|name| name.as_str().is_some_and(|name| !object.contains_key(name)))
            })
        {
            return false;
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        for (name, value) in object {
            if let Some(property) = properties.and_then(|properties| properties.get(name)) {
                if !schema_accepts(property, value) {
                    return false;
                }
            } else if let Some(additional) = schema.get("additionalProperties") {
                if !schema_accepts(additional, value) {
                    return false;
                }
            }
        }
    }
    if schema
        .get("allOf")
        .and_then(Value::as_array)
        .is_some_and(|schemas| {
            schemas
                .iter()
                .any(|schema| !schema_accepts(schema, instance))
        })
    {
        return false;
    }
    if schema
        .get("anyOf")
        .and_then(Value::as_array)
        .is_some_and(|schemas| {
            !schemas
                .iter()
                .any(|schema| schema_accepts(schema, instance))
        })
    {
        return false;
    }
    if schema
        .get("oneOf")
        .and_then(Value::as_array)
        .is_some_and(|schemas| {
            schemas
                .iter()
                .filter(|schema| schema_accepts(schema, instance))
                .count()
                != 1
        })
    {
        return false;
    }
    if schema
        .get("not")
        .is_some_and(|schema| schema_accepts(schema, instance))
    {
        return false;
    }
    if let Some(condition) = schema.get("if") {
        let branch = if schema_accepts(condition, instance) {
            "then"
        } else {
            "else"
        };
        if schema
            .get(branch)
            .is_some_and(|schema| !schema_accepts(schema, instance))
        {
            return false;
        }
    }
    true
}

/// Draft-07 keywords. AJV's strict mode rejected any other key in a schema position;
/// the Rust validator ignores unknown keywords, so the walk below keeps that check.
const DRAFT7_KEYWORDS: &[&str] = &[
    "$schema",
    "$id",
    "$ref",
    "$comment",
    "$defs",
    "title",
    "description",
    "default",
    "readOnly",
    "writeOnly",
    "examples",
    "multipleOf",
    "maximum",
    "exclusiveMaximum",
    "minimum",
    "exclusiveMinimum",
    "maxLength",
    "minLength",
    "pattern",
    "additionalItems",
    "items",
    "maxItems",
    "minItems",
    "uniqueItems",
    "contains",
    "maxProperties",
    "minProperties",
    "required",
    "additionalProperties",
    "definitions",
    "properties",
    "patternProperties",
    "dependencies",
    "propertyNames",
    "const",
    "enum",
    "type",
    "format",
    "contentMediaType",
    "contentEncoding",
    "if",
    "then",
    "else",
    "allOf",
    "anyOf",
    "oneOf",
    "not",
];

fn unknown_keywords(schema: &Value, path: &str, found: &mut Vec<String>) {
    let Some(object) = schema.as_object() else {
        return;
    };
    for (key, value) in object {
        let here = format!("{path}/{key}");
        if !DRAFT7_KEYWORDS.contains(&key.as_str()) {
            found.push(here);
            continue;
        }
        match key.as_str() {
            "properties" | "patternProperties" | "definitions" | "$defs" | "dependencies" => {
                for (name, schema) in value.as_object().into_iter().flatten() {
                    unknown_keywords(schema, &format!("{here}/{name}"), found);
                }
            }
            "items" | "allOf" | "anyOf" | "oneOf" if value.is_array() => {
                for (index, schema) in value.as_array().into_iter().flatten().enumerate() {
                    unknown_keywords(schema, &format!("{here}/{index}"), found);
                }
            }
            "items"
            | "additionalItems"
            | "additionalProperties"
            | "contains"
            | "propertyNames"
            | "if"
            | "then"
            | "else"
            | "not" => unknown_keywords(value, &here, found),
            _ => {}
        }
    }
}

#[test]
fn independent_validator_agrees_on_the_canonical_corpus() {
    let corpus = schema_validation_corpus();
    let cases = corpus.as_array().expect("schema corpus");
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let mut unknown = Vec::new();
        unknown_keywords(&case["schema"], "#", &mut unknown);
        assert!(unknown.is_empty(), "{name}: unknown keywords {unknown:?}");
        let validator = jsonschema::draft7::new(&case["schema"])
            .unwrap_or_else(|error| panic!("{name}: invalid schema: {error}"));
        let errors = validator
            .iter_errors(&case["instance"])
            .map(|error| error.to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            errors.is_empty(),
            case["valid"] == true,
            "{name}: {errors:?}"
        );
    }
}

#[test]
fn console_and_errors_reject_network_only_filters() {
    for command in ["console", "errors"] {
        for field in [
            "filter_url",
            "filter_method",
            "filter_status",
            "filter_event",
            "frame_context",
            "failed",
        ] {
            let mut payload = json!({"action":"list"});
            payload[field] = json!(true);
            assert!(
                prepare_native_invocation(command, &payload).is_err(),
                "{command} accepted {field}"
            );
        }
    }
}

#[test]
fn canonical_preparation_materializes_defaults_once() {
    for (command, input, expected) in [
        (
            "find",
            json!({"kind":"text","query":"x"}),
            json!({"action":"text","exact":false}),
        ),
        (
            "dom",
            json!({"target":"body"}),
            json!({"action":"get","property":"text","index":0,"include_sensitive":false}),
        ),
        ("keyboard", json!({"text":"x"}), json!({"action":"type"})),
        ("mouse", json!({"x":1,"y":2}), json!({"action":"move"})),
        (
            "dom",
            json!({"action":"insert","target":"body","html":"x"}),
            json!({"position":"beforeend"}),
        ),
        (
            "network",
            json!({"action":"start"}),
            json!({"capture_bodies":true}),
        ),
        (
            "network",
            json!({"action":"get","request":"request-id"}),
            json!({"include_bodies":true}),
        ),
    ] {
        let invocation = prepare_native_invocation(command, &input)
            .unwrap_or_else(|error| panic!("{command} {input}: {error}"));
        for (name, value) in expected.as_object().unwrap() {
            assert_eq!(
                invocation.payload.get(name),
                Some(value),
                "{command} {name}"
            );
        }
    }
    let remove =
        prepare_native_invocation("dom", &json!({"action":"remove","target":"body"})).unwrap();
    assert!(remove.payload.get("position").is_none());
    assert!(prepare_native_invocation(
        "dom",
        &json!({"action":"remove","target":"body","position":"append"})
    )
    .is_err());
    assert_eq!(
        prepare_native_invocation("network", &json!({"action":"start","capture_bodies":false}))
            .unwrap()
            .payload["capture_bodies"],
        false
    );
    assert_eq!(
        prepare_native_invocation(
            "network",
            &json!({"action":"get","request":"request-id","include_bodies":false})
        )
        .unwrap()
        .payload["include_bodies"],
        false
    );
}

#[test]
fn explicit_non_string_mcp_sessions_are_rejected_everywhere() {
    let schemas = mcp_tools();
    for session in [json!(null), json!(42), json!(false), json!({}), json!([])] {
        for (tool, mut arguments) in [
            ("browser.command", json!({"command":"reload"})),
            ("browser.act", json!({"action":"reload"})),
            ("browser.see", json!({"view":"snapshot"})),
            ("browser.state", json!({"op":"sessions"})),
            ("browser.run", json!({"steps":[{"action":"reload"}]})),
            ("browser.vision", json!({})),
        ] {
            arguments["session"] = session.clone();
            let schema = schemas
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == tool)
                .unwrap()["inputSchema"]
                .clone();
            assert!(
                !schema_accepts(&schema, &arguments),
                "schema accepted {tool} {arguments}"
            );
            assert!(
                normalize_mcp_call(tool, &arguments).is_err(),
                "runtime accepted {tool} {arguments}"
            );
        }
        let run = json!({"steps":[{"session":session,"action":"reload"}]});
        assert!(normalize_mcp_call("browser.run", &run).is_err());
    }
    assert_eq!(
        normalize_mcp_call("browser.command", &json!({"command":"reload"}))
            .unwrap()
            .session,
        "default"
    );
}

#[test]
fn semantic_act_targets_normalize_to_existing_canonical_commands() {
    let semantic = normalize_mcp_call(
        "browser.act",
        &json!({
            "session":"task",
            "action":"click",
            "target":{"role":"button","name":"Save","exact":true}
        }),
    )
    .unwrap();
    assert_eq!(semantic.session, "task");
    assert_eq!(semantic.command, Some("find"));
    assert_eq!(semantic.payload["kind"], "role");
    assert_eq!(semantic.payload["query"], "button");
    assert_eq!(semantic.payload["name"], "Save");
    assert_eq!(semantic.payload["all_frames"], true);
    assert_eq!(semantic.payload["action"], "click");

    let label = normalize_mcp_call(
        "browser.act",
        &json!({"action":"fill","target":{"label":"Email"},"text":"fox@example.com"}),
    )
    .unwrap();
    assert_eq!(label.command, Some("find"));
    assert_eq!(label.payload["kind"], "label");
    assert_eq!(label.payload["value"], "fox@example.com");

    let direct =
        normalize_mcp_call("browser.act", &json!({"action":"click","target":"@e7"})).unwrap();
    assert_eq!(direct.command, Some("click"));
    assert_eq!(direct.payload["selector"], "@e7");

    assert!(normalize_mcp_call(
        "browser.act",
        &json!({"action":"click","target":{"role":"button","text":"Save"}}),
    )
    .is_err());
}

#[test]
fn browser_command_preparation_matches_direct_native_preparation_for_all_commands() {
    let schema = mcp_tools()
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "browser.command")
        .unwrap()["inputSchema"]
        .clone();
    for spec in NATIVE_COMMAND_SPECS {
        let payload: Value = serde_json::from_str(spec.example).unwrap();
        let direct = prepare_native_invocation(spec.name, &payload).unwrap();
        let mcp = normalize_mcp_call(
            "browser.command",
            &json!({"session":"s","command":spec.name,"payload":payload}),
        )
        .unwrap();
        assert_eq!(mcp.command, Some(spec.name));
        assert_eq!(mcp.payload, direct.payload, "{}", spec.name);

        let omitted = json!({"command":spec.name});
        let explicit = json!({"command":spec.name,"payload":{}});
        let runtime = normalize_mcp_call("browser.command", &omitted).is_ok();
        assert_eq!(
            runtime,
            prepare_native_invocation(spec.name, &json!({})).is_ok()
        );
        assert_eq!(
            schema_accepts(&schema, &omitted),
            runtime,
            "omitted {}",
            spec.name
        );
        assert!(schema_accepts(&schema, &explicit), "empty {}", spec.name);
        assert!(!schema_accepts(
            &schema,
            &json!({"command":spec.name,"payload":null})
        ));
    }
}

#[test]
fn native_defaulted_discriminators_match_admission_and_schema() {
    for (command, payload, expected) in [
        ("network", json!({}), true),
        ("storage", json!({"area":"local"}), true),
        ("dom", json!({"target":"body"}), true),
        ("mouse", json!({}), false),
    ] {
        let schema = object_schema(native_command_spec(command).unwrap());
        assert_eq!(
            validate_native_payload(command, &payload).is_ok(),
            expected,
            "admission {command} {payload}"
        );
        assert_eq!(
            schema_accepts(&schema, &payload),
            expected,
            "schema {command} {payload}"
        );
    }
}

#[test]
fn bounds_and_action_contracts_are_enforced() {
    for (command, payload, ok) in [
        (
            "website-scroll-snapshot",
            json!({"path":"/tmp/a.png","direction":"left"}),
            false,
        ),
        (
            "website-scroll-snapshot",
            json!({"path":"/tmp/a.png","delay_ms":30001}),
            false,
        ),
        ("inspect", json!({"max_nodes":2001}), false),
        ("inspect", json!({"depth":0}), false),
        ("runtime", json!({"limit":513}), false),
        ("mouse", json!({"action":"wheel","dy":1.5}), true),
        (
            "storage",
            json!({"area":"indexeddb","action":"put","database":"d","store":"s","record":42}),
            true,
        ),
        (
            "storage",
            json!({"area":"local","action":"set","key":1,"value":"x"}),
            false,
        ),
        ("network", json!({"action":"packet-shape"}), false),
        (
            "debug",
            json!({"action":"set-variable","scope":0,"name":"x","value":1}),
            true,
        ),
    ] {
        let result = validate_native_payload(command, &payload);
        assert_eq!(result.is_ok(), ok, "{command} {payload}: {result:?}");
    }
}

#[test]
fn six_compact_mcp_schemas_cover_runtime_shapes() {
    let tools_value = mcp_tools();
    assert!(serde_json::to_vec(&tools_value).unwrap().len() < 50 * 1024);
    let tools = tools_value.as_array().unwrap();
    assert_eq!(tools.len(), 6);
    assert_eq!(
        tools
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        MCP_TOOL_NAMES
    );
    let run = tools.iter().find(|v| v["name"] == "browser.run").unwrap();
    assert_eq!(run["inputSchema"]["properties"]["steps"]["type"], "array");
    assert_eq!(run["inputSchema"]["properties"]["steps"]["minItems"], 1);
    assert_eq!(run["inputSchema"]["properties"]["steps"]["maxItems"], 64);
    assert_eq!(
        run["inputSchema"]["properties"]["steps"]["items"]["anyOf"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let command = tools
        .iter()
        .find(|v| v["name"] == "browser.command")
        .unwrap();
    assert_eq!(
        command["inputSchema"]["properties"]["command"]["enum"]
            .as_array()
            .unwrap()
            .len(),
        61
    );
}
#[test]
fn canonical_routes_cover_all_commands_and_handler_subdispatch_keys() {
    let mut routes = std::collections::HashMap::<NativeRoute, Vec<&str>>::new();
    for spec in NATIVE_COMMAND_SPECS {
        routes.entry(spec.route).or_default().push(spec.name);
    }
    assert_eq!(routes.values().map(Vec::len).sum::<usize>(), 61);
    for spec in NATIVE_COMMAND_SPECS {
        assert!(
            native_dispatch_plan(spec.name, spec.route).is_some(),
            "{} has no dispatch plan",
            spec.name
        );
    }
    assert_eq!(routes[&NativeRoute::Session], ["open", "goto", "navigate"]);
    assert_eq!(
        routes[&NativeRoute::Navigation],
        ["back", "forward", "reload"]
    );
    assert_eq!(
        routes[&NativeRoute::Tabs],
        ["tab-list", "tab-new", "tab-switch", "tab-close"]
    );
    assert_eq!(
        routes[&NativeRoute::Element],
        [
            "click",
            "dblclick",
            "hover",
            "focus",
            "fill",
            "type",
            "select",
            "check",
            "uncheck",
            "scrollintoview",
            "upload",
        ]
    );
    assert_eq!(
        routes[&NativeRoute::Keyboard],
        ["press", "key", "keydown", "keyup", "keyboard"]
    );
    assert_eq!(routes[&NativeRoute::Console], ["console", "errors"]);
    assert_eq!(routes[&NativeRoute::Download], ["download", "downloads"]);
    assert!(routes
        .iter()
        .filter(|(route, _)| !matches!(
            route,
            NativeRoute::Session
                | NativeRoute::Navigation
                | NativeRoute::Element
                | NativeRoute::Keyboard
                | NativeRoute::Tabs
                | NativeRoute::Console
                | NativeRoute::Download
        ))
        .all(|(_, commands)| commands.len() == 1));
}

#[test]
fn every_command_has_one_dispatch_route_and_every_overlay_is_canonical() {
    let commands = native_daemon_commands();
    assert_eq!(commands.len(), 61);
    assert_eq!(commands.iter().copied().collect::<HashSet<_>>().len(), 61);
    assert!(commands
        .iter()
        .all(|command| native_command_spec(command).is_some()));
    for item in ACTION_HELP {
        assert!(
            family_actions(item.family).is_some_and(|actions| actions.contains(&item.action)),
            "overlay invented {} {}",
            item.family,
            item.action
        );
    }
    for binding in MCP_BINDINGS {
        if let Some(command) = binding.command {
            assert!(native_command_spec(command).is_some());
        }
        assert!(
            MCP_BINDINGS
                .iter()
                .filter(|other| other.tool == binding.tool
                    && other.discriminator == binding.discriminator)
                .count()
                == 1
        );
    }
}

#[test]
fn every_canonical_command_and_action_has_a_minimal_valid_fixture() {
    for spec in NATIVE_COMMAND_SPECS {
        let example: Value = serde_json::from_str(spec.example).unwrap();
        assert!(
            validate_native_payload(spec.name, &example).is_ok(),
            "{} {example}",
            spec.name
        );
        assert!(
            schema_accepts(&object_schema(spec), &example),
            "{} schema rejected canonical example {example}",
            spec.name
        );
        let Some(action_field) = spec.fields.iter().find(|field| field.name == "action") else {
            continue;
        };
        let actions = scalar_parts(&action_field.schema).expect("action scalar").1;
        for action in actions {
            let payload = action_fixture(spec, action);
            let result = validate_native_payload(spec.name, &payload);
            assert!(
                result.is_ok(),
                "{} {action}: {payload}: {result:?}",
                spec.name
            );
            assert!(
                schema_accepts(&object_schema(spec), &payload),
                "{} {action} schema rejected {payload}",
                spec.name
            );
            for name in required_for(spec, payload.as_object().unwrap()).collect::<Vec<_>>() {
                let mut missing = payload.clone();
                missing.as_object_mut().unwrap().remove(name);
                assert!(
                    validate_native_payload(spec.name, &missing).is_err(),
                    "{} {action} accepted missing {name}",
                    spec.name
                );
            }
        }
    }
}

#[test]
fn compound_rules_are_shared_by_admission_and_generated_schemas() {
    for (command, valid, missing) in [
        (
            "storage",
            json!({"area":"cache","action":"put","name":"c","url":"https://e.test","body":"x"}),
            "body",
        ),
        (
            "storage",
            json!({"area":"opfs","action":"move","from":"a","to":"b"}),
            "to",
        ),
        (
            "network",
            json!({"action":"auth","request":"r","username":"u","password":"p"}),
            "password",
        ),
        (
            "network",
            json!({"action":"websocket-send","socket":"ws","text":"x"}),
            "socket",
        ),
        (
            "network",
            json!({"action":"eventsource-inject","source":"es-1","data":"x"}),
            "source",
        ),
    ] {
        assert!(
            validate_native_payload(command, &valid).is_ok(),
            "{command} {valid}"
        );
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(missing);
        assert!(
            validate_native_payload(command, &invalid).is_err(),
            "{command} accepted {invalid}"
        );
        let schema = object_schema(native_command_spec(command).unwrap());
        assert!(
            schema_accepts(&schema, &valid),
            "schema rejected {command} {valid}"
        );
        assert!(
            !schema_accepts(&schema, &invalid),
            "schema accepted {command} {invalid}"
        );
    }
    for payload in [
        json!({"action":"auth","request":"r","auth_action":"cancel"}),
        json!({"action":"auth","request":"r","auth_action":"default"}),
        json!({"action":"websocket-send","socket":"ws","serial":1,"text":"x"}),
        json!({"action":"eventsource-inject","source":"es-1","channel":"1","data":"x"}),
    ] {
        let schema = object_schema(native_command_spec("network").unwrap());
        assert!(
            validate_native_payload("network", &payload).is_ok(),
            "{payload}"
        );
        assert!(
            schema_accepts(&schema, &payload),
            "schema rejected {payload}"
        );
    }
    for payload in [
        json!({"ms":1,"url":"https://example.test"}),
        json!({"selector":"body","text":"ready"}),
    ] {
        let schema = object_schema(native_command_spec("wait").unwrap());
        assert!(validate_native_payload("wait", &payload).is_ok());
        assert!(schema_accepts(&schema, &payload));
    }
    let replace = json!({"action":"replace","target":"body","source":"main","html":"<p>x</p>"});
    let schema = object_schema(native_command_spec("dom").unwrap());
    assert!(validate_native_payload("dom", &replace).is_ok());
    assert!(schema_accepts(&schema, &replace));
    assert!(validate_native_payload(
        "dom",
        &json!({"action":"set-property","target":"body","name":"x"})
    )
    .is_err());
    assert!(
        validate_native_payload("debug", &json!({"action":"watch","operation":"remove"})).is_err()
    );
    assert!(validate_native_payload(
        "network",
        &json!({"action":"http-send","url":"https://e.test","body":"x","json":{}})
    )
    .is_err());
    for (command, payload) in [
        ("cookies", json!({"action":"set","name":"","value":"v"})),
        ("storage", json!({"area":"opfs","action":"read","path":""})),
        ("network", json!({"action":"get","request":""})),
        (
            "dom",
            json!({"action":"query","target":"body","selector":""}),
        ),
        (
            "dom",
            json!({"action":"remove-attribute","target":"body","name":""}),
        ),
    ] {
        assert!(
            validate_native_payload(command, &payload).is_err(),
            "{command} {payload}"
        );
    }
    for (payload, expected) in [
        (
            json!({"action":"insert","target":"body","html":"x"}),
            "beforeend",
        ),
        (
            json!({"action":"move","target":"body","destination":"main"}),
            "append",
        ),
        (
            json!({"action":"clone","target":"body","destination":"main"}),
            "append",
        ),
    ] {
        assert_eq!(
            native_effective_default("dom", &payload, "position"),
            Some(json!(expected))
        );
        assert!(schema_accepts(
            &object_schema(native_command_spec("dom").unwrap()),
            &payload
        ));
    }
    let network_schema = object_schema(native_command_spec("network").unwrap());
    assert!(schema_accepts(
        &network_schema,
        &json!({"action":"auth","request":"r","auth_action":"cancel"})
    ));
}

#[test]
fn all_storage_area_action_pairs_match_runtime_and_schema() {
    let spec = native_command_spec("storage").unwrap();
    let schema = object_schema(spec);
    let all_actions = scalar_parts(
        &spec
            .fields
            .iter()
            .find(|field| field.name == "action")
            .unwrap()
            .schema,
    )
    .unwrap()
    .1;
    for area in STORAGE_ACTIONS.iter().map(|(area, _)| *area) {
        let legal = STORAGE_ACTIONS
            .iter()
            .find(|(candidate, _)| *candidate == area)
            .unwrap()
            .1;
        for action in all_actions {
            let mut payload = Map::from_iter([
                ("area".into(), json!(area)),
                ("action".into(), json!(action)),
            ]);
            let matching_rules = spec
                .rules
                .iter()
                .filter(|rule| rule_matches(spec, rule, &payload))
                .collect::<Vec<_>>();
            for rule in matching_rules {
                for name in rule.require {
                    let field = spec
                        .fields
                        .iter()
                        .find(|field| field.name == *name)
                        .unwrap();
                    payload
                        .entry(*name)
                        .or_insert_with(|| representative_value(&field.schema));
                }
            }
            if matches!(area, "local" | "session") {
                for name in ["key", "value"] {
                    if payload.contains_key(name) {
                        payload.insert(name.into(), json!("x"));
                    }
                }
            }
            let payload = Value::Object(payload);
            let expected = legal.contains(action);
            let result = validate_native_payload("storage", &payload);
            assert_eq!(result.is_ok(), expected, "{payload}: {result:?}");
            assert_eq!(
                schema_accepts(&schema, &payload),
                expected,
                "schema {payload}"
            );
        }
    }
}

fn action_fixture(spec: &NativeCommandSpec, action: &str) -> Value {
    let mut payload = Map::from_iter([("action".into(), json!(action))]);
    if spec.name == "storage" {
        let area = STORAGE_ACTIONS
            .iter()
            .rev()
            .find(|(_, actions)| actions.contains(&action))
            .map(|(area, _)| *area)
            .expect("storage action has an area");
        payload.insert("area".into(), json!(area));
    }
    let conditioned = spec
        .fields
        .iter()
        .filter(|field| {
            field.name != "action"
                && condition_matches(spec.fields, field.required_when, &payload)
                && field.default == DefaultValue::None
        })
        .collect::<Vec<_>>();
    for field in conditioned {
        payload
            .entry(field.name)
            .or_insert_with(|| representative_value(&field.schema));
    }
    if let Some(contract) = spec
        .contracts
        .iter()
        .find(|contract| contract.action == action)
    {
        for name in contract.required {
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == *name)
                .unwrap();
            payload
                .entry(*name)
                .or_insert_with(|| representative_value(&field.schema));
        }
    }
    let rules = spec
        .rules
        .iter()
        .filter(|rule| rule_matches(spec, rule, &payload))
        .collect::<Vec<_>>();
    for rule in rules {
        for name in rule.require {
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == *name)
                .unwrap();
            payload
                .entry(*name)
                .or_insert_with(|| representative_value(&field.schema));
        }
        if let Some(name) = missing_cardinality_field(rule.cardinality, &payload) {
            let field = spec.fields.iter().find(|field| field.name == name).unwrap();
            payload.insert(name.into(), representative_value(&field.schema));
        }
    }
    if spec.name == "storage"
        && matches!(
            payload.get("area").and_then(Value::as_str),
            Some("local") | Some("session")
        )
    {
        for name in ["key", "value"] {
            if payload.contains_key(name) {
                payload.insert(name.into(), json!("x"));
            }
        }
    }
    Value::Object(payload)
}

#[test]
fn every_scalar_discriminator_value_has_canonical_admission_evidence() {
    for spec in NATIVE_COMMAND_SPECS {
        for discriminator in ["action", "kind", "format", "operation", "type"] {
            let Some(field) = spec.fields.iter().find(|field| field.name == discriminator) else {
                continue;
            };
            let Some((ScalarType::String, values, _)) = scalar_parts(&field.schema) else {
                continue;
            };
            if values.is_empty() {
                continue;
            }
            for value in values {
                let payload = if discriminator == "action" {
                    action_fixture(spec, value)
                } else {
                    let mut payload = serde_json::from_str::<Value>(spec.example).unwrap();
                    payload[discriminator] = json!(value);
                    let required = required_for(spec, payload.as_object().unwrap())
                        .map(str::to_string)
                        .collect::<Vec<_>>();
                    for name in &required {
                        if payload.get(name).is_some() {
                            continue;
                        }
                        let field = spec.fields.iter().find(|field| field.name == name).unwrap();
                        payload[name] = representative_value(&field.schema);
                    }
                    payload
                };
                let result = validate_native_payload(spec.name, &payload);
                assert!(
                    result.is_ok(),
                    "{} {discriminator}={value}: {payload}: {result:?}",
                    spec.name
                );
            }
        }
    }
}

#[test]
fn every_conditional_requirement_matches_generated_schema() {
    for spec in NATIVE_COMMAND_SPECS {
        let schema = object_schema(spec);
        for field in spec
            .fields
            .iter()
            .filter(|field| field.default == DefaultValue::None)
        {
            let (discriminator, values) = match field.required_when {
                RequiredWhen::Equals(discriminator, value) => (discriminator, vec![value]),
                RequiredWhen::In(discriminator, values) => (discriminator, values.to_vec()),
                RequiredWhen::Never | RequiredWhen::Always => continue,
            };
            for value in values {
                let payload = json!({discriminator:value});
                assert!(
                    !schema_accepts(&schema, &payload),
                    "{} schema accepted missing {} for {discriminator}={value}",
                    spec.name,
                    field.name
                );
            }
        }
        for rule in spec.rules.iter().filter(|rule| !rule.require.is_empty()) {
            let mut payload = Map::new();
            for condition in rule.when {
                payload.insert(condition.field.into(), json!(condition.value));
            }
            for name in rule.require {
                let field = spec
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .unwrap();
                payload.insert((*name).into(), representative_value(&field.schema));
            }
            if spec.name == "storage" && !payload.contains_key("area") {
                continue;
            }
            let payload = Value::Object(payload);
            if validate_native_payload(spec.name, &payload).is_ok() {
                assert!(schema_accepts(&schema, &payload), "{} {payload}", spec.name);
                for name in rule.require {
                    let mut missing = payload.clone();
                    missing.as_object_mut().unwrap().remove(*name);
                    assert!(
                        validate_native_payload(spec.name, &missing).is_err(),
                        "{} {missing}",
                        spec.name
                    );
                    assert!(
                        !schema_accepts(&schema, &missing),
                        "schema {} {missing}",
                        spec.name
                    );
                }
            }
        }
    }
}

#[test]
fn network_recursive_contracts_match_handler_truth() {
    for payload in [
        json!({"action":"intercept","phases":[]}),
        json!({"action":"intercept","phases":["unknown"]}),
        json!({"action":"intercept","phases":["beforeRequestSent"],"url_patterns":[{"type":"string"}]}),
        json!({"action":"intercept","phases":["beforeRequestSent"],"url_patterns":[{"type":"string","pattern":false}]}),
        json!({"action":"http-send","url":"https://example.test","body":{"type":"string","value":"x"}}),
        json!({"action":"continue","request":"r","body":{"type":"string"}}),
    ] {
        assert!(
            validate_native_payload("network", &payload).is_err(),
            "{payload}"
        );
    }
    for payload in [
        json!({"action":"intercept"}),
        json!({"action":"intercept","phases":["beforeRequestSent"]}),
        json!({"action":"intercept","phases":["authRequired","responseStarted"],"url_patterns":[{"type":"string","pattern":"https://example.test/*"}]}),
        json!({"action":"continue","request":"r","body":{"type":"string","value":"x"}}),
        json!({"action":"respond","request":"r","body":{"type":"base64","value":"eA=="}}),
    ] {
        assert!(
            validate_native_payload("network", &payload).is_ok(),
            "{payload}"
        );
        assert!(
            schema_accepts(
                &object_schema(native_command_spec("network").unwrap()),
                &payload
            ),
            "schema {payload}"
        );
    }
    for expiry in [json!(0), json!(1.5), json!("1")] {
        assert!(validate_native_payload(
            "cookies",
            &json!({"action":"set","name":"n","value":"v","secure":true,"expiry":expiry})
        )
        .is_err());
    }
    assert!(validate_native_payload(
        "cookies",
        &json!({"action":"set","name":"n","value":"v","secure":true,"expiry":1})
    )
    .is_ok());
}

#[test]
fn every_mcp_binding_schema_and_normalizer_cover_the_same_fields() {
    for binding in MCP_BINDINGS {
        let tool = match binding.tool {
            McpTool::Act => "browser.act",
            McpTool::See => "browser.see",
            McpTool::State => "browser.state",
        };
        let arguments = minimal_binding_args(binding);
        let normalized = normalize_mcp_call(tool, &arguments);
        assert!(
            normalized.is_ok(),
            "{tool} {} {arguments}: {normalized:?}",
            binding.discriminator
        );
        let schema = binding_schema(binding, binding.tool != McpTool::See);
        let properties = schema["properties"].as_object().unwrap();
        assert!(properties.contains_key(tool_discriminator(binding.tool)));
        let Some(command) = binding.command else {
            continue;
        };
        let spec = native_command_spec(command).unwrap();
        for field in spec.fields.iter().filter(|field| field.name != "action") {
            let external = external_name(binding, field.name);
            assert!(
                properties.contains_key(external),
                "schema omitted {tool} {} {external}",
                binding.discriminator
            );
            let mut top = arguments.clone();
            top[external] = representative_value(&field.schema);
            let top_result = normalize_mcp_call(tool, &top);
            assert!(
                !top_result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.contains("unknown MCP field")),
                "top-level {tool} {} {external}: {top_result:?}",
                binding.discriminator
            );
            if binding.tool != McpTool::See {
                let mut nested = arguments.clone();
                nested["options"] = json!({external: representative_value(&field.schema)});
                let nested_result = normalize_mcp_call(tool, &nested);
                assert!(
                    !nested_result
                        .as_ref()
                        .err()
                        .is_some_and(|error| error.contains("unknown options field")),
                    "options {tool} {} {external}: {nested_result:?}",
                    binding.discriminator
                );
            }
        }
        let mut unknown = arguments.clone();
        unknown["unknown"] = json!(true);
        assert!(normalize_mcp_call(tool, &unknown).is_err());
        if binding.tool != McpTool::See {
            let mut unknown = arguments.clone();
            unknown["options"] = json!({"unknown":true});
            assert!(normalize_mcp_call(tool, &unknown).is_err());
        }
    }
}

#[test]
fn normalized_mcp_calls_satisfy_their_advertised_variants() {
    for binding in MCP_BINDINGS {
        let tool = match binding.tool {
            McpTool::Act => "browser.act",
            McpTool::See => "browser.see",
            McpTool::State => "browser.state",
        };
        let arguments = minimal_binding_args(binding);
        let schema = binding_schema(binding, binding.tool != McpTool::See);
        assert!(
            schema_accepts(&schema, &arguments),
            "{tool} {} {arguments}: {:?}",
            binding.discriminator,
            schema_failure(&schema, &arguments, "$")
        );
        let call = normalize_mcp_call(tool, &arguments).unwrap();
        if let Some(command) = call.command {
            assert!(validate_native_payload(command, &call.payload).is_ok());
        }
    }
    for (tool, arguments) in [
        (
            "browser.act",
            json!({"action":"click","selector":"body","options":{"timeout_ms":20}}),
        ),
        (
            "browser.act",
            json!({"action":"click","options":{"selector":"body"}}),
        ),
        (
            "browser.act",
            json!({"action":"click","selector":"body","options":{"selector":"html"}}),
        ),
        (
            "browser.see",
            json!({"view":"find","role":"button","query":"save"}),
        ),
        (
            "browser.see",
            json!({"view":"find","kind":"button","query":"save"}),
        ),
        ("browser.state", json!({"op":"storage"})),
        (
            "browser.state",
            json!({"op":"storage","area":"local","action":"get","key":"k"}),
        ),
    ] {
        let tool_schema = mcp_tools()
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == tool)
            .unwrap()["inputSchema"]
            .clone();
        assert!(
            schema_accepts(&tool_schema, &arguments),
            "{tool} {arguments}"
        );
        let normalized = normalize_mcp_call(tool, &arguments);
        assert!(normalized.is_ok(), "{tool} {arguments}: {normalized:?}");
    }
}

#[test]
fn every_mcp_rule_condition_projects_with_schema_normalizer_parity() {
    for binding in MCP_BINDINGS
        .iter()
        .filter(|binding| binding.command.is_some())
    {
        let tool = match binding.tool {
            McpTool::Act => "browser.act",
            McpTool::See => "browser.see",
            McpTool::State => "browser.state",
        };
        let include_options = binding.tool != McpTool::See;
        let spec = native_command_spec(binding.command.unwrap()).unwrap();
        let schema = binding_schema(binding, include_options);
        for rule in spec.rules {
            let mut arguments = minimal_binding_args(binding);
            let object = arguments.as_object_mut().unwrap();
            for condition in rule.when {
                let field =
                    binding_effective_field(binding, spec, condition.field, include_options);
                if let Some(name) = field.top.first() {
                    object.insert(name.clone(), json!(condition.value));
                } else if let Some(name) = field.options.first() {
                    object.entry("options").or_insert_with(|| json!({}))[name] =
                        json!(condition.value);
                }
            }
            for name in rule.require {
                let field = spec
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .unwrap();
                let projected = binding_effective_field(binding, spec, name, include_options);
                if let Some(name) = projected.top.first() {
                    object.insert(name.clone(), representative_value(&field.schema));
                } else if let Some(name) = projected.options.first() {
                    object.entry("options").or_insert_with(|| json!({}))[name] =
                        representative_value(&field.schema);
                }
            }
            if let Some(name) = rule.cardinality.fields().first() {
                let field = spec
                    .fields
                    .iter()
                    .find(|field| field.name == *name)
                    .unwrap();
                let projected = binding_effective_field(binding, spec, name, include_options);
                if let Some(name) = projected.top.first() {
                    object.insert(name.clone(), representative_value(&field.schema));
                }
            }
            let runtime = normalize_mcp_call(tool, &arguments).is_ok();
            let advertised = schema_accepts(&schema, &arguments);
            assert_eq!(
                runtime, advertised,
                "{tool} {} {arguments}",
                binding.discriminator
            );
        }
    }
}

#[test]
fn browser_run_schema_and_normalizer_share_session_precedence() {
    let schema = mcp_tools()
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "browser.run")
        .unwrap()["inputSchema"]
        .clone();
    for (arguments, expected_sessions) in [
        (
            json!({"session":"outer","steps":[{"action":"reload"},{"session":"inner","action":"click","selector":"body"}]}),
            Some(["outer", "inner"]),
        ),
        (
            json!({"steps":[{"action":"reload"}]}),
            Some(["default", "default"]),
        ),
        (json!({"session":"","steps":[{"action":"reload"}]}), None),
    ] {
        let normalized = normalize_mcp_call("browser.run", &arguments);
        assert_eq!(
            normalized.is_ok(),
            expected_sessions.is_some(),
            "{arguments}"
        );
        assert_eq!(
            schema_accepts(&schema, &arguments),
            expected_sessions.is_some(),
            "{arguments}"
        );
        if let Some(expected) = expected_sessions {
            let call = normalized.unwrap();
            assert_eq!(call.run.first().unwrap().session, expected[0]);
            assert_eq!(call.run.last().unwrap().session, expected[1]);
        }
    }
}

#[test]
fn mcp_effective_fields_match_normalizer_precedence_and_alias_rules() {
    for (tool, arguments, expected) in [
        (
            "browser.state",
            json!({"op":"storage","action":"get"}),
            false,
        ),
        (
            "browser.state",
            json!({"op":"storage","action":"get","key":"k"}),
            true,
        ),
        (
            "browser.state",
            json!({"op":"network","action":"auth","request":"r"}),
            false,
        ),
        (
            "browser.state",
            json!({"op":"network","action":"auth","request":"r","username":"u","password":"p"}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"dom","target":"body","options":{"action":"set-html","html":"<p>x</p>"}}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"frame","selector":"top"}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"frame","target":"top"}),
            true,
        ),
        (
            "browser.see",
            json!({"view":"find","role":"button","kind":"button","query":"save"}),
            false,
        ),
        (
            "browser.state",
            json!({"op":"storage","area":"local","action":"delete-db","database":"d"}),
            false,
        ),
        (
            "browser.act",
            json!({"action":"click","selector":"body","options":{"selector":"html"}}),
            true,
        ),
        (
            "browser.act",
            json!({"action":"click","selector":"body","options":{"selector":false}}),
            false,
        ),
        (
            "browser.act",
            json!({"action":"dom","target":"body","options":{"action":"remove","position":"append"}}),
            false,
        ),
    ] {
        let schema = mcp_tools()
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == tool)
            .unwrap()["inputSchema"]
            .clone();
        assert_eq!(
            normalize_mcp_call(tool, &arguments).is_ok(),
            expected,
            "normalizer {tool} {arguments}"
        );
        if expected {
            assert!(
                schema_accepts(&schema, &arguments),
                "schema rejected valid {tool} {arguments}"
            );
        }
    }
}

#[test]
fn mcp_aliases_work_at_both_boundaries_and_nested_unknowns_reject() {
    for binding in MCP_BINDINGS
        .iter()
        .filter(|binding| binding.command.is_some())
    {
        let tool = match binding.tool {
            McpTool::Act => "browser.act",
            McpTool::See => "browser.see",
            McpTool::State => "browser.state",
        };
        let base = minimal_binding_args(binding);
        let spec = native_command_spec(binding.command.unwrap()).unwrap();
        for alias in binding.aliases {
            let field = spec
                .fields
                .iter()
                .find(|field| field.name == alias.native)
                .unwrap();
            let value = representative_value(&field.schema);
            let mut top = base.clone();
            for sibling in binding
                .aliases
                .iter()
                .filter(|sibling| sibling.native == alias.native)
            {
                top.as_object_mut().unwrap().remove(sibling.external);
            }
            top[alias.external] = value.clone();
            assert!(
                normalize_mcp_call(tool, &top).is_ok(),
                "{tool} {} top alias {}: {top}",
                binding.discriminator,
                alias.external
            );
            if binding.tool != McpTool::See {
                let mut nested = base.clone();
                for sibling in binding
                    .aliases
                    .iter()
                    .filter(|sibling| sibling.native == alias.native)
                {
                    nested.as_object_mut().unwrap().remove(sibling.external);
                }
                nested["options"] = json!({alias.external:value});
                assert!(
                    normalize_mcp_call(tool, &nested).is_ok(),
                    "{tool} {} options alias {}: {nested}",
                    binding.discriminator,
                    alias.external
                );
            }
        }
    }
    assert!(normalize_mcp_call(
        "browser.act",
        &json!({"action":"open","launch_options":{"unknown":true}})
    )
    .is_err());
    assert!(normalize_mcp_call(
        "browser.act",
        &json!({"action":"open","options":{"launch_options":{"unknown":true}}})
    )
    .is_err());
    assert!(normalize_mcp_call(
        "browser.command",
        &json!({"command":"pdf","payload":{"path":"/tmp/a.pdf","margin":{"unknown":1}}})
    )
    .is_err());
    for (tool, arguments) in [
        ("browser.state", json!({"op":"session","unknown":true})),
        ("browser.state", json!({"op":"close-all","options":{}})),
        ("browser.vision", json!({"session":""})),
        ("browser.command", json!({"session":"","command":"reload"})),
        (
            "browser.run",
            json!({"session":"","steps":[{"action":"reload"}]}),
        ),
    ] {
        assert!(
            normalize_mcp_call(tool, &arguments).is_err(),
            "{tool} {arguments}"
        );
    }
}

#[test]
fn mcp_session_schema_and_runtime_match_native_profile_safety() {
    let schema = mcp_tools()
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "browser.command")
        .unwrap()["inputSchema"]
        .clone();
    let max = "a".repeat(128);
    let too_long = "a".repeat(129);
    for (session, valid) in [
        ("default", true),
        ("account-1.example", true),
        (max.as_str(), true),
        (too_long.as_str(), false),
        ("../escape", false),
        (".", false),
        ("", false),
    ] {
        let arguments = json!({"session":session,"command":"reload"});
        assert_eq!(
            normalize_mcp_call("browser.command", &arguments).is_ok(),
            valid,
            "runtime {session:?}"
        );
        assert_eq!(
            schema_accepts(&schema, &arguments),
            valid,
            "schema {session:?}"
        );
    }
}

#[test]
fn mcp_normalization_is_strict_and_top_level_wins() {
    let call = normalize_mcp_call(
        "browser.act",
        &json!({"action":"click","selector":"body","options":{"selector":"html","timeout_ms":20}}),
    )
    .unwrap();
    assert_eq!(call.command, Some("click"));
    assert_eq!(call.payload["selector"], "body");
    assert_eq!(call.payload["timeout_ms"], 20);
    assert!(normalize_mcp_call(
        "browser.act",
        &json!({"action":"click","selector":"body","unknown":1})
    )
    .is_err());
    assert!(normalize_mcp_call(
        "browser.act",
        &json!({"action":"click","selector":"body","options":{"unknown":1}})
    )
    .is_err());
    let frame =
        normalize_mcp_call("browser.act", &json!({"action":"frame","selector":"top"})).unwrap();
    assert_eq!(frame.payload, json!({"target":"top"}));
    let find = normalize_mcp_call(
        "browser.see",
        &json!({"view":"find","role":"button","query":"save"}),
    )
    .unwrap();
    assert_eq!(find.payload["kind"], "button");
    let run=normalize_mcp_call("browser.run",&json!({"session":"outer","steps":[{"action":"reload"},{"session":"inner","action":"click","selector":"body"}]})).unwrap();
    assert_eq!(run.run[0].session, "outer");
    assert_eq!(run.run[1].session, "inner");
    assert!(normalize_mcp_call("browser.run", &json!({"steps":[]})).is_err());
    assert!(normalize_mcp_call(
        "browser.run",
        &json!({"steps":vec![json!({"action":"reload"});65]})
    )
    .is_err());
    for tool in ["browser.state", "browser.command"] {
        let start = if tool == "browser.state" {
            json!({"op":"network","action":"start"})
        } else {
            json!({"command":"network","payload":{"action":"start"}})
        };
        assert_eq!(
            normalize_mcp_call(tool, &start).unwrap().payload["capture_bodies"],
            true,
            "{tool} start"
        );
        let get = if tool == "browser.state" {
            json!({"op":"network","action":"get","request":"request-id"})
        } else {
            json!({"command":"network","payload":{"action":"get","request":"request-id"}})
        };
        assert_eq!(
            normalize_mcp_call(tool, &get).unwrap().payload["include_bodies"],
            true,
            "{tool} get"
        );
    }
}

#[test]
fn packed_capture_url_defaults_match_command_and_convenience_surfaces() {
    let canonical = prepare_native_invocation(
        "website-scroll-snapshot",
        &json!({"url":"https://example.test/","path":"/tmp/x.png"}),
    )
    .unwrap()
    .payload;
    let command = normalize_mcp_call(
            "browser.command",
            &json!({"command":"website-scroll-snapshot","payload":{"url":"https://example.test/","path":"/tmp/x.png"}}),
        )
        .unwrap();
    let convenience = normalize_mcp_call(
        "browser.act",
        &json!({"action":"capture","url":"https://example.test/","path":"/tmp/x.png"}),
    )
    .unwrap();
    assert_eq!(command.payload, canonical);
    assert_eq!(convenience.payload, canonical);
    assert_eq!(canonical["initial_wait_ms"], 0);
    assert_eq!(canonical["start_top"], false);
    assert_eq!(canonical["fresh_url_capture"], false);
}

#[test]
fn native_manifest_reports_truthful_surface_counts() {
    let value = manifest();
    assert_eq!(value["nativeSurfaceAvailable"], true);
    assert_eq!(value["toolCount"], 6);
    assert_eq!(value["mcpToolCount"], 6);
    assert_eq!(value["nativeCommandCount"], 61);
}

#[test]
fn integer_domains_match_runtime_without_fallback() {
    let throughput = native_command_spec("network")
        .unwrap()
        .fields
        .iter()
        .find(|field| field.name == "throughput_bytes_per_second")
        .unwrap();
    for (value, valid) in [
        (0, true),
        (1, false),
        (1023, false),
        (1024, true),
        (1_000_000_000, true),
    ] {
        assert_eq!(value_matches(&json!(value), throughput), valid, "{value}");
        assert_eq!(
            schema_accepts(&field_schema(throughput), &json!(value)),
            valid,
            "schema {value}"
        );
    }
    for value in [json!(1e100), json!(-1), json!(9_007_199_254_740_992_f64)] {
        assert!(prepare_native_invocation("scroll", &json!({"amount":value})).is_err());
    }
    for field in ["dx", "dy"] {
        assert!(
            prepare_native_invocation("mouse", &json!({"action":"wheel",(field):1e100})).is_err()
        );
    }
    assert_eq!(json_i64(&json!(1.0)), Some(1));
    assert_eq!(json_u64(&json!(1.0)), Some(1));
    assert_eq!(json_i64(&json!(i64::MIN)), Some(i64::MIN));
    assert_eq!(json_u64(&json!(u64::MAX)), Some(u64::MAX));
    assert_eq!(json_i64(&json!(1e100)), None);
    assert_eq!(json_u64(&json!(1e100)), None);
}

#[test]
fn canonical_bounds_types_defaults_and_known_drift_facts_hold() {
    let field = |command: &str, name: &str| {
        native_command_spec(command)
            .unwrap()
            .fields
            .iter()
            .find(|field| field.name == name)
            .unwrap()
    };
    let scalar = |command: &str, name: &str| scalar_parts(&field(command, name).schema).unwrap();
    assert_eq!(
        scalar("website-scroll-snapshot", "direction").1,
        &["up", "down"]
    );
    assert_eq!(
        scalar("website-scroll-snapshot", "delay_ms").2.maximum,
        Some(30000.0)
    );
    assert_eq!(
        scalar("website-scroll-snapshot", "frame_quality").2.minimum,
        Some(1.0)
    );
    assert_eq!(
        scalar("website-scroll-snapshot", "operation_timeout_seconds")
            .2
            .maximum,
        Some(21600.0)
    );
    assert_eq!(scalar("inspect", "max_nodes").2.maximum, Some(2000.0));
    assert_eq!(
        (
            scalar("inspect", "depth").2.minimum,
            scalar("inspect", "depth").2.maximum
        ),
        (Some(1.0), Some(32.0))
    );
    assert_eq!(scalar("runtime", "limit").2.maximum, Some(512.0));
    assert_eq!(scalar("mouse", "dx").0, ScalarType::Number);
    assert_eq!(scalar("storage", "record").0, ScalarType::Any);
    assert_eq!(scalar("pdf", "orientation").1, &["portrait", "landscape"]);
    assert_eq!(scalar("mouse", "button").1, &["left", "middle", "right"]);
    assert_eq!(
        scalar("dom", "position").1,
        &[
            "beforebegin",
            "afterbegin",
            "beforeend",
            "afterend",
            "append",
            "prepend",
            "before",
            "after"
        ]
    );
    assert!(matches!(
        field("pdf", "margin").schema,
        SchemaNode::Object(_)
    ));
    assert!(matches!(field("pdf", "page").schema, SchemaNode::Object(_)));
    assert!(matches!(
        field("pdf", "pageRanges").schema,
        SchemaNode::Array { .. }
    ));
    assert!(!field_schema(field("eval", "expression"))
        .get("default")
        .is_some());
    assert_eq!(
        field_manifest_schema(field("eval", "expression"))["x-agentfox-defaultState"],
        "none"
    );
}

#[test]
fn every_field_rejects_wrong_type_and_scalar_bound_overflow() {
    for spec in NATIVE_COMMAND_SPECS {
        for field in spec.fields {
            let wrong = match scalar_parts(&field.schema) {
                Some((ScalarType::String, _, _)) => json!(false),
                Some((ScalarType::Boolean, _, _)) => json!("false"),
                Some((ScalarType::Integer, _, _)) => json!(1.5),
                Some((ScalarType::Number, _, _)) => json!("1"),
                Some((ScalarType::Any, _, _)) => continue,
                None if matches!(field.schema, SchemaNode::Array { .. }) => json!({}),
                None if matches!(field.schema, SchemaNode::Object(_)) => json!([]),
                None => continue,
            };
            assert!(
                !value_matches(&wrong, field),
                "{} {} wrong type",
                spec.name,
                field.name
            );
            if let Some((_, _, bounds)) = scalar_parts(&field.schema) {
                if let Some(minimum) = bounds.minimum {
                    assert!(
                        !value_matches(&json!(minimum - 1.0), field),
                        "{} {} below min",
                        spec.name,
                        field.name
                    );
                }
                if let Some(maximum) = bounds.maximum {
                    assert!(
                        !value_matches(&json!(maximum + 1.0), field),
                        "{} {} above max",
                        spec.name,
                        field.name
                    );
                }
            }
        }
    }
}

#[test]
fn native_launch_render_modes_match_schema_and_runtime_domain() {
    for headless in [json!(true), json!(false), json!("virtual")] {
        let payload = json!({"launch_options":{"headless":headless}});
        assert!(
            prepare_native_invocation("open", &payload).is_ok(),
            "{payload}"
        );
    }
    for headless in [json!(null), json!("headed"), json!(0)] {
        let payload = json!({"launch_options":{"headless":headless}});
        assert!(
            prepare_native_invocation("open", &payload).is_err(),
            "{payload}"
        );
    }
    assert!(prepare_native_invocation(
        "open",
        &json!({"launch_options":{"user_data_dir":"/tmp/profile","headless":true}})
    )
    .is_ok());
}

#[test]
fn recursive_nested_contracts_reject_unknown_keys_and_wrong_types() {
    for (command, payload) in [
        ("open", json!({"launch_options":{"unknown":true}})),
        ("open", json!({"launch_options":{"user_data_dir":false}})),
        ("open", json!({"context_options":{"unknown":true}})),
        ("pdf", json!({"path":"/tmp/a.pdf","margin":{"top":"1"}})),
        ("pdf", json!({"path":"/tmp/a.pdf","page":{"depth":1}})),
        (
            "network",
            json!({"action":"http-send","url":"https://example.test","headers":{"x":false}}),
        ),
        ("cookies", json!({"action":"import","cookies":[1]})),
    ] {
        assert!(
            validate_native_payload(command, &payload).is_err(),
            "{command} {payload}"
        );
    }
    assert!(validate_native_payload("pdf", &json!({"path":"/tmp/a.pdf","margin":{"top":0.0},"page":{"width":21.59},"pageRanges":["1-2",3]})).is_ok());
    assert!(validate_native_payload(
        "raw-bidi",
        &json!({"method":"session.status","params":{"extension":{"anything":[1,true,null]}}})
    )
    .is_ok());
    assert!(validate_native_payload("storage", &json!({"area":"indexeddb","action":"put","database":"d","store":"s","record":{"nested":[1,true,null]}})).is_ok());
}

#[test]
fn websocket_launch_options_reach_cli_and_mcp_without_alias_drift() {
    let launch = json!({"engine_transport":"websocket","bidi_port":0});
    let direct = prepare_native_invocation(
        "open",
        &json!({"url":"about:blank","launch_options":launch}),
    )
    .unwrap();
    assert_eq!(direct.payload["launch_options"], launch);

    let mcp = normalize_mcp_call(
        "browser.act",
        &json!({
            "action":"open",
            "url":"about:blank",
            "launch_options":{"engine_transport":"websocket","bidi_port":0}
        }),
    )
    .unwrap();
    assert_eq!(mcp.payload["launch_options"], launch);
}
