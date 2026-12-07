//! Domain policy tests; no runtime, provider or real profile is launched.
use super::*;
use kanto_contracts::runs::access::AccessScope;
fn definition() -> ScheduleDefinition {
    ScheduleDefinition {
        name: "Exact prompt".into(),
        prompt: "\r\n α\n你好\r\n".into(),
        project_directory_id: Some("project".into()),
        bot_id: Some("durable-bot".into()),
        agent_id: Some("main-profile".into()),
        selection: ScheduleSelection::Direct {
            provider_id: "p".into(),
            account_id: "exact-account".into(),
            model_id: "exact-model".into(),
        },
        access_scope: AccessScope::ReadOnly,
        timing: ScheduleTiming::Once {
            at: 50,
            timezone: "UTC".into(),
        },
        overlap: OverlapPolicy::SkipWhileActive,
        missed: MissedPolicy::Skip,
        approval: ScheduleApproval::AskEachTime,
        target_chat_id: None,
        limits: kanto_contracts::tasks::TaskLimits {
            model_attempts: 2,
            tool_calls: 3,
            parallel_workers: 0,
            elapsed_seconds: 30,
        },
        paused: true,
        workflow: None,
    }
}

/// A pin is part of occurrence identity. Prompt schedules keep their stored
/// bytes and hash, and the same pinned version reconciles to one identity.
#[test]
fn scheduled_workflow_pin_is_part_of_occurrence_identity() {
    let prompt = definition();
    assert!(serde_json::to_value(&prompt)
        .unwrap()
        .get("workflow")
        .is_none());
    let plain = request_from_definition(&prompt, "schedule-hash").unwrap();
    assert_eq!(
        request_hash(&prompt).unwrap(),
        crate::tasks::intent_hash(&plain).unwrap()
    );
    let mut pinned = definition();
    pinned.workflow = Some(ScheduledWorkflow {
        reference: kanto_contracts::workflows::Reference {
            id: "review-projects".into(),
            revision: 2,
        },
        args: serde_json::json!({"topics": ["first"]}),
    });
    let identity = request_hash(&pinned).unwrap();
    assert_ne!(identity, request_hash(&prompt).unwrap());
    assert_eq!(request_hash(&pinned.clone()).unwrap(), identity);
    let mut later_version = pinned.clone();
    later_version.workflow.as_mut().unwrap().reference.revision = 3;
    assert_ne!(request_hash(&later_version).unwrap(), identity);
}
fn occurrence(definition: ScheduleDefinition) -> q::Occurrence {
    q::Occurrence {
        sequence: 1,
        principal: "verified-owner".into(),
        definition,
        operation: "stable-occurrence".into(),
        view: OccurrenceView {
            id: "occurrence".into(),
            schedule_id: "schedule".into(),
            schedule_revision: 1,
            due_at: 50,
            observed_at: 51,
            manual: false,
            omitted: 0,
            state: OccurrenceState::Queued,
            reason: None,
            work: None,
            execution_status: None,
            started_at: None,
            finished_at: None,
            outcome: None,
            delivery: ResultDelivery::NotSent,
            result_through_message_id: None,
            summary: None,
            report: None,
            source_run_id: None,
        },
    }
}
#[test]
fn normal_work_intent_keeps_pins_budgets_bot_and_agent_separate() {
    let definition = definition();
    let input = task_intent(&occurrence(definition.clone())).unwrap();
    assert_eq!(input.request.bot_id.as_deref(), Some("durable-bot"));
    assert_eq!(input.request.agent_id.as_deref(), Some("main-profile"));
    assert_eq!(
        input.request.preferred_account_id.as_deref(),
        Some("exact-account")
    );
    assert_eq!(
        input.request.preferred_model_id.as_deref(),
        Some("exact-model")
    );
    assert_eq!(input.request.prompt, definition.prompt);
    assert_eq!(input.limits, definition.limits);
    assert_eq!(input.operation_id, "stable-occurrence");
    assert_eq!(input.request.chat_id, 0);
    assert!(input.request.attachment_ids.is_empty());
    assert!(crate::tasks::validate(&input).is_ok());
}
#[test]
fn paused_schedules_keep_exact_pool_refs() {
    let mut definition = definition();
    definition.access_scope = AccessScope::FullAccess;
    definition.selection = ScheduleSelection::Pool {
        pool_id: "retired-pool".into(),
        alias_id: "exact-alias".into(),
        revision: 7,
    };
    assert!(validate(&definition).is_ok());
    assert_eq!(support_reason(&FixedCalendar, &definition), None);
    let pool_intent = task_intent(&occurrence(definition.clone())).unwrap();
    assert_eq!(
        pool_intent.request.model_selection,
        Some(
            kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: "retired-pool".into(),
                alias_id: "exact-alias".into(),
                revision: 7
            }
        )
    );
    assert!(
        pool_intent.request.preferred_provider_id.is_none()
            && pool_intent.request.preferred_account_id.is_none()
            && pool_intent.request.preferred_model_id.is_none()
    );
    let reloaded: ScheduleDefinition =
        serde_json::from_str(&serde_json::to_string(&definition).unwrap()).unwrap();
    assert_eq!(reloaded, definition);
    assert!(reloaded.paused);
}
#[tokio::test]
async fn persisted_paused_retired_pool_reference_cannot_activate_or_run_now() {
    let db = q::tests::fixture().await;
    let caller = db.owner().await;
    let mut definition = q::tests::definition();
    definition.paused = true;
    definition.selection = ScheduleSelection::Pool {
        pool_id: "retired-pool".into(),
        alias_id: "stable-alias".into(),
        revision: 9,
    };
    let request = SaveSchedule {
        id: "00000000-0000-4000-8000-000000000079".into(),
        expected_revision: 0,
        definition: definition.clone(),
    };
    let view = save_with_calendar(&caller, request, &FixedCalendar, 100)
        .await
        .unwrap();
    assert_eq!(view.definition, definition);
    assert_eq!(view.next_at, None);
    assert!(view.support_reason.is_some());
    assert!(pause(
        &caller,
        PauseSchedule {
            target: ScheduleMutation {
                id: view.id.clone(),
                expected_revision: 1
            },
            paused: false
        }
    )
    .await
    .is_err());
    assert!(run_now_at(
        &caller,
        RunScheduleNow {
            target: ScheduleMutation {
                id: view.id.clone(),
                expected_revision: 1
            },
            operation_id: "explicit".into(),
        },
        100
    )
    .await
    .is_err());
    assert_eq!(
        load(&db, caller.principal(), view.id)
            .await
            .unwrap()
            .definition,
        definition
    );
}
#[tokio::test]
async fn revoked_session_cannot_save_a_schedule_for_an_enabled_owner() {
    let db = q::tests::fixture().await;
    let owner = db.owner().await;
    let resources = owner.resources();
    let identity = resources.store.identity();
    let session = identity
        .issue_session("owner", unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    identity.revoke_session(&session.token).await.unwrap();
    let mut definition = q::tests::definition();
    definition.paused = true;
    let request = SaveSchedule {
        id: "00000000-0000-4000-8000-000000000094".into(),
        expected_revision: 0,
        definition,
    };
    let refused = save_with_calendar(&caller, request.clone(), &FixedCalendar, 100)
        .await
        .unwrap_err();
    assert!(matches!(
        refused.downcast_ref::<Failure>(),
        Some(Failure::Unavailable)
    ));
    let saved = save_with_calendar(&owner, request, &FixedCalendar, 100)
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
}

#[tokio::test]
async fn retire_rechecks_the_session_in_the_writer() {
    let db = q::tests::fixture().await;
    let row = q::tests::inserted(&db).await;
    let resources = db.owner().await.resources().clone();
    let identity = resources.store.identity();
    let session = identity
        .issue_session("owner", unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    identity.revoke_session(&session.token).await.unwrap();
    let target = ScheduleMutation {
        id: row.id.clone(),
        expected_revision: row.revision,
    };
    let error = retire(&caller, target.clone()).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<Failure>(),
        Some(Failure::Unavailable)
    ));
    let fresh = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    assert!(retire(&fresh, target).await.unwrap().retired);
}

