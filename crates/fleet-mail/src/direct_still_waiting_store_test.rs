//! Upgrade a Central store as 0042 left it, then run its real rows to their ending,
//! and prove the still-waiting notice cannot be written twice (messages R10).
use super::TestTx;
use crate::{
    direct_message::DirectMessageEvent,
    direct_store_reads::{StoredDirectState, read_stored_direct_message},
    direct_transition_apply::{AppliedTransition, apply_direct_transition},
    mail_write_failure::DirectApplyFailure,
};
use central_engine_test_support::sqlite::{database, key};
use fleet_runtime_ports::IdSource;
use sqlx::{SqliteConnection, migrate::Migrator};
use std::sync::atomic::{AtomicU32, Ordering};
use workspace_model::{
    Timestamp,
    central_mail::{MessageBody, MessageOutcome, MessageSender, MessageStatus},
};

/// The last Central migration that a release shipped before messages waited seven days.
const LAST_RELEASED_VERSION_BEFORE_STILL_WAITING: i64 = 42;
const START: &str = "1970-01-01T00:00:00.000Z";
const OLD_MARK: &str = "1970-01-01T00:15:00.000Z";
const DEADLINE_MARK: &str = "1970-01-08T00:00:00.000Z";
const DAY_MINUTES: i64 = 24 * 60;

struct MintedIds(AtomicU32);
impl IdSource for MintedIds {
    fn new_id(&self) -> uuid::Uuid {
        key(900 + self.0.fetch_add(1, Ordering::Relaxed))
            .parse()
            .unwrap()
    }
}

fn at(minute: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(minute * 60_000).unwrap()
}

fn current_history() -> Migrator {
    sqlx::migrate!("../fleet-storage-schema/migrations/central")
}

fn history_before_still_waiting() -> Migrator {
    Migrator::with_migrations(
        current_history()
            .iter()
            .filter(|migration| migration.version <= LAST_RELEASED_VERSION_BEFORE_STILL_WAITING)
            .cloned()
            .collect(),
    )
}

async fn execute(db: &mut SqliteConnection, sql: &'static str, values: &[&str]) {
    let mut statement = sqlx::query(sql);
    for value in values {
        statement = statement.bind((*value).to_owned());
    }
    statement.execute(db).await.unwrap();
}

/// A Mac and the registered session that sent every message.
async fn seed_sender(db: &mut SqliteConnection) {
    let (machine, sender, workspace) = (key(2), key(3), key(8));
    execute(
        db,
        "INSERT INTO login_machines(machine_id,label,state,created_at,updated_at) VALUES (?1,'Mac','enrolled',?2,?2)",
        &[&machine, START],
    )
    .await;
    execute(
        db,
        "INSERT INTO directory_workspaces(workspace_id,name,description,state,created_at,updated_at) VALUES (?1,'Home','','active',?2,?2)",
        &[&workspace, START],
    )
    .await;
    execute(
        db,
        "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)",
        &[&sender, START],
    )
    .await;
    execute(
        db,
        "INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'sender',?2,?3,'sender',1,?4,'codex','ordinary','operator','hash','confirmed','active',?5,?5,?5)",
        &[&sender, &machine, &key(9), &workspace, START],
    )
    .await;
}

/// One message with the columns every Central version has stored.
async fn seed_message(db: &mut SqliteConnection, id: u32, state: &str, mark: &str) {
    let sender = serde_json::to_string(&MessageSender::Actor(key(3).parse().unwrap())).unwrap();
    let target = serde_json::json!({"machineId": key(2), "sessionId": "chat"}).to_string();
    execute(
        db,
        r#"INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,
            body,state,created_at,updated_at,cancel_due_at,sender_request_id,delivery_window_ends_at)
           VALUES (?1,?2,?3,?4,'direct','{"kind":"direct","body":"kept","replyTo":null,"delivery":"auto"}',
            ?5,?6,?6,?7,?8,?7)"#,
        &[&key(id), &sender, &key(2), &target, state, START, mark, &key(id + 10)],
    )
    .await;
    if state != "queued" {
        execute(
            db,
            "UPDATE mail_messages SET delivered_arrived_at='1970-01-01T00:01:00.000Z' WHERE message_id=?",
            &[&key(id)],
        )
        .await;
    }
}

async fn stored(db: &mut SqliteConnection, id: u32) -> StoredDirectState {
    read_stored_direct_message(&mut TestTx(db), &key(id).parse().unwrap())
        .await
        .unwrap()
        .unwrap()
}

async fn status(db: &mut SqliteConnection, id: u32) -> MessageStatus {
    stored(db, id)
        .await
        .decode_direct_message()
        .unwrap()
        .lifecycle
        .project_message_status(false)
}

async fn fire(
    db: &mut SqliteConnection,
    observed: &StoredDirectState,
    occurrence: Timestamp,
    now: Timestamp,
    ids: &MintedIds,
) -> Result<AppliedTransition, DirectApplyFailure> {
    apply_direct_transition(
        &mut TestTx(db),
        observed,
        None,
        DirectMessageEvent::Due { occurrence },
        now,
        ids,
    )
    .await
}

async fn told(db: &mut SqliteConnection, id: u32) -> Vec<MessageOutcome> {
    let bodies: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM mail_messages WHERE message_kind='deliveryOutcome' ORDER BY message_id",
    )
    .fetch_all(db)
    .await
    .unwrap();
    bodies
        .iter()
        .filter_map(|body| match serde_json::from_str(body).unwrap() {
            MessageBody::DeliveryOutcome {
                message_id,
                outcome,
                ..
            } if message_id.as_str() == key(id) => Some(outcome),
            _ => None,
        })
        .collect()
}

