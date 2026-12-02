//! Whole allowance batches against a migrated SQLite central store, run by
//! the same batch executor the native host commits with. A plan decided when
//! the machine had room, committed after another writer filled it, must roll
//! back entirely at the allowance-room guard.
use super::*;
use crate::{MachineLoginService, PersonWorkspaceAllowance, policy::DecisionTime};
use central_storage::{
    AlarmUpdate, BatchOutcome, ReadOutcome, SafeInteger, Statement, StatementBatch,
};
use fleet_contracts::{DecideDeviceLogin, DeviceLoginDecision};
use fleet_runtime_ports::{CentralStore, IdSource};
use fleet_signin::organization_change::MachineAllowanceState;
use fleet_storage_schema::workspace_migrations::central_migrator;
use fleet_store_sqlx::SqliteObjectStore;
use serde_json::json;
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const AT: &str = "2030-03-17T17:46:40.000Z";
const NOW_MS: i64 = 1_900_000_000_000;
const ORGANIZATION: &str = "019a3dce-2000-7000-8000-00000000000f";
const MACHINE: &str = "019a3dce-2000-7000-8000-000000000001";
const PERSON: &str = "019a3dce-2000-7000-b000-000000000003";

fn workspace(index: i64) -> String {
    format!("019a3dce-2000-7000-8000-{:012x}", 4096 + index)
}

struct MigratedStore(SqliteObjectStore);

impl CentralStore for MigratedStore {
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
        panic!("allowance batches never read the physical alarm")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        self.0.read(statement).await
    }

    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        self.0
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

/// An enrolled machine using workspaces `0..active`, with `spare` more
/// active workspaces in the directory that it does not use.
async fn store_with(active: i64, spare: i64) -> MigratedStore {
    let store = SqliteObjectStore::open_and_migrate(Path::new(":memory:"), &central_migrator())
        .await
        .unwrap();
    for sql in [
        "INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?1,'Machine','enrolled',2,?2,?2)",
        // The machine's live enrollment, completed by its own client.
        "INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES ('019a3dce-2000-7000-b000-000000000001','019a3dce-2000-7000-b000-000000000002',?1,'Machine','[]','enrolled','019a3dce-2000-7000-b000-000000000003','machine:enroll',1,?2,'019a3dce-2000-7000-b000-000000000001',?2,?2,?2)",
    ] {
        sqlx::query(sql)
            .bind(MACHINE)
            .bind(AT)
            .execute(store.pool())
            .await
            .unwrap();
    }
    for (sql, bound) in [
        (
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?3) INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) SELECT printf('019a3dce-2000-7000-8000-%012x', 4096 + i), printf('Workspace %d', i), 'active', ?2, ?2 FROM n",
            active + spare,
        ),
        (
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < ?3) INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) SELECT printf('019a3dce-2000-7000-9000-%012x', i), ?1, printf('019a3dce-2000-7000-8000-%012x', 4096 + i), 'active', 'seed:machineAllowanceChanged', 'person', ?2, ?2 FROM n",
            active,
        ),
    ] {
        sqlx::query(sql)
            .bind(MACHINE)
            .bind(AT)
            .bind(bound)
            .execute(store.pool())
            .await
            .unwrap();
    }
    MigratedStore(store)
}

/// Another writer allows the machine into workspace `index` after the plan.
async fn concurrent_allowance(store: &MigratedStore, index: i64) {
    sqlx::query(
        "INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES ('019a3dce-2000-7000-9fff-000000000001',?1,?2,'active','other:machineAllowanceChanged','person',?3,?3)",
    )
    .bind(MACHINE)
    .bind(workspace(index))
    .bind(AT)
    .execute(store.0.pool())
    .await
    .unwrap();
}

/// Every row an allowance batch could touch.
async fn owning_rows(store: &MigratedStore) -> String {
    sqlx::query_scalar(
        "SELECT json_array((SELECT json_group_array(json_array(label,state,enrollment_generation,updated_at)) FROM login_machines),(SELECT COUNT(*) FROM login_machine_approvals),(SELECT json_group_array(json_array(workspace_id,state,updated_at)) FROM (SELECT * FROM login_machine_allowances ORDER BY workspace_id)),(SELECT COUNT(*) FROM signin_change_records))",
    )
    .fetch_one(store.0.pool())
    .await
    .unwrap()
}

async fn active_pairs(store: &MigratedStore) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM login_machine_allowances WHERE state='active'")
        .fetch_one(store.0.pool())
        .await
        .unwrap()
}

