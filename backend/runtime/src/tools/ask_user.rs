//! The human-question tool. A worker is never offered it; native and external-engine
//! root runs are, while a person can answer.
use kanto_contracts::providers::wire::ToolDefinition;
use kanto_contracts::runs::questions::{
    AskUser, HandoffTarget, Question, QuestionKind, QuestionOption,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    questions: Vec<Choice>,
    handoff: Option<HandoffTarget>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    question: String,
    header: Option<String>,
    options: Vec<QuestionOption>,
    #[serde(default)]
    multi_select: bool,
}

pub(crate) fn parse(arguments: Value) -> Result<(AskUser, Option<HandoffTarget>), String> {
    let Input { questions, handoff } =
        serde_json::from_value(arguments).map_err(|error| format!("Invalid questions: {error}"))?;
    let input = AskUser {
        questions: questions
            .into_iter()
            .map(|choice| Question {
                question: choice.question,
                header: choice.header,
                options: choice.options,
                multi_select: choice.multi_select,
                kind: QuestionKind::Choice,
                allow_other: true,
            })
            .collect(),
    };
    input.validate_for_ask_user().map_err(str::to_owned)?;
    if handoff.is_some() && input.questions.len() != 1 {
        return Err("A take-control request needs one question.".into());
    }
    Ok((input, handoff))
}

pub(crate) fn definition() -> ToolDefinition {
    super::registry::tool("ask_user",
        "Ask the user only when blocked on a decision that is theirs to make. Offer two to four clear options per question. The user may always type their own answer. This tool waits for their reply; do not ask for decisions you can reasonably make yourself. If the person needs to take over the browser or desktop, set handoff and ask one question with choices to confirm that they finished or cannot continue. Do not ask for their credentials.",
        json!({"type":"object","additionalProperties":false,"required":["questions"],"properties":{
            "handoff":{"type":"string","enum":["browser","desktop"]},
            "questions":{"type":"array","minItems":1,"maxItems":4,"items":{
                "type":"object","additionalProperties":false,"required":["question","options"],"properties":{
                    "question":{"type":"string","minLength":1},"header":{"type":"string","maxLength":12},
                    "multi_select":{"type":"boolean","default":false},
                    "options":{"type":"array","minItems":2,"maxItems":4,"items":{
                        "type":"object","additionalProperties":false,"required":["label"],"properties":{
                            "label":{"type":"string","minLength":1},"description":{"type":"string"}
                        }
                    }}
                }
            }}
        }}))
}
