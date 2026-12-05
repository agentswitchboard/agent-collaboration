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
        agent_program: HarnessKind::Codex,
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
