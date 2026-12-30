use super::*;

#[tokio::test]
async fn timing_edits_reanchor_without_rearming_disabled_schedules() {
    let mut db = store().await;
    let mut ids = SequenceIds(0);
    let schedule = created(
        execute(
            &mut db,
            &owner(),
            create(
                &session("target"),
                "existingSession",
                json!({"kind":"none"}),
                1,
            ),
            &mut ids,
            mark(0),
        )
        .await,
    );
    let id = schedule.schedule_id();
    let edit = |op, seconds| json!({"kind":"updateTiming","operationId":operation_id(op),"scheduleId":id,"timing":{"kind":"after","seconds":seconds},"endsAt":{"kind":"none"}});
    for (actor, request) in [
        (as_session("stranger"), edit(2, 600)),
        (owner(), edit(3, 301)),
    ] {
        assert!(matches!(
            execute(&mut db, &actor, request, &mut ids, mark(6)).await,
            ScheduleResult::Failed(_)
        ));
    }
    let answer = execute(
        &mut db,
        &as_session("target"),
        edit(4, 600),
        &mut ids,
        mark(6),
    )
    .await;
    let ScheduleResult::Answered(ScheduleAnswer::TimingUpdated {
        schedule: changed, ..
    }) = &answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!(changed.next_due_at(), Some(mark(20)));
    assert_eq!(
        answer,
        execute(
            &mut db,
            &as_session("target"),
            edit(4, 600),
            &mut ids,
            mark(9)
        )
        .await
    );
    let change = |op, kind| json!({"kind":kind,"operationId":operation_id(op),"scheduleId":id});
    execute(&mut db, &owner(), change(5, "disable"), &mut ids, mark(11)).await;
    let answer = execute(&mut db, &owner(), edit(6, 900), &mut ids, mark(12)).await;
    assert!(
        matches!(answer,ScheduleResult::Answered(ScheduleAnswer::TimingUpdated{schedule,..}) if schedule.next_due_at().is_none())
    );
    let armed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM engine_due_entries WHERE work_kind='s4b_schedule'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(armed, 0);
    let enabled = execute(&mut db, &owner(), change(7, "enable"), &mut ids, mark(14)).await;
    assert!(
        matches!(enabled,ScheduleResult::Answered(ScheduleAnswer::Enabled{schedule,..}) if schedule.next_due_at()==Some(mark(30)))
    );
}

#[tokio::test]
async fn filled_pre_parity_store_upgrades_both_schedule_kinds_and_frozen_runs() {
    let all = sqlx::migrate!("../fleet-storage-schema/migrations/central");
    let previous = sqlx::migrate::Migrator::with_migrations(
        all.iter()
            .filter(|m| m.version <= 20261229164200)
            .cloned()
            .collect(),
    );
    let mut db = database(&previous).await;
    for (key, kind) in [(1, "ownThread"), (2, "existingSession")] {
        seed_legacy(&mut db, key, kind).await;
    }
    all.run(&mut db).await.unwrap();
    let mut tx = Lent(&mut db);
    let mut repo = ScheduleRepository { tx: &mut tx };
    for (key, ownership) in [
        (1, ThreadOwnership::OwnThread),
        (2, ThreadOwnership::ExistingSession),
    ] {
        let id = operation_id(key).parse().unwrap();
        let schedule = repo.schedule(&id).await.unwrap().unwrap();
        assert_eq!(schedule.ownership, ownership);
        assert_eq!(schedule.instruction.as_str(), "before");
        let run = repo.run(&operation_id(10 + key)).await.unwrap().unwrap();
        assert_eq!(run.instruction_text.as_str(), "frozen");
        assert_eq!(run.schedule_id, id);
    }
}

