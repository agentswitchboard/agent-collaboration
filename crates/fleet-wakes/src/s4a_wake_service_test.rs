//! The S4a wake service against the real migrated Central SQLite schema.
use super::*;
use crate::s4a_test_fixtures::{as_session, owner};
use central_engine_model::{EngineTime, IdSource};
use central_engine_test_support::sqlite::{database, key};
use fleet_identity_protocol::OrganizationId;
use serde_json::{Value, json};
use sqlx::{Sqlite, SqliteConnection};
use workspace_model::s4a_wake_wire::{CancelDeliveryOutcome, WakeCommandReply, WakeErrorCode};

#[path = "s4a_wake_service_delivery_test.rs"]
mod delivery_cases;

#[path = "s4a_wake_service_paging_test.rs"]
mod paging_cases;

#[path = "s4a_wake_service_slot_test.rs"]
mod slot_cases;

#[path = "s4a_wake_service_lifecycle_test.rs"]
mod lifecycle_cases;

#[path = "s4a_wake_service_store_test.rs"]
mod store_cases;

#[path = "s4a_wake_service_engine_test.rs"]
mod engine_cases;

pub(super) struct Lent<'a> {
    connection: &'a mut SqliteConnection,
    organization: OrganizationId,
}

impl fleet_lent_transaction::CentralTransaction for Lent<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.connection
    }
    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl fleet_lent_transaction::OrganizationTransaction for Lent<'_> {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }
}

/// UUIDv7s counting up, as a host's injected source would mint them.
pub(super) struct Ids(pub(super) u128);
impl IdSource for Ids {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        uuid::Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0001_0000 | self.0)
    }
}

pub(super) const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000aa";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d001";

pub(super) async fn store() -> SqliteConnection {
    database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await
}

pub(super) fn lent(connection: &mut SqliteConnection) -> Lent<'_> {
    Lent {
        connection,
        organization: key(1).try_into().unwrap(),
    }
}

/// Minutes after 10:00 UTC on the fixture day.
pub(super) fn at(minutes: i64) -> EngineTime {
    "2026-12-02T10:00:00Z".parse::<EngineTime>().unwrap() + chrono::Duration::minutes(minutes)
}

pub(super) fn target(name: &str) -> Value {
    json!({"machineId": MACHINE, "sessionId": name})
}

/// Registers one live session named `name`; returns its central session id.
pub(super) async fn register(connection: &mut SqliteConnection, name: &str, number: u32) -> String {
    let central = format!("019bc1c0-0000-7000-8000-{number:012x}");
    let stamp = "2026-12-02T09:00:00.000Z";
    let enrollment = key(9);
    sqlx::query("INSERT OR IGNORE INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,'Workspace','active',?,?)")
        .bind(WORKSPACE).bind(stamp).bind(stamp).execute(&mut *connection).await.unwrap();
    sqlx::query("INSERT OR IGNORE INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'Test Machine','enrolled',1,?,?)")
        .bind(MACHINE).bind(stamp).bind(stamp).execute(&mut *connection).await.unwrap();
    sqlx::query("INSERT OR IGNORE INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at) VALUES (?,?,?,'Test Machine','[]','enrolled',?,'machine:enroll',1,'2026-12-03T09:00:00.000Z',?,?)")
        .bind(&enrollment).bind(key(10)).bind(MACHINE).bind(key(11)).bind(stamp).bind(stamp)
        .execute(&mut *connection).await.unwrap();
    sqlx::query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)")
        .bind(&central).bind(stamp).bind(stamp).execute(&mut *connection).await.unwrap();
    sqlx::query("INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?,?,?,?,?,?,?,1,?,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?,?,?)")
        .bind(&central).bind(MACHINE).bind(&enrollment).bind(name).bind(MACHINE).bind(&enrollment).bind(name).bind(WORKSPACE)
        .bind(stamp).bind(stamp).bind(stamp).execute(&mut *connection).await.unwrap();
    central
}

