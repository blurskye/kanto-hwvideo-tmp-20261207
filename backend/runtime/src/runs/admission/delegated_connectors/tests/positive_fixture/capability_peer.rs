//! Disposable configured catalog + actual compatible tool frames.
//! Catalog evidence is checked after the real decoder, not patched into Model.
use crate::{
    providers::{Model, ModelProtocol},
    runs::coordinator,
};
use serde_json::{json, Value};

pub(super) fn descriptor(model: &str) -> Value {
    json!({"id":model,"limit":{"context":100000,"output":1000},
        "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false,
        "capabilities":{"supports":{"tool_choice":true}}})
}

pub(crate) async fn assert_catalog(
    context: &coordinator::RunContext<'_>,
    model: &str,
    account: &str,
) {
    let runtimes =
        coordinator::resolve_runtimes(context, "owner", Some("custom"), Some(model), Some(account))
            .await
            .unwrap();
    assert_eq!(runtimes.len(), 1);
    assert_eq!(runtimes[0].model_ids, [model]);
    assert_eq!(runtimes[0].accounts.len(), 1);
    assert_eq!(runtimes[0].accounts[0].id, account);
    let decoded = runtimes[0].models.iter().find(|m| m.id == model).unwrap();
    assert_decoded(decoded, true);
}

pub(crate) fn assert_decoded(model: &Model, forced: bool) {
    assert_eq!(model.protocol, ModelProtocol::OpenAiCompatible);
    assert_eq!(model.capabilities.context_window.value(), Some(&100000));
    assert!(
        model.capabilities.max_input_tokens.value().is_none(),
        "do not invent a separate known input ceiling"
    );
    assert_eq!(model.capabilities.max_output_tokens.value(), Some(&1000));
    assert_eq!(
        model.capabilities.input_modalities.value().unwrap(),
        &["text"]
    );
    assert_eq!(
        model.capabilities.output_modalities.value().unwrap(),
        &["text"]
    );
    assert_eq!(model.supports_forced_tool_choice, forced);
    assert_eq!(model.metadata["tool_call"], true);
    assert!(!model.capabilities.reasoning.value().unwrap().supported);
    assert!(model.capabilities.speed.value().is_none());
    let bound = crate::providers::pools::direct_reservation_ceilings(model, None).unwrap();
    assert_eq!(
        (bound.input, bound.output, bound.total().unwrap()),
        (100000, 1000, 101000)
    );
}

pub(super) fn tool_or_answer(input: &Value) -> String {
    let messages = input["messages"].as_array().unwrap();
    if messages
        .iter()
        .any(|m| m["role"] == "user" && m["content"] == "ORIGINAL_CAPABILITY_EOF")
    {
        return format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{"content":"original partial 雪\r\n"},"finish_reason":null}]})
        );
    }
    // One content event per frame, as many as the prompt asks for: more than a
    // bounded reader queue holds.
    let many = messages
        .iter()
        .filter(|m| m["role"] == "user")
        .find_map(|m| {
            m["content"]
                .as_str()?
                .strip_prefix("ORIGINAL_MANY_EVENTS ")?
                .parse::<usize>()
                .ok()
        });
    if let Some(count) = many {
        let frames: String = (0..count)
            .map(|n| json!({"choices":[{"index":0,"delta":{"content":format!("{n};")},"finish_reason":null}]}))
            .map(|frame| format!("data: {frame}\n\n"))
            .collect();
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        return format!("{frames}data: {finish}\n\ndata: [DONE]\n\n");
    }
    if let Some(reply) = memory_script(messages) {
        return reply;
    }
    let forced = match &input["tool_choice"] {
        Value::Null => None,
        Value::String(choice) if choice == "auto" || choice == "none" => None,
        Value::String(choice) if choice == "required" => Some("file_read"),
        Value::Object(_) => {
            assert_eq!(input["tool_choice"]["type"], "function");
            Some(
                input
                    .pointer("/tool_choice/function/name")
                    .and_then(Value::as_str)
                    .unwrap(),
            )
        }
        _ => panic!("fixture received an unimplemented tool-choice shape"),
    };
    let returned_tool = messages.iter().any(|m| m["role"] == "tool");
    let ordinary_read = !returned_tool
        && messages.iter().any(|m| {
            m["role"] == "user"
                && m["content"] == "Read the original fixture allowed.txt through a tool."
        });
    let project_write = !returned_tool
        && messages.iter().any(|m| {
            m["role"] == "user" && m["content"] == "Write the project-message fixture file."
        });
    // Named/required choice is a constraint on THIS response, even with tool
    // history. Unknown names cannot get a fabricated empty argument object.
    if let Some(name) = forced
        .or(ordinary_read.then_some("file_read"))
        .or(project_write.then_some("file_write"))
    {
        let arguments = match name {
            "file_read" => json!({"path":"allowed.txt"}),
            "file_write" if project_write => {
                json!({"path":"allowed.txt","content":"written by the destination agent"})
            }
            _ => panic!("unimplemented fixture tool assignment: {name}"),
        };
        assert!(input["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t.pointer("/function/name").and_then(Value::as_str) == Some(name)));
        let call = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"original-tool","type":"function",
            "function":{"name":name,"arguments":arguments.to_string()}}]},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        return format!("data: {call}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    }
    let text = if messages
        .iter()
        .any(|m| m["role"] == "user" && m["content"] == "CONNECTOR_PLAIN_REPLY")
    {
        "  *original answer 雪* <b>plain</b>\r\n"
    } else {
        "original answer 雪\r\n"
    };
    let delta = json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}

/// The memory conversation of a connector bot: one message saves a fact, a later
/// one asks for it. What the model says depends on what the tool returned.
fn memory_script(messages: &[Value]) -> Option<String> {
    // The runtime context arrives as a user message too, so look for the prompts.
    let last = messages.iter().rposition(|m| {
        m["role"] == "user"
            && matches!(
                m["content"].as_str(),
                Some("REMEMBER my favorite color is teal" | "What is my favorite color?")
            )
    })?;
    let prompt = messages[last]["content"].as_str()?;
    let result = messages[last..]
        .iter()
        .find(|m| m["role"] == "tool")
        .and_then(|m| m["content"].as_str());
    let tool = |id: &str, arguments: Value| {
        let call = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":id,"type":"function",
            "function":{"name":"memory","arguments":arguments.to_string()}}]},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        format!("data: {call}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
    };
    let say = |text: &str| {
        let delta = json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
    };
    match (prompt, result) {
        ("REMEMBER my favorite color is teal", None) => Some(tool(
            "memory-save",
            json!({"operation":"save","title":"Favorite color","folder":"","kind":"preference","content":"The favorite color is teal."}),
        )),
        ("REMEMBER my favorite color is teal", Some(_)) => Some(say("Saved that.")),
        ("What is my favorite color?", None) => Some(tool(
            "memory-search",
            json!({"operation":"search","query":"color"}),
        )),
        ("What is my favorite color?", Some(found)) => Some(say(if found.contains("crimson") {
            "Leaked the owner's memory."
        } else if found.contains("teal") {
            "Your favorite color is teal."
        } else {
            "I do not know your favorite color."
        })),
        _ => None,
    }
}
