//! Dashboard rows retain the connection that supplied them.
#[cfg(test)]
mod tests;

use crate::{live::PairedMachines, session::Session};
use futures_util::{stream, StreamExt};
use kanto_client::{
    bots::BotConnection,
    configuration::ConfigurationConnection,
    conversations::ConversationConnection,
    machines::MachinesConnection,
    projects::ProjectConnection,
    providers::usage_reporting::{DailyProviderCostsConnection, UsageReportingConnection},
    runs::RunHistoryConnection,
    schedules::SchedulesConnection,
};
use kanto_contracts::{
    bots::Bot,
    configuration::{Configuration, StoredAgent},
    conversations::sessions::StoredProject,
    providers::usage::reporting::{AccountUsage, DailyProviderCostQuery, DailyProviderCosts},
    runs::history::{RunListRequest, RunRecord},
    schedules::ScheduleView,
};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    time::Duration,
};
use tokio::{
    sync::mpsc::Sender,
    time::{timeout_at, Instant},
};

pub(super) const LOCAL: &str = "local";
const LOAD_TIME: Duration = Duration::from_secs(12);
const MAX_ROWS: usize = 2_000;

pub(super) struct Running {
    pub record: RunRecord,
    pub name: String,
    pub session: Session,
    pub machine: String,
    pub machine_name: String,
}
pub(super) struct Scheduled {
    pub schedule: ScheduleView,
    pub project: Option<String>,
    pub session: Session,
    pub machine: String,
}
pub(super) struct History {
    pub bot: Option<(String, crate::avatar::Look)>,
    pub record: RunRecord,
    pub session: Session,
    pub machine: String,
}
pub(super) struct Machine {
    pub id: String,
    pub name: String,
}
/// A machine's provider accounts and its last seven days of cost. A failed read keeps the last.
#[derive(Default)]
pub(super) struct MachineUsage {
    pub accounts: Vec<AccountUsage>,
    pub costs: Option<DailyProviderCosts>,
}
#[derive(Default)]
pub(super) struct Listing {
    directories: HashMap<String, HashMap<String, i64>>,
    pub bots: HashMap<String, Vec<Bot>>,
    pub agents: HashMap<String, Vec<StoredAgent>>,
    pub runs: Vec<Running>,
    pub finished: Vec<Running>,
    pub projects_by_machine: HashMap<String, Vec<StoredProject>>,
    pub schedules: Vec<Scheduled>,
    pub failed: HashSet<String>,
    pub machines: Vec<Machine>,
    pub history: Vec<History>,
    pub history_ready: bool,
    /// The connection each machine's rows came from.
    pub sessions: HashMap<String, Session>,
    pub usage: HashMap<String, MachineUsage>,
    incomplete: HashSet<String>,
    active_incomplete: HashSet<String>,
    machines_known: bool,
    inventory_checked: bool,
    order: Vec<String>,
    pub loopback: Option<String>,
}

pub(super) struct MachineRead {
    session: Session,
    fallback_name: String,
    from: i64,
    to: i64,
    configuration: Option<Configuration>,
    bots: Option<Vec<Bot>>,
    projects: Option<Vec<StoredProject>>,
    directories: Option<Vec<kanto_contracts::projects::ProjectDirectory>>,
    schedules: (Vec<ScheduleView>, bool),
    history: (Vec<RunRecord>, bool),
    active: (Vec<RunRecord>, bool),
}

pub(super) enum Update {
    Inventory(Vec<String>, Option<String>),
    Machine(String, Option<Box<MachineRead>>),
    Done(Option<HashSet<String>>),
}

impl Listing {
    pub(super) fn apply(&mut self, update: Update) {
        match update {
            Update::Inventory(order, loopback) => {
                self.order = order;
                if let Some(id) = &loopback {
                    self.retain_machines(|key| key != id);
                }
                self.loopback = loopback;
            }
            Update::Machine(id, Some(rows)) => {
                self.update_machine(id, *rows);
            }
            Update::Machine(id, None) => {
                self.failed.insert(id);
            }
            Update::Done(machines) => {
                self.inventory_checked = true;
                self.machines_known = machines.is_some();
                if let Some(machines) = machines {
                    self.retain_machines(|id| machines.contains(id));
                }
            }
        }
        self.machines.sort_by_key(|machine| {
            self.order
                .iter()
                .position(|id| *id == machine.id)
                .unwrap_or(usize::MAX)
        });
        self.history_ready =
            self.machines_known && self.failed.is_empty() && self.incomplete.is_empty();
    }

    /// A machine's project directories and the projects they belong to.
    pub(super) fn directory_projects(&self, machine: &str) -> impl Iterator<Item = (&str, i64)> {
        self.directories
            .get(machine)
            .into_iter()
            .flatten()
            .map(|(directory, project)| (directory.as_str(), *project))
    }