pub(super) fn operation(value: Value) -> WakeOperation {
    serde_json::from_value(value).unwrap()
}

pub(super) fn op_id(number: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000{number:04x}")
}

pub(super) fn send(id: u16, to: &str, text: &str) -> WakeOperation {
    operation(json!({
        "kind": "send", "operationId": op_id(id), "target": target(to),
        "timing": {"kind": "interval", "seconds": 300},
        "expiry": {"kind": "at", "at": "2026-12-02T11:00:00Z"},
        "text": text, "deliveryMode": "queue", "onExisting": "refuse",
    }))
}

pub(super) async fn run(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    caller: &WakeCaller,
    operation: WakeOperation,
    now: EngineTime,
) -> WakeCommandReply {
    let mut tx = lent(connection);
    let reply = S4aWakeService::in_transaction(&mut tx)
        .execute_fixture(caller, operation.clone(), &mut Context { now, ids })
        .await
        .unwrap();
    assert_eq!(reply.subject, operation.subject());
    if let WakeResult::Answered(answer) = &reply.result {
        assert!(answer.answers(&reply.subject), "{answer:?}");
    }
    if let WakeResult::Failed(error) = &reply.result {
        assert!(error.concerns(&reply.subject), "{error:?}");
    }
    reply
}

pub(super) fn answer(reply: WakeCommandReply) -> WakeAnswer {
    match reply.result {
        WakeResult::Answered(answer) => answer,
        WakeResult::Failed(error) => panic!("expected an answer, got {error:?}"),
    }
}

pub(super) fn refused(reply: &WakeCommandReply) -> WakeErrorCode {
    match &reply.result {
        WakeResult::Failed(error) => error.code,
        WakeResult::Answered(answer) => panic!("expected a refusal, got {answer:?}"),
    }
}

pub(super) fn created_wake(reply: WakeCommandReply) -> WakeId {
    let answer = answer(reply);
    let WakeAnswer::Created { wake_id, .. } = answer else {
        panic!("expected a created wake, got {answer:?}");
    };
    wake_id
}

pub(super) async fn count(connection: &mut SqliteConnection, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(connection).await.unwrap()
}

#[tokio::test]
async fn a_wake_is_sent_shown_paused_resumed_and_cancelled_with_one_event_per_change() {
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let reply = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "check the build"),
        at(0),
    )
    .await;
    let WakeAnswer::Created {
        wake_id,
        next_due_at,
        expires_at,
        replaced_wake_id,
        ..
    } = answer(reply)
    else {
        panic!("expected created");
    };
    assert_eq!(
        (next_due_at, expires_at, replaced_wake_id),
        (at(5), at(60), None)
    );

    let shown = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(json!({"kind": "show", "wakeId": wake_id})),
            at(1),
        )
        .await,
    );
    let WakeAnswer::Shown { wake, text } = shown else {
        panic!("expected shown")
    };
    assert_eq!(
        (text.as_str(), wake.state),
        ("check the build", WakeState::Active)
    );

    let pause = json!({"kind": "pause", "operationId": op_id(2), "wakeId": wake_id});
    assert!(matches!(
        answer(run(&mut connection, &mut ids, &creator, operation(pause), at(2)).await),
        WakeAnswer::Paused { .. }
    ));
    let resume = json!({"kind": "resume", "operationId": op_id(3), "wakeId": wake_id});
    let WakeAnswer::Resumed { next_due_at, .. } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(resume),
            at(12),
        )
        .await,
    ) else {
        panic!("expected resumed");
    };
    assert_eq!(
        next_due_at,
        Some(at(15)),
        "paused ticks are skipped, never replayed"
    );
    let cancel = json!({"kind": "cancel", "operationId": op_id(4), "wakeId": wake_id});
    let WakeAnswer::Cancelled {
        delivery_outcome, ..
    } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(cancel),
            at(13),
        )
        .await,
    )
    else {
        panic!("expected cancelled");
    };
    assert_eq!(delivery_outcome, CancelDeliveryOutcome::NoDelivery);
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_events WHERE automation_kind='s4a_wake'"
        )
        .await,
        4
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts"
        )
        .await,
        4
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a' AND state='cancelled'"
        )
        .await,
        1
    );
    // The timer lane never sees an S4a wake: it is neither fired nor judged corrupt there.
    assert_eq!(
        count(&mut connection, "SELECT COUNT(*) FROM wake_due_rows").await,
        0
    );
}

