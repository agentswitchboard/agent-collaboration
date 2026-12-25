//! The secret's compare-and-set writes on real SQLite: two decisions taken
//! from one snapshot, a crash-recovery rotation and a first confirmation,
//! never both commit, whichever lands first (F9, D95).
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, SessionKind, SessionSecret};
use fleet_lent_transaction::CentralTransaction;
use sqlx::{Connection, Sqlite, SqliteConnection};

use super::SessionRepository;
use crate::{
    RecordedSessionCreator, RegisteredSession, SecretBindingState, SessionLaunch,
    SessionSecretHash, SessionState,
};

const WORKSPACE: &str = "019ac1b0-0000-7000-8000-000000000005";
const AT: &str = "2026-11-22T10:00:00.000Z";

struct Lent<'a>(&'a mut SqliteConnection);

impl CentralTransaction for Lent<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }
    fn rows_affected(result: <Sqlite as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

async fn migrated() -> SqliteConnection {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut connection)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,'Workspace','active',?,?)",
    )
    .bind(WORKSPACE)
    .bind(AT)
    .bind(AT)
    .execute(&mut connection)
    .await
    .unwrap();
    connection
}

fn when() -> EngineTime {
    AT.parse().unwrap()
}

struct TestIds(u64);
impl central_engine_model::IdSource for TestIds {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        format!("019ac1b0-0000-7000-8000-{:012x}", self.0)
            .parse()
            .unwrap()
    }
}

fn session(secret: u8, binding: SecretBindingState) -> RegisteredSession {
    let launch = SessionLaunch {
        session_id: "019ac1b0-0000-7000-8000-000000000002".parse().unwrap(),
        machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
        enrollment_id: EnrollmentId::try_from("019ac1b0-0000-7000-8000-000000000004".to_owned())
            .unwrap(),
        agent_session_id: "agent-session".parse().unwrap(),
        workspace_id: WORKSPACE.parse().unwrap(),
        creator: RecordedSessionCreator::Operator,
        agent_program: HarnessKind::Codex.into(),
        kind: SessionKind::Ordinary {},
    };
    let attachment = crate::SessionAttachment::initial_from_launch(&launch);
    RegisteredSession {
        launch,
        attachment,
        secret_hash: SessionSecretHash::from_secret(&SessionSecret::from_bytes(&[secret; 32]))
            .unwrap(),
        binding,
        registered_at: when(),
    }
}