    pub(super) fn set_usage(
        &mut self,
        machine: &str,
        accounts: Option<Vec<AccountUsage>>,
        costs: Option<DailyProviderCosts>,
    ) {
        if !self.sessions.contains_key(machine) {
            return;
        }
        let usage = self.usage.entry(machine.to_owned()).or_default();
        if let Some(accounts) = accounts {
            usage.accounts = accounts;
        }
        if costs.is_some() {
            usage.costs = costs;
        }
    }

    pub(super) fn project_title(&self, machine: &str, project: i64) -> Option<&str> {
        self.projects_by_machine
            .get(machine)?
            .iter()
            .find(|p| p.id == project)
            .map(|p| p.title.as_str())
    }

    pub(super) fn incomplete(&self) -> bool {
        !self.failed.is_empty()
            || !self.incomplete.is_empty()
            || self.inventory_checked && !self.machines_known
    }

    pub(super) fn running_ready(&self) -> bool {
        self.machines_known
            && self.failed.is_empty()
            && self.active_incomplete.is_empty()
            && self
                .order
                .iter()
                .all(|id| self.machines.iter().any(|machine| &machine.id == id))
    }

    fn update_machine(&mut self, id: String, rows: MachineRead) {
        let MachineRead {
            session,
            fallback_name,
            from,
            to,
            configuration,
            bots,
            projects,
            directories,
            schedules: (mut schedules, schedules_complete),
            history: (mut history, history_complete),
            active: (mut active, active_complete),
        } = rows;
        self.failed.remove(&id);
        self.sessions.insert(id.clone(), session.clone());
        if configuration.is_some()
            && bots.is_some()
            && projects.is_some()
            && directories.is_some()
            && schedules_complete
            && history_complete
            && active_complete
        {
            self.incomplete.remove(&id);
        } else {
            self.incomplete.insert(id.clone());
        }
        if active_complete {
            self.active_incomplete.remove(&id);
        } else {
            self.active_incomplete.insert(id.clone());
        }

        let name = match configuration {
            Some(configuration) => {
                self.agents.insert(id.clone(), configuration.agents);
                configuration
                    .machine_name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(fallback_name)
            }
            None => self
                .machines
                .iter()
                .find(|machine| machine.id == id)
                .map(|machine| machine.name.clone())
                .unwrap_or(fallback_name),
        };
        if let Some(machine) = self.machines.iter_mut().find(|machine| machine.id == id) {
            machine.name = name.clone();
        } else {
            self.machines.push(Machine {
                id: id.clone(),
                name: name.clone(),
            });
        }
        if let Some(bots) = bots {
            self.bots.insert(id.clone(), bots);
        }
        if let Some(projects) = projects {
            self.projects_by_machine.insert(id.clone(), projects);
        }

        if let Some(directories) = directories {
            self.directories.insert(
                id.clone(),
                directories
                    .into_iter()
                    .filter_map(|directory| Some((directory.id, directory.record_id?)))
                    .collect(),
            );
        }

        if !active_complete {
            let edge = active
                .last()
                .map(|run| (run.created_at, run.run_id.clone()));
            // A terminal observation is enough to discard a cached active row.
            let settled: HashSet<_> = history
                .iter()
                .filter(|run| !run.status.is_active())
                .map(|run| run.run_id.as_str())
                .collect();
            merge_rows(
                &mut active,
                self.runs
                    .iter()
                    .filter(|row| {
                        row.machine == id
                            && older_than(&row.record, edge.as_ref())
                            && !settled.contains(row.record.run_id.as_str())
                    })
                    .map(|row| &row.record),
                |run| &run.run_id,
            );
        }
        if !history_complete {
            let edge = history
                .last()
                .map(|run| (run.created_at, run.run_id.clone()));
            merge_rows(
                &mut history,
                self.history
                    .iter()
                    .filter(|row| {
                        row.machine == id
                            && older_than(&row.record, edge.as_ref())
                            && row.record.created_at < to
                            && row.record.settled_at.is_none_or(|at| at >= from)
                    })
                    .map(|row| &row.record),
                |run| &run.run_id,
            );
        }
        if !schedules_complete {
            let edge = schedules.last().map(|schedule| schedule.id.clone());
            merge_rows(
                &mut schedules,
                self.schedules
                    .iter()
                    .filter(|row| {
                        row.machine == id
                            && edge.as_ref().is_none_or(|edge| &row.schedule.id > edge)
                    })
                    .map(|row| &row.schedule),
                |schedule| &schedule.id,
            );
        }

        self.runs.retain(|row| row.machine != id);
        self.finished.retain(|row| row.machine != id);
        self.history.retain(|row| row.machine != id);
        self.schedules.retain(|row| row.machine != id);

        let projects = self
            .projects_by_machine
            .get(&id)
            .map_or(&[][..], Vec::as_slice);
        let agents = self.agents.get(&id).map_or(&[][..], Vec::as_slice);
        let bots = self.bots.get(&id).map_or(&[][..], Vec::as_slice);
        let agent_for = |record: &RunRecord| {
            record.agent_name.clone().unwrap_or_else(|| {
                agents
                    .iter()
                    .find(|agent| Some(&agent.id) == record.agent_id.as_ref())
                    .map(|agent| agent.name.clone())
                    .unwrap_or_default()
            })
        };
        let bot_for = |record: &RunRecord| {
            bots.iter()
                .find(|bot| Some(&bot.id) == record.bot_id.as_ref())
        };
        let running = |record: RunRecord| Running {
            name: bot_for(&record).map_or_else(|| agent_for(&record), |bot| bot.name.clone()),
            record,
            session: session.clone(),
            machine: id.clone(),
            machine_name: name.clone(),
        };
        self.runs.extend(active.into_iter().map(&running));
        for record in history {
            if !record.status.is_active() {
                self.finished.push(running(record.clone()));
            }
            self.history.push(History {
                bot: bot_for(&record).map(|bot| (bot.name.clone(), crate::avatar::Look::of(bot))),
                record,
                session: session.clone(),
                machine: id.clone(),
            });
        }
        let directories = self.directories.get(&id);
        self.schedules.extend(schedules.into_iter().map(|schedule| {
            Scheduled {
                project: schedule
                    .definition
                    .project_directory_id
                    .as_deref()
                    .and_then(|directory| directories?.get(directory).copied())
                    .and_then(|record| projects.iter().find(|project| project.id == record))
                    .map(|project| project.title.clone()),
                schedule,
                session: session.clone(),
                machine: id.clone(),
            }
        }));
    }

