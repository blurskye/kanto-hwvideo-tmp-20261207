//! The Schedules page's calls: the machine's scheduled runs, pausing and resuming one, and
//! removing one. Creation uses the daemon's schedule validation and time resolution.

use crate::api::{ScheduleListPage, ScheduleRow, ScheduleWorkflowRow, ScheduleZones};
use crate::machines::{self, describe};
use kanto_client::{
    projects::ProjectConnection, schedules::SchedulesConnection, workflows::WorkflowsConnection,
};
use kanto_contracts::{
    projects::ProjectDirectory,
    schedules::{
        DecideScheduleOccurrence, OccurrenceState, PauseSchedule, RunScheduleNow, ScheduleDecision,
        ScheduleMutation, ScheduleView,
    },
};

/// Saves a schedule and answers it as the machine saved it.
pub(crate) async fn save(machine_id: String, request: String) -> Result<ScheduleRow, String> {
    let request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    let connection = machines::connection(&machine_id)?;
    let saved = connection.save_schedule(request).await.map_err(describe)?;
    let directories = connection.projects().await.map_err(describe)?;
    row_of(saved, &directories)
}

/// A schedule as the phone lists it, with its project matched to a saved one.
fn row_of(schedule: ScheduleView, directories: &[ProjectDirectory]) -> Result<ScheduleRow, String> {
    let definition = serde_json::to_string(&schedule.definition).map_err(|e| e.to_string())?;
    let needs_approval = schedule
        .last
        .as_ref()
        .is_some_and(|last| last.state == OccurrenceState::PendingConfirmation);
    Ok(ScheduleRow {
        project_id: schedule
            .definition
            .project_directory_id
            .as_ref()
            .and_then(|id| directories.iter().find(|directory| &directory.id == id))
            .and_then(|directory| directory.record_id),
        id: schedule.id,
        revision: schedule.revision,
        name: schedule.definition.name,
        paused: schedule.definition.paused,
        next_at: schedule.next_at,
        support_reason: schedule.support_reason,
        bot_id: schedule.definition.bot_id,
        definition,
        needs_approval,
    })
}

pub(crate) async fn resolve_time(machine_id: String, request: String) -> Result<String, String> {
    let request = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    let resolved = machines::connection(&machine_id)?
        .resolve_schedule_time(request)
        .await
        .map_err(describe)?;
    serde_json::to_string(&resolved).map_err(|e| e.to_string())
}

/// The first part of a zone name the time sheet lists, as the browser's own
/// zone list has them; links such as `US/Eastern` and `Etc/GMT+5` stay out.
const ZONE_REGIONS: [&str; 10] = [
    "Africa",
    "America",
    "Antarctica",
    "Arctic",
    "Asia",
    "Atlantic",
    "Australia",
    "Europe",
    "Indian",
    "Pacific",
];

/// The time zones a schedule can run in, by IANA name, and this phone's own
/// zone when it is one of them. The machine reads the same names.
pub(crate) fn time_zones() -> ScheduleZones {
    let zones: Vec<String> = chrono_tz::TZ_VARIANTS
        .iter()
        .map(|zone| zone.name())
        .filter(|name| {
            name.split_once('/')
                .is_some_and(|(region, _)| ZONE_REGIONS.contains(&region))
        })
        .map(str::to_owned)
        .collect();
    let local = iana_time_zone::get_timezone()
        .ok()
        .filter(|zone| zone == "UTC" || zones.contains(zone));
    ScheduleZones { local, zones }
}

/// Saved workflows a schedule can run after an event, newest version of each.
/// Retired ones are left out.
pub(crate) async fn workflows(machine_id: String) -> Result<Vec<ScheduleWorkflowRow>, String> {
    let connection = machines::connection(&machine_id)?;
    workflows_on(&connection).await
}

/// The most pages read, so a list that never ends can't hold the form.
const WORKFLOW_PAGES: usize = 32;

async fn workflows_on(
    connection: &impl WorkflowsConnection,
) -> Result<Vec<ScheduleWorkflowRow>, String> {
    let mut rows = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..WORKFLOW_PAGES {
        let page = connection
            .list_workflow_definitions(after.clone())
            .await
            .map_err(describe)?;
        rows.extend(
            page.workflows
                .into_iter()
                .filter(|workflow| !workflow.retired)
                .map(|workflow| ScheduleWorkflowRow {
                    id: workflow.reference.id,
                    revision: workflow.reference.revision,
                    title: workflow.definition.title,
                    description: workflow.definition.description,
                }),
        );
        match page.next_after {
            Some(next) if after.as_ref().is_none_or(|previous| &next > previous) => {
                after = Some(next);
            }
            _ => break,
        }
    }
    Ok(rows)
}

pub(crate) async fn new_id(machine_id: String) -> Result<String, String> {
    machines::connection(&machine_id)?
        .schedule_operation_id()
        .await
        .map_err(describe)
}