#[tokio::test]
async fn repaired_unavailable_one_shot_keeps_original_time_and_is_claimed_once() {
    let db = q::tests::fixture().await;
    let caller = db.owner().await;
    let mut definition = q::tests::definition();
    definition.selection = q::tests::available_direct_selection(&db).await;
    definition.paused = true;
    definition.timing = ScheduleTiming::Once {
        at: 150,
        timezone: "UTC".into(),
    };
    let direct = definition.selection.clone();
    definition.selection = ScheduleSelection::Pool {
        pool_id: "missing".into(),
        alias_id: "missing".into(),
        revision: 1,
    };
    let id = "00000000-0000-4000-8000-000000000081".to_owned();
    let saved = save_with_calendar(
        &caller,
        SaveSchedule {
            id: id.clone(),
            expected_revision: 0,
            definition: definition.clone(),
        },
        &FixedCalendar,
        100,
    )
    .await
    .unwrap();
    assert_eq!(saved.next_at, None);
    definition.selection = direct;
    definition.paused = false;
    let repaired = save_with_calendar(
        &caller,
        SaveSchedule {
            id: id.clone(),
            expected_revision: 1,
            definition,
        },
        &FixedCalendar,
        100,
    )
    .await
    .unwrap();
    assert_eq!(repaired.next_at, Some(150));
    let mut tx = db.transaction().await.unwrap();
    let row = q::load(&mut tx, "owner", &id).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    assert!(claim_due(&db, &FixedCalendar, &row, 150, 0).await.unwrap());
    assert!(!claim_due(&db, &FixedCalendar, &row, 150, 0).await.unwrap());
}