    fn retain_machines(&mut self, keep: impl Fn(&str) -> bool) {
        self.directories.retain(|id, _| keep(id));
        self.bots.retain(|id, _| keep(id));
        self.agents.retain(|id, _| keep(id));
        self.runs.retain(|row| keep(&row.machine));
        self.finished.retain(|row| keep(&row.machine));
        self.projects_by_machine.retain(|id, _| keep(id));
        self.schedules.retain(|row| keep(&row.machine));
        self.machines.retain(|machine| keep(&machine.id));
        self.history.retain(|row| keep(&row.machine));
        self.sessions.retain(|id, _| keep(id));
        self.usage.retain(|id, _| keep(id));
        self.failed.retain(|id| keep(id));
        self.incomplete.retain(|id| keep(id));
        self.active_incomplete.retain(|id| keep(id));
    }
}

fn older_than(run: &RunRecord, edge: Option<&(i64, String)>) -> bool {
    edge.is_none_or(|(created, id)| (run.created_at, &run.run_id) < (*created, id))
}

fn merge_rows<'a, T: Clone + 'a>(
    fresh: &mut Vec<T>,
    cached: impl Iterator<Item = &'a T>,
    id: impl Fn(&T) -> &str,
) {
    let seen: HashSet<_> = fresh.iter().map(|row| id(row).to_owned()).collect();
    // Keep unread rows without growing the snapshot indefinitely across partial refreshes.
    let room = (2 * MAX_ROWS).saturating_sub(fresh.len());
    fresh.extend(
        cached
            .filter(|row| !seen.contains(id(row)))
            .take(room)
            .cloned(),
    );
}

pub(super) async fn load(
    session: Session,
    paired_machines: PairedMachines,
    from: i64,
    to: i64,
    updates: Sender<Update>,
) {
    let deadline = Instant::now() + LOAD_TIME;
    let mut saved = paired_machines();
    let mut loopback = None;
    if let (Some(saved), Some(principal)) = (&mut saved, session.connection.local_principal()) {
        if saved
            .iter()
            .any(|machine| machine.profile.user_id == principal)
        {
            // This connection is bound to the private socket and the verified account.
            let discovery_end = deadline.min(Instant::now() + Duration::from_secs(1));
            if let Ok(Ok(local)) =
                timeout_at(discovery_end, session.connection.machine_connection_info()).await
            {
                saved.retain(|machine| {
                    if machine.profile.endpoint_id == local.endpoint_id
                        && machine.profile.user_id == principal
                    {
                        loopback = Some(machine.profile.id.clone());
                        false
                    } else {
                        true
                    }
                });
            }
        }
    }
    let saved = saved.map(|machines| {
        machines
            .into_iter()
            .map(|machine| (machine.profile.id, machine.profile.label))
            .collect()
    });
    load_sources(
        session,
        saved,
        |id| async move { Session::paired(&id).await },
        (from, to),
        deadline,
        loopback,
        updates,
    )
    .await;
}

