//! The unlocked link authority read against a migrated SQLite central store,
//! through the same read path a reconnecting or renewing machine link takes
//! (`LUNA-651`). A grant committed while the read is in flight must not make
//! the read see the named enrollment before the grant and the current one
//! after it: the machine, the named enrollment and the current enrollment
//! come from one statement, so the read sees the grant in all three or none.
use super::*;
use crate::{MachineLoginService, policy::DecisionTime};
use central_storage::{AlarmUpdate, BatchOutcome, ReadOutcome, StatementBatch};
use fleet_contracts::{DecideMachineToken, MachineConnectionAttachment, MachineTokenDecision};
use fleet_identity_protocol::UnixSeconds;
use fleet_runtime_ports::IdSource;
use fleet_storage_schema::workspace_migrations::central_migrator;
use fleet_store_sqlx::SqliteObjectStore;
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const AT: &str = "2030-03-17T17:46:40.000Z";
const NOW_MS: i64 = 1_900_000_000_000;
const ORGANIZATION: &str = "019a3dce-2000-7000-8000-00000000000f";
const MACHINE: &str = "019a3dce-2000-7000-8000-000000000001";
const APPROVAL: &str = "019a3dce-2000-7000-b000-000000000001";
const ENDED_APPROVAL: &str = "019a3dce-2000-7000-b000-000000000011";
const UNKNOWN: &str = "019a3dce-2000-7000-8000-0000000000ff";
/// A minute after `AT`: the concurrent grant moves `last_grant_at` here.
const LATER_MS: i64 = NOW_MS + 60_000;

/// A migrated store that commits `after_first_read` right after the first read
/// returns, as a grant committed by another task between two reads would.
struct GrantAfterFirstRead {
    store: SqliteObjectStore,
    after_first_read: Mutex<Option<StatementBatch>>,
    reads: AtomicU64,
}

impl CentralStore for GrantAfterFirstRead {
    async fn read_timed_due_entries(
        &self,
        _: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        Err(StoreFailure::Unavailable)
    }

    async fn published_alarm(
        &self,
    ) -> Result<Option<central_engine_model::EngineTime>, StoreFailure> {
        panic!("a link authority read never reads the physical alarm")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let read = self.store.read(statement).await;
        self.reads.fetch_add(1, Ordering::SeqCst);
        let pending = self.after_first_read.lock().unwrap().take();
        if let Some(batch) = pending {
            let committed = self.run_batch(batch).await?;
            assert!(
                matches!(committed, BatchOutcome::Applied { .. }),
                "the concurrent grant must commit: {committed:?}"
            );
        }
        read
    }

    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        self.store
            .run_batch(batch, async |_: &mut sqlx::SqliteConnection| {
                Err(StoreFailure::Unavailable)
            })
            .await
            .map(|(outcome, _)| outcome)
    }
}

struct SequentialIds(AtomicU64);

impl IdSource for SequentialIds {
    fn new_id(&self) -> uuid::Uuid {
        let next = self.0.fetch_add(1, Ordering::SeqCst);
        uuid::Uuid::parse_str(&format!("019a3dce-2000-7000-a000-{next:012x}")).unwrap()
    }
}

/// An enrolled machine (generation 2) whose live enrollment `APPROVAL` was
/// last granted at `AT`, and an earlier enrollment it superseded.
async fn enrolled_store() -> GrantAfterFirstRead {
    let store = SqliteObjectStore::open_and_migrate(Path::new(":memory:"), &central_migrator())
        .await
        .unwrap();
    for sql in [
        "INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?1,'Machine','enrolled',2,?2,?2)",
        "INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES ('019a3dce-2000-7000-b000-000000000001','019a3dce-2000-7000-b000-000000000002',?1,'Machine','[]','enrolled','019a3dce-2000-7000-b000-000000000003','machine:enroll',1,?2,'019a3dce-2000-7000-b000-000000000001',?2,?2,?2)",
        "INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,end_reason,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,ended_at,created_at,updated_at) VALUES ('019a3dce-2000-7000-b000-000000000011','019a3dce-2000-7000-b000-000000000012',?1,'Machine','[]','ended','superseded','019a3dce-2000-7000-b000-000000000003','machine:enroll',0,?2,'019a3dce-2000-7000-b000-000000000011',?2,?2,?2)",
    ] {
        sqlx::query(sql)
            .bind(MACHINE)
            .bind(AT)
            .execute(store.pool())
            .await
            .unwrap();
    }
    GrantAfterFirstRead {
        store,
        after_first_read: Mutex::new(None),
        reads: AtomicU64::new(0),
    }
}

fn organization() -> OrganizationId {
    ORGANIZATION.to_owned().try_into().unwrap()
}

