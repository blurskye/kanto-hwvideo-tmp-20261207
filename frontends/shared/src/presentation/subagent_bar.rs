//! Shared labels, ordering and navigation for the subagents above the composer.
use kanto_contracts::runs::{workers::WorkerTree, RunLifecycleState};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarAgent {
    pub run_id: String,
    pub chat_id: i64,
    pub name: String,
    pub task: String,
    pub live: bool,
}

pub fn bar_agents(tree: &WorkerTree) -> Vec<BarAgent> {
    let workers = tree.workers.iter().rev().filter(|worker| worker.depth == 1);
    let live_roots: HashSet<&str> = workers
        .clone()
        .filter(|worker| worker.status.is_active())
        .map(|worker| worker.root_run_id.as_str())
        .collect();
    let mut seen = HashSet::new();
    workers
        .clone()
        .filter(|worker| worker.status.is_active())
        .chain(workers.filter(|worker| !worker.status.is_active()))
        .filter(|worker| seen.insert(worker.chat_id))
        .filter(|worker| {
            worker.status.is_active()
                || (worker.status == RunLifecycleState::Completed
                    && live_roots.contains(worker.root_run_id.as_str()))
        })
        .map(|worker| BarAgent {
            run_id: worker.run_id.clone(),
            chat_id: worker.chat_id,
            name: worker.name.clone(),
            task: worker
                .assignment
                .lines()
                .find(|line| !line.trim().is_empty())
                .map_or_else(String::new, |line| {
                    line.split_whitespace().collect::<Vec<_>>().join(" ")
                }),
            live: worker.status.is_active(),
        })
        .collect()
}

pub fn bar_label(agents: &[BarAgent], viewing: Option<&BarAgent>) -> String {
    if let Some(agent) = viewing {
        return format!("Talking to {}", agent.name);
    }
    if let [agent] = agents {
        return format!("{} · {}", agent.name, agent.task);
    }
    let count = agents.len();
    let done = agents.iter().filter(|agent| !agent.live).count();
    if done == 0 {
        format!("{count} subagents")
    } else {
        format!("{count} subagents · {done} done")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMove {
    Next,
    Previous,
    Main,
}

pub fn next_agent(agents: &[BarAgent], current: Option<i64>, step: AgentMove) -> Option<i64> {
    if agents.is_empty() || step == AgentMove::Main {
        return None;
    }
    // The main chat comes before the workers; a stale selection counts as main.
    let at = current
        .and_then(|chat| agents.iter().position(|agent| agent.chat_id == chat))
        .map_or(0, |index| index + 1);
    let next = match step {
        AgentMove::Next => (at + 1) % (agents.len() + 1),
        AgentMove::Previous => at.checked_sub(1).unwrap_or(agents.len()),
        AgentMove::Main => return None,
    };
    next.checked_sub(1).map(|index| agents[index].chat_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::{workers::Worker, RunLifecycleState::*, RunPhase};

    #[test]
    fn bar_shows_live_workers_then_completed_peers_until_all_finish() {
        let worker = |chat_id: i64, root: &str, depth, status: RunLifecycleState| Worker {
            run_id: chat_id.to_string(),
            root_run_id: root.into(),
            chat_id,
            parent_run_id: Some(root.into()),
            depth,
            agent_id: None,
            name: "Sisyphus".into(),
            bot_id: None,
            provider_id: None,
            model_id: None,
            status,
            phase: if status.is_active() {
                RunPhase::Queued
            } else {
                RunPhase::Terminal
            },
            created_at: None,
            started_at: None,
            ended_at: None,
            assignment: "\n \t\n  Compare   the source\t evidence\nAnother line".into(),
            assignment_truncated: false,
            error: None,
        };
        let mut tree = WorkerTree {
            workers: vec![
                worker(1, "older", 1, Completed),
                worker(2, "root", 1, Completed),
                Worker {
                    run_id: "old-3".into(),
                    ..worker(3, "root", 1, Completed)
                },
                worker(3, "root", 1, Running),
                worker(4, "root", 1, Queued),
                worker(5, "root", 2, Running),
                worker(6, "root", 1, Failed),
            ],
            ..WorkerTree::default()
        };
        let agents = bar_agents(&tree);
        let order = agents
            .iter()
            .map(|a| (a.chat_id, a.live))
            .collect::<Vec<_>>();
        assert_eq!(order, [(4, true), (3, true), (2, false)]);
        assert_eq!(agents[1].run_id, "3");
        assert_eq!(next_agent(&agents, Some(3), AgentMove::Next), Some(2));
        assert_eq!(next_agent(&agents, Some(2), AgentMove::Next), None);
        assert_eq!(bar_label(&agents, None), "3 subagents · 1 done");
        assert_eq!(bar_label(&agents[..2], None), "2 subagents");
        assert_eq!(
            bar_label(&agents[..1], None),
            "Sisyphus · Compare the source evidence"
        );
        assert_eq!(bar_label(&agents, agents.first()), "Talking to Sisyphus");
        for worker in &mut tree.workers {
            worker.status = Completed;
        }
        assert!(bar_agents(&tree).is_empty());
    }

    #[test]
    fn agent_switching_wraps_through_main_in_both_directions() {
        use AgentMove::*;
        let agent = |chat_id: i64| BarAgent {
            run_id: chat_id.to_string(),
            chat_id,
            name: String::new(),
            task: String::new(),
            live: true,
        };
        let agents = [agent(11), agent(12)];
        assert_eq!(next_agent(&agents, None, Next), Some(11));
        assert_eq!(next_agent(&agents, Some(11), Next), Some(12));
        assert_eq!(next_agent(&agents, Some(12), Next), None);
        assert_eq!(next_agent(&agents, None, Previous), Some(12));
        assert_eq!(next_agent(&agents, Some(12), Previous), Some(11));
        assert_eq!(next_agent(&agents, Some(11), Previous), None);
        assert_eq!(next_agent(&agents, Some(12), Main), None);
        assert_eq!(next_agent(&agents, Some(99), Next), Some(11));
        assert_eq!(next_agent(&[], Some(99), Previous), None);
    }
}