async fn stored(connection: &mut SqliteConnection) -> (String, String) {
    sqlx::query_as("SELECT secret_hash, secret_binding_state FROM actor_machine_sessions")
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_rotation_and_a_confirmation_from_one_snapshot_never_both_commit() {
    for rotation_first in [true, false] {
        // Arrange: both decisions read the session unconfirmed with secret 1.
        let mut connection = migrated().await;
        let mut ids = TestIds(100);
        let snapshot = SessionState::Active(session(1, SecretBindingState::Unconfirmed));
        let rotated = SessionState::Active(session(2, SecretBindingState::Unconfirmed));
        let confirmed = SessionState::Active(session(1, SecretBindingState::Confirmed));
        let mut lent = Lent(&mut connection);
        let mut repository = SessionRepository { tx: &mut lent };
        repository
            .persist(&SessionState::Missing, &snapshot, when(), &mut ids)
            .await
            .unwrap();

        // Act
        let (first, second) = if rotation_first {
            (&rotated, &confirmed)
        } else {
            (&confirmed, &rotated)
        };
        let landed = repository.persist(&snapshot, first, when(), &mut ids).await;
        let lost = repository
            .persist(&snapshot, second, when(), &mut ids)
            .await;

        // Assert
        assert!(landed.is_ok(), "{landed:?}");
        assert!(matches!(lost, Err(StoreFailure::Unavailable)), "{lost:?}");
        let (hash, binding) = stored(&mut connection).await;
        let winner = first.session().unwrap();
        assert_eq!(hash, winner.secret_hash.stored());
        assert_eq!(
            binding,
            if rotation_first {
                "unconfirmed"
            } else {
                "confirmed"
            }
        );
    }
}

#[tokio::test]
async fn a_confirmed_or_ended_secret_is_never_rotated() {
    // Arrange
    let mut connection = migrated().await;
    let mut ids = TestIds(200);
    let unconfirmed = SessionState::Active(session(1, SecretBindingState::Unconfirmed));
    let confirmed = SessionState::Active(session(1, SecretBindingState::Confirmed));
    let mut lent = Lent(&mut connection);
    let mut repository = SessionRepository { tx: &mut lent };
    repository
        .persist(&SessionState::Missing, &unconfirmed, when(), &mut ids)
        .await
        .unwrap();
    repository
        .persist(&unconfirmed, &confirmed, when(), &mut ids)
        .await
        .unwrap();

    // Act: a rotation decided before the confirmation landed.
    let stale_rotation = repository
        .persist(
            &unconfirmed,
            &SessionState::Active(session(2, SecretBindingState::Unconfirmed)),
            when(),
            &mut ids,
        )
        .await;
    // A rotation of a confirmed secret is not a transition at all.
    let confirmed_rotation = repository
        .persist(
            &confirmed,
            &SessionState::Active(session(2, SecretBindingState::Confirmed)),
            when(),
            &mut ids,
        )
        .await;

    // Assert
    assert!(matches!(stale_rotation, Err(StoreFailure::Unavailable)));
    assert!(matches!(
        confirmed_rotation,
        Err(StoreFailure::Corrupt { .. })
    ));
    let (hash, binding) = stored(&mut connection).await;
    assert_eq!(
        hash,
        session(1, SecretBindingState::Confirmed)
            .secret_hash
            .stored()
    );
    assert_eq!(binding, "confirmed");
}

impl fleet_lent_transaction::OrganizationTransaction for Lent<'_> {
    fn organization_id(&self) -> &fleet_identity_protocol::OrganizationId {
        static ORG: std::sync::LazyLock<fleet_identity_protocol::OrganizationId> =
            std::sync::LazyLock::new(|| {
                "019ac1b0-0000-7000-8000-000000000007"
                    .to_owned()
                    .try_into()
                    .unwrap()
            });
        &ORG
    }
}

fn fixture_id(number: u32) -> String {
    format!("019ac1b0-0000-7000-8000-{number:012x}")
}

async fn standing_fixture() -> (SqliteConnection, Vec<RegisteredSession>) {
    let mut db = migrated().await;
    let mut sessions = Vec::new();
    let mut ids = TestIds(1000);
    for index in 0..5 {
        let mut record = session(1, SecretBindingState::Confirmed);
        record.launch.session_id = fixture_id(10 + index).parse().unwrap();
        record.launch.agent_session_id = format!("agent-{index}").parse().unwrap();
        record.launch.machine_id = fixture_id(20 + index).parse().unwrap();
        record.launch.enrollment_id = fixture_id(30 + index).try_into().unwrap();
        record.attachment = crate::SessionAttachment::initial_from_launch(&record.launch);
        let machine = record.attachment.machine_id.as_str();
        let enrollment = record.attachment.enrollment_id.as_str();
        sqlx::query("INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?1,'Machine','enrolled',1,?2,?2)")
            .bind(machine).bind(AT).execute(&mut db).await.unwrap();
        if index != 4 {
            sqlx::query("INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?1,?2,?3,'Machine','[]','enrolled',?4,'machine:enroll',0,?5,?1,?5,?5,?5)")
                .bind(enrollment).bind(fixture_id(40+index)).bind(machine).bind(fixture_id(50)).bind(AT).execute(&mut db).await.unwrap();
        }
        if index == 0 {
            sqlx::query("INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (?1,?2,?3,'active',?4,'person',?5,?5)")
                .bind(fixture_id(60)).bind(machine).bind(WORKSPACE).bind(fixture_id(61)).bind(AT).execute(&mut db).await.unwrap();
        }
        if index == 1 {
            sqlx::query("UPDATE login_machine_approvals SET state='ended',end_reason='owner',ended_at=?1,last_grant_at=NULL WHERE approval_id=?2")
                .bind(AT).bind(enrollment).execute(&mut db).await.unwrap();
        }
        let mut tx = Lent(&mut db);
        let mut repository = SessionRepository { tx: &mut tx };
        let mut initial = record.clone();
        initial.binding = SecretBindingState::Unconfirmed;
        let initial = SessionState::Active(initial);
        repository
            .persist(&SessionState::Missing, &initial, when(), &mut ids)
            .await
            .unwrap();
        if index == 3 {
            repository
                .persist(
                    &initial,
                    &SessionState::Ended {
                        session: record.clone(),
                        at: when(),
                        cause: fleet_identity_protocol::EndedSessionCause::EndedForGood {},
                    },
                    when(),
                    &mut ids,
                )
                .await
                .unwrap();
        }
        sessions.push(record);
    }
    (db, sessions)
}

