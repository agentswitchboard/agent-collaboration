//! The machine page read against a migrated SQLite central store, so the
//! page query's own choice of enrollment is what is proven.
use super::*;
use central_storage::{BatchOutcome, ReadOutcome, StatementBatch};
use fleet_storage_schema::workspace_migrations::central_migrator;
use fleet_store_sqlx::SqliteObjectStore;
use std::path::Path;

const AT: &str = "2030-03-17T17:46:40.000Z";

struct MigratedStore(SqliteObjectStore);

impl MigratedStore {
    async fn open() -> Self {
        Self(
            SqliteObjectStore::open_and_migrate(Path::new(":memory:"), &central_migrator())
                .await
                .unwrap(),
        )
    }

    async fn machine(&self, suffix: u16, state: &str, generation: i64) -> String {
        let machine = id(suffix);
        sqlx::query(
            "INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,?,?,?,?,?)",
        )
        .bind(&machine)
        .bind(format!("Machine {suffix}"))
        .bind(state)
        .bind(generation)
        .bind(AT)
        .bind(AT)
        .execute(self.0.pool())
        .await
        .unwrap();
        machine
    }

    /// A directory workspace numbered `suffix`.
    async fn workspace(&self, suffix: u16) -> String {
        let workspace = id(suffix);
        sqlx::query(
            "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,?,'active',?,?)",
        )
        .bind(&workspace)
        .bind(format!("Workspace {suffix}"))
        .bind(AT)
        .bind(AT)
        .execute(self.0.pool())
        .await
        .unwrap();
        workspace
    }

    async fn allowance(&self, machine: &str, workspace: &str, row: u16, state: &str) {
        sqlx::query(
            "INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (?,?,?,?,?,'person',?,?)",
        )
        .bind(id(row))
        .bind(machine)
        .bind(workspace)
        .bind(state)
        .bind(id(row + 1000))
        .bind(AT)
        .bind(AT)
        .execute(self.0.pool())
        .await
        .unwrap();
    }

    /// An enrolled machine with its live enrollment.
    async fn enrolled(&self, suffix: u16) -> String {
        let machine = self.machine(suffix, "enrolled", 1).await;
        self.approval(&machine, suffix + 100, "enrolled", 0).await;
        machine
    }

    /// An approval of `machine` at `base_generation`; a completed one names
    /// its client.
    async fn approval(&self, machine: &str, approval: u16, state: &str, base_generation: i64) {
        let completed = state != "approved" && state != "lapsed";
        sqlx::query(
            "INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,created_at,updated_at) VALUES (?,?,?,'Machine','[]',?,?,'machine:enroll',?,?,?,?,?)",
        )
        .bind(id(approval))
        .bind(id(approval + 1000))
        .bind(machine)
        .bind(if state == "lapsed" { "ended" } else { state })
        .bind(id(4000))
        .bind(base_generation)
        .bind(AT)
        .bind(completed.then(|| id(approval + 2000)))
        .bind(AT)
        .bind(AT)
        .execute(self.0.pool())
        .await
        .unwrap();
    }
}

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
        panic!("listing machines never reads the physical alarm")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        self.0.read(statement).await
    }

    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("listing machines must never write")
    }
}

fn id(suffix: u16) -> String {
    format!("019a3dce-2000-7000-8000-{suffix:012x}")
}

async fn page(store: &MigratedStore) -> Result<OrganizationMachineRecordPage, StoreFailure> {
    read_organization_machine_page(
        store,
        None,
        100,
        MachineListFilter::All,
        &MachineWorkspaceScope::Every,
    )
    .await
}