/// The schedules that are not removed, in the order the machine lists them.
pub(crate) async fn list(
    machine_id: String,
    after: Option<String>,
) -> Result<ScheduleListPage, String> {
    let connection = machines::connection(&machine_id)?;
    list_on(&connection, after).await
}

async fn list_on(
    connection: &(impl SchedulesConnection + ProjectConnection),
    after: Option<String>,
) -> Result<ScheduleListPage, String> {
    let page = connection
        .list_schedules(after.clone())
        .await
        .map_err(describe)?;
    if page
        .next_after
        .as_ref()
        .zip(after.as_ref())
        .is_some_and(|(next, previous)| next <= previous)
    {
        return Err("The schedule list did not advance.".into());
    }
    let directories = connection.projects().await.map_err(describe)?;
    let schedules = page
        .schedules
        .into_iter()
        .filter(|schedule| !schedule.retired)
        .map(|schedule| row_of(schedule, &directories))
        .collect::<Result<_, _>>()?;
    Ok(ScheduleListPage {
        schedules,
        next_after: page.next_after,
    })
}

pub(crate) async fn set_paused(
    machine_id: String,
    id: String,
    revision: i64,
    paused: bool,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .pause_schedule(PauseSchedule {
            target: ScheduleMutation {
                id,
                expected_revision: revision,
            },
            paused,
        })
        .await
        .map(|_| ())
        .map_err(describe)
}

/// Runs or skips an occurrence that waited for your OK.
pub(crate) async fn decide(
    machine_id: String,
    id: String,
    revision: i64,
    occurrence_id: String,
    run: bool,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .decide_schedule_occurrence(DecideScheduleOccurrence {
            target: ScheduleMutation {
                id,
                expected_revision: revision,
            },
            occurrence_id,
            decision: if run {
                ScheduleDecision::Confirm
            } else {
                ScheduleDecision::Skip
            },
        })
        .await
        .map(|_| ())
        .map_err(describe)
}

/// Starts a run now. A retry of an unconfirmed start reuses `operation_id`.
pub(crate) async fn run_now(
    machine_id: String,
    id: String,
    revision: i64,
    operation_id: String,
) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .run_schedule_now(RunScheduleNow {
            target: ScheduleMutation {
                id,
                expected_revision: revision,
            },
            operation_id,
        })
        .await
        .map(|_| ())
        .map_err(describe)
}

pub(crate) async fn remove(machine_id: String, id: String, revision: i64) -> Result<(), String> {
    let connection = machines::connection(&machine_id)?;
    connection
        .retire_schedule(ScheduleMutation {
            id,
            expected_revision: revision,
        })
        .await
        .map(|_| ())
        .map_err(describe)
}

