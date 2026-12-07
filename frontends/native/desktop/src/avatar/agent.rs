//! How an agent is named in a row. Agents have no face: only bots get pictures.

use kanto_contracts::configuration::StoredAgent;

pub(crate) fn profile<'a>(
    agents: &'a [StoredAgent],
    id: Option<&str>,
    name: &str,
) -> Option<&'a StoredAgent> {
    id.and_then(|id| agents.iter().find(|agent| agent.id == id))
        .or_else(|| agents.iter().find(|agent| agent.name == name))
}

pub(crate) fn label(name: &str, task: &str) -> String {
    let first = task
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut short: String = first.chars().take(120).collect();
    if first.chars().count() > 120 {
        short.push('…');
    }
    match (name.is_empty(), short.is_empty()) {
        (false, false) => format!("{name} · {short}"),
        (false, true) => name.to_owned(),
        (true, _) => short,
    }
}

#[test]
fn labels_name_the_agent_then_its_task() {
    assert_eq!(
        label("Vega", "\n Check the tests\nmore"),
        "Vega · Check the tests"
    );
    assert_eq!(label("", "Check the tests"), "Check the tests");
}