#[tokio::test]
async fn a_joined_scope_pages_only_machines_allowed_into_it_and_only_those_allowances() {
    // Arrange: machine 1 is allowed into the joined and a hidden workspace,
    // machine 2 only into the hidden one, machine 3 into the joined one, and
    // machine 4's joined allowance is withdrawn.
    let store = MigratedStore::open().await;
    let joined = store.workspace(50).await;
    let hidden = store.workspace(51).await;
    let first = store.enrolled(1).await;
    let hidden_only = store.enrolled(2).await;
    let third = store.enrolled(3).await;
    let withdrawn = store.enrolled(4).await;
    store.allowance(&first, &joined, 500, "active").await;
    store.allowance(&first, &hidden, 501, "active").await;
    store.allowance(&hidden_only, &hidden, 502, "active").await;
    store.allowance(&third, &joined, 503, "active").await;
    store.allowance(&withdrawn, &joined, 504, "withdrawn").await;
    let scope = MachineWorkspaceScope::Joined(vec![WorkspaceId::try_from(joined.clone()).unwrap()]);
    let read = |after: Option<MachineId>| {
        let scope = scope.clone();
        let store = &store;
        async move {
            read_organization_machine_page(store, after.as_ref(), 1, MachineListFilter::All, &scope)
                .await
                .unwrap()
        }
    };

    // Act: page one machine at a time.
    let page_one = read(None).await;
    let page_two = read(page_one.next.clone()).await;

    // Assert: the hidden-only machine never fills a page or moves its cursor.
    let listed = |page: &OrganizationMachineRecordPage| -> Vec<(String, Vec<String>)> {
        page.machines
            .iter()
            .map(|machine| {
                (
                    machine.machine_id.as_str().to_owned(),
                    machine
                        .allowed_workspaces
                        .iter()
                        .map(|allowance| allowance.workspace_id.as_str().to_owned())
                        .collect(),
                )
            })
            .collect()
    };
    assert_eq!(
        listed(&page_one),
        vec![(first.clone(), vec![joined.clone()])]
    );
    assert_eq!(
        page_one.next.as_ref().map(MachineId::as_str),
        Some(first.as_str())
    );
    assert_eq!(listed(&page_two), vec![(third, vec![joined])]);
    assert_eq!(page_two.next, None);
    let unscoped = page(&store).await.unwrap();
    assert_eq!(unscoped.machines.len(), 4);
    let nothing = read_organization_machine_page(
        &store,
        None,
        100,
        MachineListFilter::All,
        &MachineWorkspaceScope::Joined(Vec::new()),
    )
    .await
    .unwrap();
    assert!(nothing.machines.is_empty() && nothing.next.is_none());
}

#[tokio::test]
async fn an_enrolled_machine_names_its_live_enrollment() {
    // Arrange: an ended earlier enrollment sorts after the live one by id.
    let store = MigratedStore::open().await;
    let machine = store.machine(1, "enrolled", 2).await;
    store.approval(&machine, 900, "ended", 0).await;
    store.approval(&machine, 100, "enrolled", 1).await;

    // Act
    let page = page(&store).await.unwrap();

    // Assert
    assert_eq!(page.machines.len(), 1);
    assert_eq!(page.machines[0].enrollment_id.as_str(), id(100));
}

#[tokio::test]
async fn an_enrolled_machine_without_its_live_enrollment_is_corrupt_not_its_last_ended_one() {
    // Arrange: one machine has only an ended enrollment; another's enrolled
    // approval did not activate the machine's current generation.
    let cases = [
        (vec![("ended", 0)], 1),
        (vec![("ended", 0), ("enrolled", 0)], 2),
    ];
    for (approvals, generation) in cases {
        let store = MigratedStore::open().await;
        let machine = store.machine(1, "enrolled", generation).await;
        for (approval, (state, base)) in (100..).zip(approvals) {
            store.approval(&machine, approval, state, base).await;
        }

        // Act
        let good = store.enrolled(8).await;
        let result = page(&store).await.unwrap();
        assert_eq!(result.skipped.count(), 1);
        assert_eq!(result.machines.len(), 1);
        assert_eq!(result.machines[0].machine_id.as_str(), good);
    }
}

#[tokio::test]
async fn a_revoked_machine_names_its_highest_generation_completed_enrollment_whatever_the_id_order()
{
    // Arrange: id order is the reverse of generation order, and an approval
    // that never completed sits at the highest base generation.
    let store = MigratedStore::open().await;
    let machine = store.machine(1, "revoked", 5).await;
    store.approval(&machine, 300, "ended", 0).await;
    store.approval(&machine, 200, "ended", 1).await;
    store.approval(&machine, 100, "ended", 3).await;
    store.approval(&machine, 400, "lapsed", 4).await;

    // Act
    let page = page(&store).await.unwrap();

    // Assert
    assert_eq!(page.machines.len(), 1);
    assert_eq!(page.machines[0].state, MachineState::Revoked);
    assert_eq!(page.machines[0].enrollment_id.as_str(), id(100));
}