pub(crate) async fn history(
    machine_id: String,
    id: String,
    before: Option<i64>,
) -> Result<crate::api::ScheduleHistoryPage, String> {
    let page = machines::connection(&machine_id)?
        .schedule_activity(id, before)
        .await
        .map_err(describe)?;
    Ok(crate::api::ScheduleHistoryPage {
        next_before: page.next_before,
        runs: page
            .occurrences
            .into_iter()
            .map(|row| {
                let outcome = row.label().into();
                crate::api::ScheduleRunRow {
                    outcome,
                    id: row.id,
                    due_at: row.due_at,
                    manual: row.manual,
                    delivery: row.delivery.label().into(),
                    reason: row.reason,
                    chat_id: row.work.map(|work| work.chat_id),
                    summary: row.summary,
                    report: row.report,
                    started_at: row.started_at,
                    finished_at: row.finished_at,
                }
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::{
        runs::access::AccessScope,
        schedules::{
            MissedPolicy, OverlapPolicy, ScheduleDefinition, SchedulePage, ScheduleSelection,
            ScheduleTiming, ScheduleView, PAGE_SIZE,
        },
        tasks::TaskLimits,
    };
    use serde_json::json;
    use std::cell::Cell;
    use std::rc::Rc;

    fn schedule(index: usize, retired: bool) -> ScheduleView {
        ScheduleView {
            id: format!("00000000-0000-4000-8000-{index:012}"),
            revision: 1,
            definition: ScheduleDefinition {
                name: format!("Schedule {index}"),
                prompt: "Run the check".into(),
                project_directory_id: None,
                bot_id: None,
                agent_id: None,
                selection: ScheduleSelection::Direct {
                    provider_id: "provider".into(),
                    account_id: "account".into(),
                    model_id: "model".into(),
                },
                access_scope: AccessScope::ReadOnly,
                timing: ScheduleTiming::Once {
                    at: 60,
                    timezone: "UTC".into(),
                },
                overlap: OverlapPolicy::SkipWhileActive,
                missed: MissedPolicy::Skip,
                target_chat_id: None,
                approval: Default::default(),
                limits: TaskLimits {
                    model_attempts: 2,
                    tool_calls: 3,
                    parallel_workers: 0,
                    elapsed_seconds: 30,
                },
                paused: false,
                workflow: None,
            },
            retired,
            next_at: (!retired).then_some(60),
            last: None,
            support_reason: None,
        }
    }

    #[tokio::test]
    async fn schedule_list_follows_retired_pages_but_not_a_repeated_cursor() {
        for repeating in [false, true] {
            let cursor = schedule(PAGE_SIZE, true).id;
            let requests = Rc::new(Cell::new(0));
            let request_count = Rc::clone(&requests);
            let connection = InProcessConnection::from_dispatch(move |path, body, stream| {
                assert!(!stream);
                let request = request_count.get();
                request_count.set(request + 1);
                let reply = match request {
                    0 => {
                        assert_eq!(path, "/api/settings/schedules/list");
                        assert_eq!(body, json!({"after": cursor, "filter": null}));
                        json!(SchedulePage {
                            schedules: vec![schedule(PAGE_SIZE + 1, false)],
                            unavailable: vec![],
                            next_after: repeating.then(|| cursor.clone()),
                        })
                    }
                    1 if !repeating => {
                        assert_eq!(path, "/api/workspaces/list");
                        json!([])
                    }
                    _ => panic!("unexpected request {request}: {path}"),
                };
                Box::pin(
                    async move { Ok(InProcessBody::from_bytes(reply.to_string().into_bytes())) },
                )
            });

            let result = list_on(&connection, Some(schedule(PAGE_SIZE, true).id)).await;
            if repeating {
                assert!(result.is_err());
                assert_eq!(requests.get(), 1);
            } else {
                let rows = result.unwrap().schedules;
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].id, schedule(PAGE_SIZE + 1, false).id);
                assert!(!rows[0].paused);
                assert_eq!(rows[0].next_at, Some(60));
                assert!(!rows[0].needs_approval);
                // The row carries the definition the Settings tab edits.
                let definition: ScheduleDefinition =
                    serde_json::from_str(&rows[0].definition).unwrap();
                assert_eq!(definition, schedule(PAGE_SIZE + 1, false).definition);
                assert_eq!(requests.get(), 2);
            }
        }
    }

    #[test]
    fn time_zones_are_names_the_machine_reads_without_links() {
        let zones = time_zones();
        assert!(zones.zones.iter().any(|zone| zone == "Europe/London"));
        assert!(zones.zones.iter().any(|zone| zone == "America/New_York"));
        assert!(!zones.zones.iter().any(|zone| zone.starts_with("US/")));
        assert!(!zones.zones.iter().any(|zone| zone.starts_with("Etc/")));
        for zone in &zones.zones {
            assert!(zone.parse::<chrono_tz::Tz>().is_ok(), "{zone}");
        }
        if let Some(local) = &zones.local {
            assert!(local == "UTC" || zones.zones.contains(local));
        }
    }

    #[tokio::test]
    async fn workflows_leave_out_retired_ones_and_stop_on_a_repeated_cursor() {
        use kanto_contracts::workflows::{Definition, Reference, WorkflowPage, WorkflowView};
        let view = |id: &str, revision: i64, retired: bool| WorkflowView {
            reference: Reference {
                id: id.into(),
                revision,
            },
            definition: Definition {
                title: format!("Workflow {id}"),
                description: "After work".into(),
                code: "return args;".into(),
            },
            retired,
        };
        let requests = Rc::new(Cell::new(0));
        let request_count = Rc::clone(&requests);
        let connection = InProcessConnection::from_dispatch(move |path, body, stream| {
            assert!(!stream);
            assert_eq!(path, "/api/workflows/definitions/list");
            let request = request_count.get();
            request_count.set(request + 1);
            let reply = match request {
                0 => {
                    assert_eq!(body, json!({"after": null}));
                    json!(WorkflowPage {
                        workflows: vec![view("a", 2, false), view("b", 1, true)],
                        next_after: Some("b".into()),
                    })
                }
                1 => {
                    assert_eq!(body, json!({"after": "b"}));
                    json!(WorkflowPage {
                        workflows: vec![view("c", 4, false)],
                        // A cursor that doesn't move on ends the list.
                        next_after: Some("b".into()),
                    })
                }
                _ => panic!("unexpected request {request}"),
            };
            Box::pin(async move { Ok(InProcessBody::from_bytes(reply.to_string().into_bytes())) })
        });

        let rows = workflows_on(&connection).await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.id.as_str(), row.revision))
                .collect::<Vec<_>>(),
            [("a", 2), ("c", 4)]
        );
        assert_eq!(rows[0].title, "Workflow a");
        assert_eq!(requests.get(), 2);
    }
}