async fn load_sources<F>(
    local: Session,
    saved: Option<Vec<(String, String)>>,
    open_paired: impl Fn(String) -> F,
    (from, to): (i64, i64),
    deadline: Instant,
    loopback: Option<String>,
    updates: Sender<Update>,
) where
    F: Future<Output = Result<Session, String>>,
{
    let known = saved.is_some();
    let mut reads = vec![(LOCAL.to_owned(), "This computer".to_owned(), false)];
    reads.extend(
        saved
            .into_iter()
            .flatten()
            .map(|(id, name)| (id, name, true)),
    );
    let order: Vec<_> = reads.iter().map(|(id, _, _)| id.clone()).collect();
    let inventory = known.then(|| order.iter().cloned().collect());
    if updates
        .send(Update::Inventory(order, loopback))
        .await
        .is_err()
    {
        return;
    }
    let mut reads = stream::iter(reads)
        .map(|(id, name, paired)| {
            let open = paired.then(|| open_paired(id.clone()));
            let local = local.clone();
            async move {
                if Instant::now() >= deadline {
                    return Update::Machine(id, None);
                }
                let session = match open {
                    Some(open) => timeout_at(deadline, open).await.ok().and_then(Result::ok),
                    None => Some(local),
                };
                let rows = match session {
                    Some(session) => Some(Box::new(
                        load_machine(session, name, from, to, deadline).await,
                    )),
                    None => None,
                };
                Update::Machine(id, rows)
            }
        })
        .buffer_unordered(4);
    while let Some(update) = reads.next().await {
        if updates.send(update).await.is_err() {
            return;
        }
    }
    let _ = updates.send(Update::Done(inventory)).await;
}

async fn load_machine(
    session: Session,
    fallback_name: String,
    from: i64,
    to: i64,
    deadline: Instant,
) -> MachineRead {
    let connection = &session.connection;
    let (configuration, bots, projects, directories, schedules, history, active) = tokio::join!(
        timeout_at(deadline, connection.load_configuration()),
        timeout_at(deadline, connection.bots()),
        timeout_at(deadline, connection.list_projects()),
        timeout_at(deadline, connection.projects()),
        load_schedules(&session, deadline),
        load_history(&session, from, to, false, deadline),
        load_history(&session, 0, to, true, deadline),
    );
    MachineRead {
        session,
        fallback_name,
        from,
        to,
        configuration: configuration.ok().and_then(Result::ok),
        bots: bots.ok().and_then(Result::ok),
        projects: projects.ok().and_then(Result::ok),
        directories: directories.ok().and_then(Result::ok),
        schedules,
        history,
        active,
    }
}

/// One machine's usage, read on its own so a slow or old machine never holds up its runs.
pub(super) async fn load_usage(
    session: Session,
    query: DailyProviderCostQuery,
) -> (Option<Vec<AccountUsage>>, Option<DailyProviderCosts>) {
    let deadline = Instant::now() + LOAD_TIME;
    let connection = &session.connection;
    let (accounts, costs) = tokio::join!(
        timeout_at(deadline, connection.usage_accounts()),
        timeout_at(deadline, connection.daily_provider_costs(query)),
    );
    (
        accounts.ok().and_then(Result::ok),
        costs.ok().and_then(Result::ok),
    )
}

async fn load_schedules(session: &Session, deadline: Instant) -> (Vec<ScheduleView>, bool) {
    let mut rows = Vec::new();
    let mut after = None;
    loop {
        let Ok(Ok(page)) = timeout_at(deadline, session.connection.list_schedules(after)).await
        else {
            return (rows, false);
        };
        let available = MAX_ROWS - rows.len();
        let overflow = page.schedules.len() > available;
        rows.extend(page.schedules.into_iter().take(available));
        after = page.next_after;
        if after.is_none() {
            return (rows, !overflow);
        }
        if rows.len() == MAX_ROWS {
            return (rows, false);
        }
    }
}

async fn load_history(
    session: &Session,
    from: i64,
    to: i64,
    active_only: bool,
    deadline: Instant,
) -> (Vec<RunRecord>, bool) {
    let mut rows = Vec::new();
    let mut before = None;
    loop {
        let request = RunListRequest {
            from,
            to,
            before,
            limit: 200,
            active_only,
        };
        let Ok(Ok(page)) = timeout_at(deadline, session.connection.list_runs(request)).await else {
            return (rows, false);
        };
        let available = MAX_ROWS - rows.len();
        let overflow = page.runs.len() > available;
        rows.extend(page.runs.into_iter().take(available));
        before = page.next_before;
        if before.is_none() {
            return (rows, !overflow);
        }
        if rows.len() == MAX_ROWS {
            return (rows, false);
        }
    }
}