/// The machine link's attachment for `APPROVAL`, valid for ten more minutes.
fn attachment() -> MachineConnectionAttachment {
    MachineConnectionAttachment::from_token_claims(
        organization(),
        MACHINE.parse().unwrap(),
        APPROVAL.to_owned().try_into().unwrap(),
        APPROVAL.to_owned().try_into().unwrap(),
        UnixSeconds(NOW_MS / 1000 + 600),
    )
}

/// The statements of a real token grant to `APPROVAL`'s client at `LATER_MS`,
/// planned before the read starts and not yet committed.
async fn planned_grant(store: &GrantAfterFirstRead) -> StatementBatch {
    let organization = organization();
    let ids = SequentialIds(AtomicU64::new(1));
    let request = DecideMachineToken {
        organization_id: organization.clone(),
        enrollment_id: APPROVAL.to_owned().try_into().unwrap(),
        client_id: APPROVAL.to_owned().try_into().unwrap(),
    };
    let (answer, statements, _) = MachineLoginService::for_organization(store, &organization, &ids)
        .prepare_machine_token(&request, DecisionTime { now_ms: LATER_MS })
        .await
        .unwrap()
        .into_applying();
    assert!(
        matches!(answer, MachineTokenDecision::Grant { .. }),
        "{answer:?}"
    );
    StatementBatch {
        statements,
        alarm: AlarmUpdate::Unchanged,
    }
}

async fn stored_last_grant(store: &GrantAfterFirstRead) -> String {
    sqlx::query_scalar("SELECT last_grant_at FROM login_machine_approvals WHERE approval_id=?1")
        .bind(APPROVAL)
        .fetch_one(store.store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn a_grant_committed_during_an_unlocked_link_restore_never_reads_as_a_corrupt_enrollment() {
    // Arrange: a grant to the same enrollment, committed by the store right
    // after the restore's first read returns.
    let store = enrolled_store().await;
    let before = stored_last_grant(&store).await;
    let grant = planned_grant(&store).await;
    *store.after_first_read.lock().unwrap() = Some(grant);
    let organization = organization();
    let ids = SequentialIds(AtomicU64::new(100));

    // Act: the link restore a reconnecting machine runs without the turn.
    let restored = MachineLoginService::for_organization(&store, &organization, &ids)
        .restore_link(&attachment(), DecisionTime { now_ms: NOW_MS })
        .await;

    // Assert: the grant did commit in the middle of the restore, and the
    // restore still admits the link from one consistent snapshot.
    assert_ne!(
        stored_last_grant(&store).await,
        before,
        "the grant committed"
    );
    assert!(store.after_first_read.lock().unwrap().is_none());
    match restored {
        Ok(Ok(connection)) => assert_eq!(connection.machine_id().as_str(), MACHINE),
        Ok(Err(refused)) => panic!(
            "the restore refused the live link: {:?} ({:?})",
            refused.reason, refused.close
        ),
        Err(failure) => panic!("the restore read a torn authority: {failure:?}"),
    }
}

#[tokio::test]
async fn one_link_authority_read_sees_the_machine_its_named_enrollment_and_its_current_one() {
    let store = enrolled_store().await;
    let machine: MachineId = MACHINE.parse().unwrap();

    // The live enrollment: named and current are the same approval.
    let live = read_authority(&store, &machine, &APPROVAL.to_owned().try_into().unwrap())
        .await
        .unwrap();
    assert_eq!(live.machine().unwrap().generation.get(), 2);
    assert_eq!(
        live.enrollment(),
        Some(live.current().unwrap().enrollment())
    );
    assert_eq!(store.reads.load(Ordering::SeqCst), 1, "one statement");

    // An enrollment it superseded: named, ended, and not the current one.
    let ended = read_authority(
        &store,
        &machine,
        &ENDED_APPROVAL.to_owned().try_into().unwrap(),
    )
    .await
    .unwrap();
    assert!(matches!(
        ended.enrollment().unwrap().state,
        StoredEnrollmentState::Revoked {
            reason: EnrollmentRevocationReason::Superseded {},
            ..
        }
    ));
    assert_eq!(ended.current().unwrap().enrollment().id.as_str(), APPROVAL);

    // A machine and enrollment the store does not hold: nothing at all.
    let unknown = read_authority(
        &store,
        &UNKNOWN.parse().unwrap(),
        &UNKNOWN.to_owned().try_into().unwrap(),
    )
    .await
    .unwrap();
    assert!(unknown.machine().is_none());
    assert!(unknown.enrollment().is_none());
    assert!(unknown.current().is_none());

    // An enrollment of another machine is never this machine's enrollment.
    let foreign = read_authority(
        &store,
        &UNKNOWN.parse().unwrap(),
        &APPROVAL.to_owned().try_into().unwrap(),
    )
    .await
    .unwrap();
    assert!(foreign.machine().is_none());
    assert!(foreign.enrollment().is_none());
}