async fn due_marks(db: &mut SqliteConnection) -> Vec<(String, i64)> {
    sqlx::query_as(
        "SELECT message_id,occurrence_ms FROM direct_message_due_candidates ORDER BY message_id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

async fn entry_marks(db: &mut SqliteConnection, id: u32) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT occurrence_ms FROM engine_due_entries WHERE work_kind='direct_message' AND subject_key=?",
    )
    .bind(key(id))
    .fetch_all(db)
    .await
    .unwrap()
}

#[tokio::test]
async fn messages_accepted_with_fifteen_minutes_keep_their_ending_and_owe_no_notice() {
    // Arrange: what 0042 leaves behind, in every direct state.
    let mut db = database(&history_before_still_waiting()).await;
    seed_sender(&mut db).await;
    for (id, state) in [(4, "queued"), (5, "delivered"), (6, "queued"), (7, "seen")] {
        seed_message(&mut db, id, state, OLD_MARK).await;
    }
    execute(
        &mut db,
        "UPDATE mail_messages SET deadline_settled_at=? WHERE message_id=?",
        &[OLD_MARK, &key(6)],
    )
    .await;
    execute(
        &mut db,
        "UPDATE mail_messages SET seen_completed_at='1970-01-01T00:02:00.000Z' WHERE message_id=?",
        &[&key(7)],
    )
    .await;
    let due_before = due_marks(&mut db).await;
    assert_eq!(due_before, [(key(4), 900_000), (key(5), 900_000)]);

    // Act
    current_history().run(&mut db).await.unwrap();

    // Assert: every row still reads, and the same two rows are due at the same mark.
    assert_eq!(due_marks(&mut db).await, due_before);
    let arrived_at = at(1);
    let expected = [
        (
            4,
            MessageStatus::Sent {
                deadline_passed: false,
            },
        ),
        (
            5,
            MessageStatus::Delivered {
                arrived_at,
                deadline_passed: false,
            },
        ),
        (
            6,
            MessageStatus::Sent {
                deadline_passed: false,
            },
        ),
        (
            7,
            MessageStatus::Seen {
                completed_at: at(2),
            },
        ),
    ];
    for (id, status_before) in expected {
        assert_eq!(status(&mut db, id).await, status_before);
    }

    // The old mark ends each message once, with no still-waiting notice, and stays ended.
    let ids = MintedIds(AtomicU32::new(0));
    for (id, ending) in [
        (4, MessageOutcome::DeliveryNotConfirmed),
        (5, MessageOutcome::DeliveredSeenNotConfirmed { arrived_at }),
    ] {
        let observed = stored(&mut db, id).await;
        assert!(matches!(
            fire(&mut db, &observed, at(15), at(15), &ids).await,
            Ok(AppliedTransition::Changed { .. })
        ));
        let settled = stored(&mut db, id).await;
        assert!(matches!(
            fire(&mut db, &settled, at(15), at(20), &ids).await,
            Ok(AppliedTransition::Settled)
        ));
        assert_eq!(told(&mut db, id).await, [ending]);
    }
    assert!(due_marks(&mut db).await.is_empty());
    assert!(told(&mut db, 6).await.is_empty());
}

#[tokio::test]
async fn one_mark_writes_one_notice_however_many_writers_saw_it_due() {
    // Arrange: a seven-day message at its still-waiting mark, seen by two writers.
    let mut db = database(&current_history()).await;
    seed_sender(&mut db).await;
    seed_message(&mut db, 4, "queued", DEADLINE_MARK).await;
    execute(
        &mut db,
        "UPDATE mail_messages SET cancel_due_at=?1, still_waiting_due_at=?1 WHERE message_id=?2",
        &[OLD_MARK, &key(4)],
    )
    .await;
    let ids = MintedIds(AtomicU32::new(0));
    let observed = stored(&mut db, 4).await;

    // Act
    let first = fire(&mut db, &observed, at(15), at(15), &ids).await;
    let second = fire(&mut db, &observed, at(15), at(15), &ids).await;

    // Assert: the row and its due entry moved together, and the message is still offered.
    assert!(matches!(first, Ok(AppliedTransition::Changed { .. })));
    assert!(matches!(second, Err(DirectApplyFailure::Conflict)));
    let waiting = MessageOutcome::StillWaiting {
        arrived_at: None,
        cutoff: at(7 * DAY_MINUTES),
    };
    assert_eq!(told(&mut db, 4).await, [waiting]);
    let deadline_ms = at(7 * DAY_MINUTES).timestamp_millis();
    assert_eq!(due_marks(&mut db).await, [(key(4), deadline_ms)]);
    assert_eq!(entry_marks(&mut db, 4).await, [deadline_ms]);

    // The deadline ends it once and removes its due entry.
    let observed = stored(&mut db, 4).await;
    let ended = fire(
        &mut db,
        &observed,
        at(7 * DAY_MINUTES),
        at(7 * DAY_MINUTES),
        &ids,
    )
    .await;
    assert!(matches!(ended, Ok(AppliedTransition::Changed { .. })));
    assert_eq!(
        told(&mut db, 4).await,
        [waiting, MessageOutcome::DeliveryNotConfirmed]
    );
    assert!(due_marks(&mut db).await.is_empty());
    assert!(entry_marks(&mut db, 4).await.is_empty());
}
