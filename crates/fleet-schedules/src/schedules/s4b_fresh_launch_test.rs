use super::recovery::{PortableIds, set_portable_attachment, setup_portable_starting_run};
use super::*;

async fn configure(db: &mut SqliteConnection, ids: &PortableIds) {
    sqlx::query(
        "UPDATE actor_machine_sessions SET session_kind='ordinary' WHERE central_session_id=?",
    )
    .bind(&ids.central)
    .execute(&mut *db)
    .await
    .unwrap();
    for (suffix, machine) in [(22, &ids.machine_a), (23, &ids.machine_b)] {
        sqlx::query("INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at,allowance_generation)
 VALUES(?1,?2,'019f0000-0000-7000-8000-000000000001','active',?1,'enrollment','2026-12-02T10:00:00.000Z','2026-12-02T10:00:00.000Z',1)")
 .bind(operation_id(suffix)).bind(machine).execute(&mut *db).await.unwrap();
    }
}
async fn create_fresh(
    db: &mut SqliteConnection,
    p: &PortableIds,
    ids: &mut SequenceIds,
    actor: &ScheduleActor,
    key: u16,
) -> ScheduleResult {
    let mut command = create(&p.target_a, "existingSession", json!({"kind":"none"}), key);
    let fields = command.as_object_mut().unwrap();
    fields.insert("runSessionMode".into(), json!("freshSessionPerRun"));
    fields.insert("freshLaunch".into(), json!({"endpointId":"codex-local"}));
    let op: ScheduleOperation = serde_json::from_value(command).unwrap();
    ScheduleService::new(&mut Lent(db))
        .execute(
            actor,
            &op,
            &mut Context { now: mark(1), ids },
            |tx, target| {
                Box::pin(async move {
                    let id = ScheduleRepository { tx }.live_session(target).await?;
                    Ok(AdmittedScheduleRecipient::Admitted {
                        central_session_id: id,
                    })
                })
            },
        )
        .await
        .unwrap()
        .unwrap()
        .result
}
#[tokio::test]
async fn a_recovered_attempt_keeps_its_launch_but_reattachment_fences_the_original_grant() {
    let p = PortableIds::new(510);
    let (mut db, mut ids, ..) = setup_portable_starting_run(&p).await;
    configure(&mut db, &p).await;
    assert_eq!(
        error(create_fresh(&mut db, &p, &mut ids, &as_session("third"), 81).await),
        ScheduleErrorCode::UnauthorizedActor
    );
    let actor = ScheduleActor::Session {
        session: p.target_a.clone(),
    };
    let schedule = created(create_fresh(&mut db, &p, &mut ids, &actor, 82).await);
    let due = schedule.next_due_at().unwrap();
    let mut context = Context {
        now: due,
        ids: &mut ids,
    };
    let mut tx = Lent(&mut db);
    let mut service = ScheduleService::new(&mut tx);
    let ScheduleDueResult::Applied {
        start: Some(start),
        dispatched_attachment,
        ..
    } = service
        .fire_schedule(schedule.schedule_id(), due, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("missing first start")
    };
    let first = service
        .prepare_fresh_launch(&start, dispatched_attachment.as_deref(), &mut context)
        .await
        .unwrap()
        .unwrap();
    let recovery_at = due + chrono::Duration::seconds(60);
    context.now = recovery_at;
    let ScheduleDueResult::Applied {
        start: Some(recovered),
        dispatched_attachment: second,
        ..
    } = service
        .progress_run(&start.run_id, recovery_at, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("missing recovery")
    };
    assert!(recovered.recovery);
    let same = service
        .prepare_fresh_launch(&recovered, second.as_deref(), &mut context)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.operation_id, same.operation_id);
    assert_eq!(first.attachment, same.attachment);
    set_portable_attachment(
        &mut db,
        &p.central,
        &p.machine_b,
        &p.enroll_b,
        "sess-b",
        2,
        "active",
    )
    .await;
    let mut tx = Lent(&mut db);
    let mut service = ScheduleService::new(&mut tx);
    context.now = due + chrono::Duration::seconds(120);
    let result = service
        .progress_run(&start.run_id, context.now, &|_| true, &mut context)
        .await
        .unwrap();
    assert!(matches!(
        result,
        ScheduleDueResult::Applied { start: None, .. }
    ));
}
#[tokio::test]
async fn a_delegate_or_withdrawn_workspace_cannot_authorize_child_creation() {
    let p = PortableIds::new(511);
    let (mut db, mut ids, ..) = setup_portable_starting_run(&p).await;
    configure(&mut db, &p).await;
    sqlx::query(
        "UPDATE actor_machine_sessions SET session_kind='delegate' WHERE central_session_id=?",
    )
    .bind(&p.central)
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(
        error(create_fresh(&mut db, &p, &mut ids, &owner(), 88).await),
        ScheduleErrorCode::UnauthorizedActor
    );
    sqlx::query(
        "UPDATE actor_machine_sessions SET session_kind='ordinary' WHERE central_session_id=?",
    )
    .bind(&p.central)
    .execute(&mut db)
    .await
    .unwrap();
    let schedule = created(create_fresh(&mut db, &p, &mut ids, &owner(), 89).await);
    sqlx::query("UPDATE login_machine_allowances SET state='withdrawn' WHERE machine_id=?")
        .bind(&p.machine_a)
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(
        error(create_fresh(&mut db, &p, &mut ids, &owner(), 90).await),
        ScheduleErrorCode::UnauthorizedActor
    );
    let due = schedule.next_due_at().unwrap();
    let mut tx = Lent(&mut db);
    let mut service = ScheduleService::new(&mut tx);
    let result = service
        .fire_schedule(
            schedule.schedule_id(),
            due,
            &|_| true,
            &mut Context {
                now: due,
                ids: &mut ids,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        result,
        ScheduleDueResult::Applied {
            recorded_run: true,
            start: None,
            ..
        }
    ));
}