pub(super) async fn seed_legacy(db: &mut SqliteConnection, key: u16, kind: &str) {
    let creator = serde_json::to_string(&owner().as_creator()).unwrap();
    let target = session(kind);
    sqlx::query(r#"INSERT INTO automation_schedules(automation_id,target,timing_rule,anchor_at,expires_at,text,state,created_at,updated_at,schedule_kind,target_machine_id,target_session_id,ownership,run_timeout_seconds,created_by_json,created_by_key,ends_at_json)
 VALUES (?1,?2,'{"kind":"interval","seconds":300}',?3,?3,'before','disabled',?3,?3,'s4b',?4,?5,?6,60,?7,?7,'{"kind":"none"}')"#)
 .bind(operation_id(key)).bind(serde_json::to_string(&target).unwrap()).bind("2026-12-02T10:00:00.000Z").bind(target.machine_id.as_str()).bind(target.session_id.as_str()).bind(kind).bind(&creator).execute(&mut *db).await.unwrap();
    sqlx::query(r#"INSERT INTO automation_schedule_runs(run_id,schedule_id,instruction_text,target_machine_id,target_session_id,effective_timeout_seconds,due_at,retry_count,state,state_json,created_at,updated_at)
 VALUES (?1,?2,'frozen',?3,?4,60,?5,0,'due','{"kind":"due"}',?5,?5)"#)
 .bind(operation_id(10+key)).bind(operation_id(key)).bind(target.machine_id.as_str()).bind(target.session_id.as_str()).bind("2026-12-02T10:00:00.000Z").execute(&mut *db).await.unwrap();
}

#[tokio::test]
async fn revisions_freeze_at_fire_and_portable_import_is_atomic_and_disabled() {
    let mut db = store().await;
    let mut ids = SequenceIds(0);
    let writer = as_session("writer");
    let reader = as_session("reader");
    let target = session("reader");
    let reply=execute(&mut db,&writer,json!({"kind":"createInstruction","operationId":operation_id(21),"name":"checks","body":"first"}),&mut ids,mark(0)).await;
    let ScheduleResult::Answered(ScheduleAnswer::InstructionCreated { instruction, .. }) = reply
    else {
        panic!("{reply:?}")
    };
    let key = instruction.instruction_id;
    let show = json!({"kind":"showInstruction","instructionId":key,"revision":1});
    assert!(matches!(
        execute(&mut db, &reader, show.clone(), &mut ids, mark(0)).await,
        ScheduleResult::Failed(_)
    ));
    let mut bind = create(&target, "existingSession", json!({"kind":"none"}), 22);
    bind["instructionTemplateId"] = json!(key);
    let schedule = created(execute(&mut db, &writer, bind.clone(), &mut ids, mark(0)).await);
    assert!(matches!(
        execute(&mut db, &reader, show.clone(), &mut ids, mark(0)).await,
        ScheduleResult::Answered(ScheduleAnswer::InstructionShown { .. })
    ));
    bind["target"] = json!(session("other"));
    bind["operationId"] = json!(operation_id(23));
    assert_eq!(
        error(execute(&mut db, &reader, bind.clone(), &mut ids, mark(0)).await),
        ScheduleErrorCode::UnauthorizedActor
    );
    bind["operationId"] = json!(operation_id(24));
    bind["instructionRevision"] = json!(1);
    let pinned = created(execute(&mut db, &reader, bind, &mut ids, mark(0)).await);
    let revise = |op| json!({"kind":"updateInstructionTemplate","operationId":operation_id(op),"instructionId":key,"body":"second"});
    assert_eq!(
        error(execute(&mut db, &reader, revise(25), &mut ids, mark(0)).await),
        ScheduleErrorCode::UnauthorizedActor
    );
    assert!(matches!(
        execute(&mut db, &writer, revise(26), &mut ids, mark(0)).await,
        ScheduleResult::Answered(ScheduleAnswer::InstructionRevised { .. })
    ));
    for (item, expected) in [(&schedule, "second"), (&pinned, "first")] {
        ScheduleService::new(&mut Lent(&mut db))
            .fire_schedule(
                item.schedule_id(),
                mark(0),
                &|_| true,
                &mut Context {
                    now: mark(0),
                    ids: &mut ids,
                },
            )
            .await
            .unwrap();
        let frozen: String = sqlx::query_scalar(
            "SELECT instruction_text FROM automation_schedule_runs WHERE schedule_id=?",
        )
        .bind(item.schedule_id().as_str())
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(frozen, expected);
    }
    let export = json!({"kind":"export","scheduleId":schedule.schedule_id()});
    let reply = execute(&mut db, &writer, export, &mut ids, mark(1)).await;
    let ScheduleResult::Answered(ScheduleAnswer::Exported { jsonl, .. }) = reply else {
        panic!("{reply:?}")
    };
    assert!(!jsonl.contains(target.machine_id.as_str()));
    assert!(jsonl.contains("sha512") && jsonl.ends_with('\n'));
    let import = |op, text: &str| json!({"kind":"import","target":session("new"),"operationId":operation_id(op),"jsonl":text});
    for (op, bad) in [
        (27, jsonl.replace("first", "other")),
        (28, jsonl.replace("\"version\":1", "\"version\":2")),
        (29, jsonl.replace("sha512", "sha256")),
    ] {
        assert!(matches!(
            execute(&mut db, &reader, import(op, &bad), &mut ids, mark(1)).await,
            ScheduleResult::Failed(_)
        ));
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM automation_instructions")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        1
    );
    let reply = execute(&mut db, &reader, import(30, &jsonl), &mut ids, mark(1)).await;
    assert_eq!(
        reply,
        execute(&mut db, &reader, import(30, &jsonl), &mut ids, mark(2)).await
    );
    let ScheduleResult::Answered(ScheduleAnswer::Imported { schedule_ids, .. }) = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(schedule_ids.len(), 1);
    let row = ScheduleRepository {
        tx: &mut Lent(&mut db),
    }
    .schedule(&schedule_ids[0])
    .await
    .unwrap()
    .unwrap();
    assert_ne!(row.schedule_id, *schedule.schedule_id());
    assert_eq!(row.target, session("new"));
    assert_eq!(row.state, crate::ScheduleLifecycleState::Disabled);
    assert_eq!(row.next_due_at, None);
    assert_ne!(row.instruction_template_id, Some(key));
    assert_eq!(row.instruction.as_str(), "second");
}

#[tokio::test]
async fn welcome_coalesces_offline_marks_and_keeps_the_regular_alarm() {
    let mut db = store().await;
    let mut ids = SequenceIds(0);
    let target = session("target");
    let mut command = create(&target, "existingSession", json!({"kind":"none"}), 41);
    command["catchUpOnReconnect"] = json!(true);
    command["timing"] = json!({"kind":"interval","seconds":3600});
    let schedule = created(execute(&mut db, &owner(), command, &mut ids, mark(0)).await);
    let mut tx = Lent(&mut db);
    let mut service = ScheduleService::new(&mut tx);
    let mut context = Context {
        now: mark(0),
        ids: &mut ids,
    };
    for minute in [0, 60] {
        context.now = mark(minute);
        service
            .fire_schedule(
                schedule.schedule_id(),
                context.now,
                &|_| false,
                &mut context,
            )
            .await
            .unwrap();
        let run = service
            .repository
            .latest_non_missed_run(schedule.schedule_id())
            .await
            .unwrap()
            .unwrap();
        for retry in [5, 10, 15] {
            context.now = mark(minute + retry);
            service
                .progress_run(&run.run_id, context.now, &|_| false, &mut context)
                .await
                .unwrap();
        }
    }
    context.now = mark(81);
    assert!(
        service
            .trigger_reconnect_catch_up(&target.machine_id, &mut context)
            .await
            .unwrap()
    );
    assert!(
        !service
            .trigger_reconnect_catch_up(&target.machine_id, &mut context)
            .await
            .unwrap()
    );
    let latest = service
        .repository
        .latest_non_missed_run(schedule.schedule_id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.state, crate::ScheduleRunState::Due {});
    assert_eq!(latest.due_at, mark(80));
    assert_eq!(
        service
            .repository
            .schedule(schedule.schedule_id())
            .await
            .unwrap()
            .unwrap()
            .next_due_at,
        Some(mark(120))
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM automation_schedule_runs WHERE schedule_id=?")
            .bind(schedule.schedule_id().as_str())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn reconnect_and_template_queries_seek_indexes() {
    use crate::{s4b_instructions as library, s4b_schedule_reconnect as wake};
    use sqlx::Row;
    let mut db = store().await;
    for (statement, index) in [
        (
            crate::s4b_portable_jsonl::HISTORY,
            "automation_instruction_revisions_by_inst",
        ),
        (
            crate::s4b_fresh_launch::ANCHOR,
            "sqlite_autoindex_actor_machine_sessions",
        ),
        (wake::LOCAL, "s4b_schedules_catch_up_by_target_machine"),
        (wake::ATTACHED, "s4b_catch_up_by_anchor"),
        (wake::LATEST, "s4b_runs_by_schedule"),
        (
            library::READ_BODY,
            "automation_instruction_revisions_by_inst",
        ),
        (library::LIST, "sqlite_autoindex_automation_instructions"),
        (library::LIST_VISIBLE, "automation_instructions_by_creator"),
        (
            library::REVISIONS,
            "automation_instruction_revisions_by_inst",
        ),
        (library::VISIBLE, "s4b_schedules_by_instruction"),
    ] {
        let sql = format!("EXPLAIN QUERY PLAN {statement}");
        let plans = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_all(&mut db)
            .await
            .unwrap();
        let details = plans
            .iter()
            .map(|r| r.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{statement}: {details:?}");
        assert!(
            details
                .iter()
                .any(|r| r.contains("SEARCH") && r.contains(index)),
            "{statement}: {details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|r| r.contains("SCAN ") && !r.ends_with("SCAN visible")),
            "{statement}: {details:?}"
        );
    }
}