/// Commits `statements` and, when it is refused, checks the room guard
/// refused it and nothing changed.
async fn commit(store: &MigratedStore, statements: Vec<GuardedStatement>) -> BatchOutcome {
    let guard = statements
        .iter()
        .position(|statement| {
            statement.statement.sql == include_str!("queries/guard_active_allowance_limit.sql")
        })
        .expect("an activating batch carries the room guard");
    let before = owning_rows(store).await;
    let outcome = store
        .run_batch(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    if !matches!(outcome, BatchOutcome::Applied { .. }) {
        assert_eq!(
            outcome,
            BatchOutcome::GuardFailed {
                index: u32::try_from(guard).unwrap(),
                rows_affected: 0
            }
        );
        assert_eq!(owning_rows(store).await, before, "the batch rolled back");
    }
    outcome
}

/// An approval of `MACHINE` into workspaces `indices`.
async fn approval_plan(store: &MigratedStore, indices: [i64; 3]) -> Vec<GuardedStatement> {
    let organization = ORGANIZATION.to_owned().try_into().unwrap();
    let ids = SequentialIds(AtomicU64::new(1));
    let request: DecideDeviceLogin = serde_json::from_value(json!({
        "organizationId":ORGANIZATION,"approver":PERSON,"permissionChecked":"machine:enroll",
        "requestId":"019a3dce-2000-7000-b000-000000000010","machineId":MACHINE,"label":"Machine",
        "allowedWorkspaces":indices.map(workspace),
        "approverSecondFactorAt":NOW_MS / 1000 - 10,"codeExpiresAt":NOW_MS / 1000 + 600,
    }))
    .unwrap();
    let (answer, statements, _) = MachineLoginService::for_organization(store, &organization, &ids)
        .prepare_device_login(&request, NOW_MS, DecisionTime { now_ms: NOW_MS })
        .await
        .unwrap()
        .into_applying();
    assert!(
        matches!(answer, DeviceLoginDecision::Approved { .. }),
        "{answer:?}"
    );
    statements
}

#[tokio::test]
async fn an_approval_filling_the_machine_commits_and_a_concurrent_allowance_rolls_it_back() {
    let limit = i64::try_from(MAX_ACTIVE_ALLOWANCES_PER_MACHINE).unwrap();
    for concurrent in [false, true] {
        // Arrange: three activations planned with exactly enough room.
        let store = store_with(limit - 3, 4).await;
        let new = [limit - 3, limit - 2, limit - 1];
        let statements = approval_plan(&store, new).await;
        let bound = SqlValue::Integer(SafeInteger::new(limit + 1 - 3).unwrap());
        assert!(
            statements
                .iter()
                .any(|statement| statement.statement.args == vec![text(MACHINE), bound.clone()])
        );
        if concurrent {
            concurrent_allowance(&store, limit).await;
        }

        // Act
        let outcome = commit(&store, statements).await;

        // Assert: alone it fills the machine; after another allowance it
        // would pass the limit, so nothing of it is written.
        assert_eq!(matches!(outcome, BatchOutcome::Applied { .. }), !concurrent);
        assert_eq!(
            active_pairs(&store).await,
            if concurrent { limit - 2 } else { limit }
        );
    }
}

#[tokio::test]
async fn a_person_allowance_planned_below_the_limit_rolls_back_once_the_machine_is_full() {
    let limit = i64::try_from(MAX_ACTIVE_ALLOWANCES_PER_MACHINE).unwrap();
    for concurrent in [false, true] {
        // Arrange: one activation planned at one under the limit.
        let store = store_with(limit - 1, 2).await;
        let organization = ORGANIZATION.to_owned().try_into().unwrap();
        let ids = SequentialIds(AtomicU64::new(1));
        let (answer, statements, _) =
            MachineLoginService::for_organization(&store, &organization, &ids)
                .prepare_workspace_allowance(
                    &PersonWorkspaceAllowance {
                        operation: "019a3dce-2000-7000-b000-000000000020".parse().unwrap(),
                        person: PERSON.to_owned().try_into().unwrap(),
                        machine_id: MACHINE.parse().unwrap(),
                        workspace_id: workspace(limit - 1).try_into().unwrap(),
                        state: MachineAllowanceState::Active,
                    },
                    DecisionTime { now_ms: NOW_MS },
                )
                .await
                .unwrap()
                .into_applying();
        assert!(
            matches!(
                answer,
                crate::policy::WorkspaceAllowanceAnswer::Applied { .. }
            ),
            "{answer:?}"
        );
        if concurrent {
            concurrent_allowance(&store, limit).await;
        }

        // Act
        let outcome = commit(&store, statements).await;

        // Assert: neither the pair nor its audit record is written.
        assert_eq!(matches!(outcome, BatchOutcome::Applied { .. }), !concurrent);
        assert_eq!(active_pairs(&store).await, limit);
    }
}