#[tokio::test]
async fn a_repeated_send_is_answered_once_and_a_reused_operation_id_changes_nothing() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    // R6's absent-recipient decision leaves the operation ID unused.
    let refused_first = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "check"),
        at(0),
    )
    .await;
    assert_eq!(
        refused(&refused_first),
        WakeErrorCode::RecipientSessionMissing
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts"
        )
        .await,
        0
    );
    register(&mut connection, "target", 1).await;

    let first = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "check"),
        at(1),
    )
    .await;
    let repeat = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "check"),
        at(2),
    )
    .await;
    assert_eq!(repeat, first, "the repeat returns the recorded receipt");
    let changed = run(
        &mut connection,
        &mut ids,
        &creator,
        send(1, "target", "other text"),
        at(2),
    )
    .await;
    assert_eq!(refused(&changed), WakeErrorCode::OperationIdReused);
    let other_caller = run(
        &mut connection,
        &mut ids,
        &owner(),
        send(1, "target", "check"),
        at(2),
    )
    .await;
    assert_eq!(refused(&other_caller), WakeErrorCode::OperationIdReused);
    let wake_id = created_wake(first);
    let pause_with_send_id = json!({"kind": "pause", "operationId": op_id(1), "wakeId": wake_id});
    let kind_reuse = run(
        &mut connection,
        &mut ids,
        &creator,
        operation(pause_with_send_id),
        at(2),
    )
    .await;
    assert_eq!(refused(&kind_reuse), WakeErrorCode::OperationIdReused);
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE state='active'"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn only_the_creator_the_target_or_the_owner_may_see_or_manage_a_wake() {
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let wake_id = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("creator"),
            send(1, "target", "check"),
            at(0),
        )
        .await,
    );
    let stranger = as_session("stranger");
    let show = json!({"kind": "show", "wakeId": wake_id});
    assert_eq!(
        refused(
            &run(
                &mut connection,
                &mut ids,
                &stranger,
                operation(show.clone()),
                at(1)
            )
            .await
        ),
        WakeErrorCode::NotAuthorized
    );
    let pause = |id| json!({"kind": "pause", "operationId": op_id(id), "wakeId": wake_id});
    assert_eq!(
        refused(
            &run(
                &mut connection,
                &mut ids,
                &stranger,
                operation(pause(2)),
                at(1)
            )
            .await
        ),
        WakeErrorCode::NotAuthorized
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE state='paused'"
        )
        .await,
        0
    );
    for caller in [as_session("target"), owner()] {
        assert!(matches!(
            answer(
                run(
                    &mut connection,
                    &mut ids,
                    &caller,
                    operation(show.clone()),
                    at(1)
                )
                .await
            ),
            WakeAnswer::Shown { .. }
        ));
    }
    assert!(matches!(
        answer(
            run(
                &mut connection,
                &mut ids,
                &as_session("target"),
                operation(pause(3)),
                at(1)
            )
            .await
        ),
        WakeAnswer::Paused { .. }
    ));
    let missing = json!({"kind": "show", "wakeId": op_id(99)});
    assert_eq!(
        refused(
            &run(
                &mut connection,
                &mut ids,
                &owner(),
                operation(missing),
                at(1)
            )
            .await
        ),
        WakeErrorCode::WakeNotFound
    );
}