#[test]
fn generated_batches_match_address_reads_on_the_same_snapshot() {
    use fleet_identity_protocol::SessionRecipientStanding as Standing;
    use hegel::generators as gs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (db, sessions) = runtime.block_on(standing_fixture());
    let db = tokio::sync::Mutex::new(db);
    let hits: [AtomicUsize; 6] = std::array::from_fn(|_| AtomicUsize::new(0));
    hegel::Hegel::new(|case: hegel::TestCase| {
        let selected = case.draw(gs::vecs(gs::integers::<usize>().max_value(3)).max_size(12));
        runtime.block_on(async {
            let mut db = db.lock().await;
            let mut transaction = db.begin().await.unwrap();
            let mut loan = Lent(&mut transaction);
            let mut service = crate::SessionService::in_transaction(&mut loan);
            let mut ids = selected
                .iter()
                .map(|&i| sessions[i].launch.session_id.clone())
                .collect::<Vec<_>>();
            let empty = service.recipient_standings_by_ids(&[]).await.unwrap();
            assert!(empty.is_empty());
            ids.push(fixture_id(90).parse().unwrap());
            let records = service.recipient_standings_by_ids(&ids).await.unwrap();
            let unique = selected
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(records.len(), unique.len());
            for i in &unique {
                let session = &sessions[*i];
                let session_id = session.launch.session_id.clone();
                let address = session.attachment.address();
                let single = service.recipient_standing(&address).await.unwrap();
                let expected = match i {
                    0 => Standing::Live {
                        session_id: session_id.clone(),
                    },
                    1 => Standing::Detached {
                        session_id: session_id.clone(),
                    },
                    2 => Standing::WorkspaceNotAllowed,
                    3 => Standing::Ended,
                    _ => panic!("no expected standing for fixture {i}"),
                };
                assert_eq!(single, expected);
                assert_eq!(records[&session_id].as_ref().unwrap().standing, expected);
                assert_eq!(records[&session_id].as_ref().unwrap().address, address);
                hits[*i].fetch_add(1, Ordering::Relaxed);
            }
            if unique.len() < selected.len() {
                hits[4].fetch_add(1, Ordering::Relaxed);
            }
            if unique.is_empty() {
                hits[5].fetch_add(1, Ordering::Relaxed);
            }
            transaction.rollback().await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(100))
    .run();
    eprintln!("batch reach live/detached/denied/ended/duplicate/absent-only: {hits:?}");
    assert!(hits.into_iter().all(|count| count.into_inner() > 0));
}

#[tokio::test]
async fn batch_isolates_missing_enrollment_and_follows_a_moved_session() {
    let (mut db, sessions) = standing_fixture().await;
    let mut tx = Lent(&mut db);
    let mut service = crate::SessionService::in_transaction(&mut tx);
    let id = sessions[2].launch.session_id.clone();
    let bad = service
        .recipient_standings_by_ids(&[id.clone(), sessions[4].launch.session_id.clone()])
        .await;
    let records = bad.unwrap();
    assert!(records[&id].is_ok());
    assert_eq!(
        records[&sessions[4].launch.session_id],
        Err(fleet_identity_protocol::UnreadableStanding)
    );

    let mut moved = sessions[2].clone();
    moved.attachment = sessions[0].attachment.clone();
    moved.attachment.agent_session_id = "moved".parse().unwrap();
    moved.attachment.generation = moved.attachment.generation.next().unwrap();
    moved.binding = SecretBindingState::Unconfirmed;
    SessionRepository { tx: &mut tx }
        .persist(
            &SessionState::Active(sessions[2].clone()),
            &SessionState::Active(moved.clone()),
            when(),
            &mut TestIds(2000),
        )
        .await
        .unwrap();
    let records = crate::SessionService::in_transaction(&mut tx)
        .recipient_standings_by_ids(&[id.clone(), sessions[0].launch.session_id.clone()])
        .await
        .unwrap();
    assert_eq!(
        records[&id].as_ref().unwrap().address,
        moved.attachment.address()
    );
    assert_eq!(
        records[&id].as_ref().unwrap().standing,
        fleet_identity_protocol::SessionRecipientStanding::Live { session_id: id }
    );
}

#[tokio::test]
async fn custom_session_keeps_the_registered_identity_even_for_a_reserved_name() {
    let mut connection = migrated().await;
    let mut lent = Lent(&mut connection);
    let mut repository = SessionRepository { tx: &mut lent };
    let mut original = session(1, SecretBindingState::Unconfirmed);
    let program = fleet_identity_protocol::AgentProgram::Custom {
        id: "my-agent".parse().unwrap(),
        name: "Claude".parse().unwrap(),
    };
    original.launch.agent_program = program.clone();
    let machine = original.launch.machine_id.clone();
    let id = original.launch.session_id.clone();
    repository
        .persist(
            &SessionState::Missing,
            &SessionState::Active(original),
            when(),
            &mut TestIds(300),
        )
        .await
        .unwrap();
    let stored = repository.by_id(&machine, &id).await.unwrap();
    assert_eq!(stored.session().unwrap().launch.agent_program, program);
}

#[tokio::test]
async fn one_malformed_session_enrollment_or_allowance_keeps_other_standings() {
    for sql in [
        "UPDATE actor_machine_sessions SET creator_kind='malformed' WHERE central_session_id=?",
        "UPDATE login_machine_approvals SET state='malformed' WHERE machine_id=?",
        "UPDATE login_machine_allowances SET state='malformed' WHERE machine_id=?",
    ] {
        let (mut db, sessions) = standing_fixture().await;
        let broken = &sessions[0];
        let key = if sql.contains("central_session_id") {
            broken.launch.session_id.as_str()
        } else {
            broken.attachment.machine_id.as_str()
        };
        assert_eq!(
            sqlx::query(sql)
                .bind(key)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
        let mut loan = Lent(&mut db);
        let mut service = crate::SessionService::in_transaction(&mut loan);
        let ids = [
            broken.launch.session_id.clone(),
            sessions[2].launch.session_id.clone(),
        ];
        let records = service.recipient_standings_by_ids(&ids).await.unwrap();
        assert_eq!(
            records[&ids[0]],
            Err(fleet_identity_protocol::UnreadableStanding)
        );
        assert_eq!(
            records[&ids[1]].as_ref().unwrap().address,
            sessions[2].attachment.address()
        );
        assert!(matches!(
            service
                .recipient_standing(&broken.attachment.address())
                .await,
            Err(StoreFailure::Corrupt { .. })
        ));
    }
}
