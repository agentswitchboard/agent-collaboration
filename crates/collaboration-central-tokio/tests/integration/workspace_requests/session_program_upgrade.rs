//! The last released Central store has no custom program columns.
use std::sync::Arc;

use central_engine_model::{Context, EngineTime, IdSource};
use central_link_call_composition::OrganizationLoan;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::open_notice_fixtures as notices;
use collaboration_central_conformance::session_link_scenarios::{
    SESSION_WORKSPACE, session_workspace_batch,
};
use collaboration_central_core::storage_conformance::list_applied_migrations;
use collaboration_central_tokio::ObjectStorage;
use fleet_actor_identity::{
    ListSessionsRequest, RecordedSessionCreator, RegisteredSessionRecord, RegisteredSessionState,
    SessionCallOutcome, SessionListMode, SessionListPageSize, SessionListScope,
    SessionSecretSource, SessionService, SessionServiceError,
};
use fleet_contracts::{ClientId, MachineConnectionAttachment};
use fleet_identity_protocol::{
    AgentProgram, AttachmentGeneration, EndedSessionCause, EnrollmentId, HarnessKind,
    RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind,
    SessionSecret, UnixSeconds,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_machine_login::link_authority::restore_fixture_link;
use fleet_storage_schema::workspace_migrations::central_migrator;
use sqlx::{Connection, Sqlite, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use workspace_ids::{CentralSessionId, SessionRef};

use super::{id, organization, signed, text};

const MACHINE: &str = "019f0000-0000-7000-8000-000000002701";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-000000002702";
const REGISTERED: &str = "2030-03-17T17:46:41.000Z";
const ENDED: &str = "2030-03-17T17:46:42.000Z";
const NOW: &str = "2030-03-17T17:46:43.000Z";

#[tokio::test]
async fn upgrading_from_0_1_254_keeps_session_history_and_delegate_parents_alongside_custom_agents()
{
    assert_session_upgrade(37).await;
}

#[tokio::test]
async fn upgrading_from_open_notice_indexes_keeps_session_history_and_delegate_parents() {
    assert_session_upgrade(39).await;
}

async fn assert_session_upgrade(last_migration: i64) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sessions.sqlite");
    let released = Migrator::with_migrations(
        central_migrator()
            .iter()
            .filter(|step| step.version <= last_migration)
            .cloned()
            .collect(),
    );
    let old = ObjectStorage::new(path.clone(), Arc::new(released));
    let history = old.read(list_applied_migrations()).await.unwrap();
    assert_eq!(history.rows.len(), usize::try_from(last_migration).unwrap());
    seed_released_sessions(&old).await;
    // Both partial indexes cover these existing rows. Central's
    // portable row type carries text and integers, so read the fraction as text.
    const INDEXED_NOTICE: &str = "SELECT i.window_id, i.workspace_id, i.thread_id, d.due_entry_id,
                CAST(d.effective_due_ms AS TEXT), a.next_try_at
         FROM mail_notification_window_items i
         JOIN engine_due_entries d ON d.subject_key=i.window_id AND d.work_kind='notice_window'
         JOIN engine_work_attempts a ON a.subject_key=d.subject_key AND a.machine_kind=d.work_kind
         WHERE i.thread_id IS NOT NULL AND typeof(d.effective_due_ms)='real'";
    let indexed_notice = || Statement {
        sql: INDEXED_NOTICE,
        args: vec![],
    };
    let before = old.read(indexed_notice()).await.unwrap();
    assert_eq!(before.rows.len(), 1);
    old.close().await;

    let upgraded = ObjectStorage::new(path.clone(), Arc::new(central_migrator()));
    let applied = upgraded.read(list_applied_migrations()).await.unwrap();
    assert!(applied.rows.starts_with(&history.rows));
    assert_eq!(applied.rows.len(), central_migrator().iter().count());
    assert_eq!(upgraded.read(indexed_notice()).await.unwrap(), before);
    upgraded.close().await;

    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(true),
    )
    .await
    .unwrap();
    let mut expected = released_history();
    assert_both_lists(&mut connection, &expected).await;
    let custom_id = register_custom_session(&mut connection).await;
    expected.insert(
        0,
        RegisteredSessionRecord {
            registered_at: NOW.parse().unwrap(),
            ..ordinary_record(
                custom_id,
                "custom-session",
                AgentProgram::Custom {
                    id: "atlas".parse().unwrap(),
                    name: "Atlas".parse().unwrap(),
                },
            )
        },
    );
    assert_both_lists(&mut connection, &expected).await;
    connection.close().await.unwrap();
}

