use kanto_contracts::conversations::ChatGoal;

pub(crate) fn render(goal: &ChatGoal) -> String {
    match goal.value.as_deref() {
        Some(value) => format!(
            "Goal · chat {} · version {}\n{value}\nApplies to new runs.",
            goal.chat_id, goal.revision
        ),
        None => format!("Chat {} has no goal set.", goal.chat_id),
    }
}