#[tokio::test]
async fn consumed_one_shot_is_not_rearmed_by_name_edit_or_pause_resume() {
    let db = q::tests::fixture().await;
    let caller = db.owner().await;
    let mut definition = q::tests::definition();
    definition.selection = q::tests::available_direct_selection(&db).await;
    definition.timing = ScheduleTiming::Once {
        at: 10,
        timezone: "UTC".into(),
    };
    let id = "00000000-0000-4000-8000-000000000080".to_owned();
    save_with_calendar(
        &caller,
        SaveSchedule {
            id: id.clone(),
            expected_revision: 0,
            definition: definition.clone(),
        },
        &FixedCalendar,
        0,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    let row = q::load(&mut tx, "owner", &id).await.unwrap().unwrap();
    tx.commit().await.unwrap();
    assert!(claim_due(&db, &FixedCalendar, &row, 10, 0).await.unwrap());
    definition.name = "Name only".into();
    assert_eq!(
        save_with_calendar(
            &caller,
            SaveSchedule {
                id: id.clone(),
                expected_revision: 1,
                definition: definition.clone()
            },
            &FixedCalendar,
            11
        )
        .await
        .unwrap()
        .next_at,
        None
    );
    let paused = pause(
        &caller,
        PauseSchedule {
            target: ScheduleMutation {
                id: id.clone(),
                expected_revision: 2,
            },
            paused: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        pause(
            &caller,
            PauseSchedule {
                target: ScheduleMutation {
                    id,
                    expected_revision: paused.revision
                },
                paused: false
            }
        )
        .await
        .unwrap()
        .next_at,
        None
    );
}
#[test]
fn stable_occurrence_id_includes_revision_not_mutable_names() {
    assert_eq!(stable_id("s", 1, "timed/50"), stable_id("s", 1, "timed/50"));
    assert_ne!(stable_id("s", 1, "timed/50"), stable_id("s", 2, "timed/50"));
    assert_ne!(
        stable_id("s", 1, "timed/50"),
        stable_id("s", 1, "manual/50")
    );
}
#[test]
fn explicit_limits_required_no_default_spend_or_auto_enable() {
    let mut definition = definition();
    definition.limits.model_attempts = 0;
    assert!(validate(&definition).is_err());
    definition.limits.model_attempts = 2;
    definition.limits.elapsed_seconds = 0;
    assert!(validate(&definition).is_err());
    definition.limits.elapsed_seconds = 30;
    definition.approval = ScheduleApproval::RunByItself;
    assert!(validate(&definition).is_err());
}
#[tokio::test]
async fn resume_and_run_now_refuse_off_agents_and_unroutable_models() {
    let db = q::tests::fixture().await;
    let owner = db.owner().await;
    let mut definition = q::tests::definition();
    definition.paused = true;
    definition.selection = q::tests::available_direct_selection(&db).await;
    definition.agent_id = Some("off-agent".into());
    let row = q::tests::insert_definition(&db, definition).await;
    let check = async |expected| {
        let target = ScheduleMutation {
            id: row.id.clone(),
            expected_revision: row.revision,
        };
        let refused = pause(
            &owner,
            PauseSchedule {
                target: target.clone(),
                paused: false,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(refused.to_string(), expected);
        let refused = run_now_at(
            &owner,
            RunScheduleNow {
                target,
                operation_id: "run-before-ready".into(),
            },
            50,
        )
        .await
        .unwrap_err();
        assert_eq!(refused.to_string(), expected);
    };
    check(AGENT_UNAVAILABLE).await;
    let mut agent = crate::storage::db::queries::registry::reviewer_agent();
    agent.id = "off-agent".into();
    agent.name = "Schedule routing fixture".into();
    crate::configuration::service::save_agent(&db, &agent)
        .await
        .unwrap();
    check(AGENT_UNAVAILABLE).await;
    agent.is_main_agent = true;
    crate::configuration::service::save_agent(&db, &agent)
        .await
        .unwrap();
    crate::storage::db::test_support::execute(
        &db,
        "update provider_accounts set enabled=false where id='original-account'",
    )
    .await
    .unwrap();
    check(DIRECT_UNAVAILABLE).await;
    assert!(q::activity_page(&db, "owner", &row.id, None)
        .await
        .unwrap()
        .is_empty());
}