fn guarded(sql: &'static str, args: Vec<SqlValue>) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    }
}

async fn seed_released_sessions(store: &ObjectStorage) {
    let mut batch = StatementBatch {
        alarm: AlarmUpdate::Unchanged,
        statements: vec![
            guarded(
                "INSERT INTO signin_organization_identity (id,organization_statement,created_at,updated_at)
                 VALUES (?,'fixture',0,0)",
                vec![text(organization().as_str())],
            ),
            guarded(
                "INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at)
                 VALUES (?1,'Machine','enrolled',1,?2,?2)",
                vec![text(MACHINE), text(REGISTERED)],
            ),
            guarded(
                "INSERT INTO login_machine_approvals (
                    approval_id,request_id,machine_id,label,allowed_workspaces,state,
                    approved_by_person_id,permission_checked,base_generation,code_expires_at,
                    machine_client_id,last_grant_at,created_at,updated_at)
                 VALUES (?1,?2,?3,'Machine','[]','enrolled',?4,'machine:enroll',0,?5,?1,?5,?5,?5)",
                vec![
                    text(ENROLLMENT), text(id::<uuid::Uuid>(2)), text(MACHINE),
                    text(signed::OWNER), text(REGISTERED),
                ],
            ),
        ],
    };
    batch
        .statements
        .extend(session_workspace_batch(MACHINE).statements);
    for sql in [
        notices::OPEN_WINDOW,
        notices::OPEN_ITEM,
        notices::DUE_ENTRY,
        notices::WAITING,
        notices::FRACTIONAL,
    ] {
        batch.statements.push(guarded(sql, vec![]));
    }
    // Preserve the v0.1.254 insert_machine_session.sql layout independently of today's writer.
    for (number, address, program, parent) in [
        (11, "parent", "codex", None),
        (12, "ended", "claude", None),
        (13, "cursor-session", "cursor", None),
        (14, "agy-session", "antigravity", None),
        (15, "child", "claude", Some(11)),
    ] {
        let session = id::<CentralSessionId>(number);
        let (kind, creator) = if parent.is_some() {
            ("delegate", "session")
        } else {
            ("ordinary", "operator")
        };
        batch.statements.extend([
            guarded(
                "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at)
                 VALUES (?1,'session',?2,?2)",
                vec![text(&session), text(REGISTERED)],
            ),
            guarded(
                "INSERT INTO actor_machine_sessions (
                    central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,
                    current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,
                    workspace_id,agent_program,session_kind,creator_kind,creator_actor_id,created_by_person_id,
                    secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?2,?3,?4,1,?5,?6,?7,?8,?9,NULL,
                    'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?10,?10,?10)",
                vec![
                    text(&session), text(MACHINE), text(ENROLLMENT), text(address),
                    text(SESSION_WORKSPACE), text(program), text(kind), text(creator),
                    parent.map_or(SqlValue::Null, |p| text(id::<CentralSessionId>(p))),
                    text(REGISTERED),
                ],
            ),
            guarded(
                "INSERT INTO actor_session_address_claims (
                    claim_id,central_session_id,machine_id,agent_session_id,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?5)",
                vec![
                    text(id::<uuid::Uuid>(100 + number)), text(&session), text(MACHINE),
                    text(address), text(REGISTERED),
                ],
            ),
        ]);
        if let Some(parent) = parent {
            batch.statements.push(guarded(
                "INSERT INTO actor_delegates (delegate_session_id,parent_session_id,created_at,updated_at)
                 VALUES (?1,?2,?3,?3)",
                vec![text(session), text(id::<CentralSessionId>(parent)), text(REGISTERED)],
            ));
        }
    }
    batch.statements.push(guarded(
        "UPDATE actor_machine_sessions
         SET session_state='ended', settled_cause='ended_for_good', settled_at=?1, updated_at=?1
         WHERE central_session_id=?2 AND session_state='active' AND attachment_generation=1",
        vec![text(ENDED), text(id::<CentralSessionId>(12))],
    ));
    assert!(matches!(
        store.run_batch(batch).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
}

fn ordinary_record(
    session_id: CentralSessionId,
    address: &str,
    agent_program: AgentProgram,
) -> RegisteredSessionRecord {
    RegisteredSessionRecord {
        session_id,
        address: SessionRef {
            machine_id: MACHINE.parse().unwrap(),
            session_id: address.parse().unwrap(),
        },
        enrollment_id: EnrollmentId::try_from(ENROLLMENT.to_owned()).unwrap(),
        attachment_generation: AttachmentGeneration::INITIAL,
        workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        agent_program,
        kind: SessionKind::Ordinary {},
        creator: RecordedSessionCreator::Operator,
        state: RegisteredSessionState::Active {},
        registered_at: REGISTERED.parse().unwrap(),
    }
}

fn released_history() -> Vec<RegisteredSessionRecord> {
    vec![
        RegisteredSessionRecord {
            kind: SessionKind::Delegate { parent: id(11) },
            creator: RecordedSessionCreator::Session(id(11)),
            ..ordinary_record(id(15), "child", HarnessKind::Claude.into())
        },
        ordinary_record(id(14), "agy-session", HarnessKind::Antigravity.into()),
        ordinary_record(id(13), "cursor-session", HarnessKind::Cursor.into()),
        RegisteredSessionRecord {
            state: RegisteredSessionState::Ended {
                cause: EndedSessionCause::EndedForGood {},
                at: ENDED.parse().unwrap(),
            },
            ..ordinary_record(id(12), "ended", HarnessKind::Claude.into())
        },
        ordinary_record(id(11), "parent", HarnessKind::Codex.into()),
    ]
}

struct SessionTransaction<'a>(&'a mut SqliteConnection);
impl CentralTransaction for SessionTransaction<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }
    fn rows_affected(result: <Sqlite as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

async fn assert_both_lists(
    connection: &mut SqliteConnection,
    expected: &[RegisteredSessionRecord],
) {
    let org = organization();
    let mut tx = connection.begin().await.unwrap();
    let mut loan = OrganizationLoan::verify(SessionTransaction(&mut tx), &org)
        .await
        .unwrap();
    for scope in [
        SessionListScope::Organization {},
        SessionListScope::Machine {
            machine_id: MACHINE.parse().unwrap(),
        },
    ] {
        let page = SessionService::in_transaction(&mut loan)
            .list_sessions(
                &org,
                ListSessionsRequest {
                    scope,
                    mode: SessionListMode::All,
                    page_size: SessionListPageSize::DEFAULT,
                    cursor: None,
                },
                NOW.parse().unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(page.sessions, expected);
        assert_eq!(page.next_cursor, None);
    }
    tx.commit().await.unwrap();
}

struct SessionIds(u32);
impl IdSource for SessionIds {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        id(self.0)
    }
}

struct SessionSecrets;
impl SessionSecretSource for SessionSecrets {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError> {
        Ok(SessionSecret::from_bytes(&[37; 32]))
    }
}

async fn register_custom_session(connection: &mut SqliteConnection) -> CentralSessionId {
    let org = organization();
    let now: EngineTime = NOW.parse().unwrap();
    let mut tx = connection.begin().await.unwrap();
    let mut loan = OrganizationLoan::verify(SessionTransaction(&mut tx), &org)
        .await
        .unwrap();
    let attachment = MachineConnectionAttachment::from_token_claims(
        org.clone(),
        MACHINE.parse().unwrap(),
        EnrollmentId::try_from(ENROLLMENT.to_owned()).unwrap(),
        ClientId::try_from(ENROLLMENT.to_owned()).unwrap(),
        UnixSeconds(now.timestamp() + 60),
    );
    let Ok(authority) = restore_fixture_link(&mut loan, &attachment, &org, now.timestamp_millis())
        .await
        .unwrap()
    else {
        panic!("the released enrollment must still admit the machine");
    };
    let reply = SessionService::in_transaction(&mut loan)
        .register(
            &authority,
            RegisterFleetSession {
                agent_session_id: "custom-session".parse().unwrap(),
                workspace_id: Some(SESSION_WORKSPACE.parse().unwrap()),
                agent_program: AgentProgram::Custom {
                    id: "atlas".parse().unwrap(),
                    name: "Atlas".parse().unwrap(),
                },
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
            },
            &mut Context {
                now,
                ids: &mut SessionIds(500),
            },
            &mut SessionSecrets,
        )
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        ..
    }) = reply
    else {
        panic!("expected the custom session to register");
    };
    tx.commit().await.unwrap();
    central_session_id
}
