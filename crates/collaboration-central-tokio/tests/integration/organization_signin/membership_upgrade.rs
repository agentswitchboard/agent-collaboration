//! `workspace-collaboration/DEL-04` V6 on Tokio: a real 0001..=0027 Central
//! store with workspaces, reopened by the host onto 0001..=0028.
use super::support::{A, Fixture, Result, Runtime, signed};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_conformance::workspace_membership_upgrade_scenario::{
    MIGRATION_LEDGER, UpgradeFacts, UpgradedCentral, check_membership_upgrade,
};
use collaboration_central_tokio::ObjectStorage;
use fleet_storage_schema::workspace_migrations::{
    SEED_WORKSPACES_BEFORE_MEMBERS, WORKSPACES_BEFORE_MEMBERS, before_workspace_members_migrator,
    central_migrator,
};
use serde_json::Value;
use std::sync::Arc;
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::WorkspaceRole;

struct TokioUpgradedCentral<'fixture> {
    fixture: &'fixture Fixture,
    runtime: Arc<Runtime>,
}

impl UpgradedCentral for TokioUpgradedCentral<'_> {
    fn organization(&self) -> &str {
        A
    }

    fn now_seconds(&self) -> i64 {
        self.fixture.clock_time()
    }

    async fn read(&self, sql: &'static str, args: Vec<SqlValue>) -> Result<ReadOutcome> {
        let store = self.runtime.runtime().statement_host();
        Ok(store.read(Statement { sql, args }).await?)
    }

    async fn write(&self, statement: GuardedStatement) -> Result<()> {
        let outcome = self
            .runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![statement],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        match outcome {
            BatchOutcome::Applied { .. } => Ok(()),
            refused => Err(format!("fixture write refused: {refused:?}").into()),
        }
    }

    async fn active_workspace_roles(
        &self,
        person: &PersonId,
    ) -> Result<std::result::Result<Vec<(WorkspaceId, WorkspaceRole)>, StoreFailure>> {
        let store = self.runtime.runtime().statement_host();
        Ok(collaboration_central_core::read_active_workspace_roles(store, A, person).await)
    }

    async fn person_call(
        &self,
        person: &signed::Person,
        call: &'static str,
        body: Value,
    ) -> Result<Value> {
        self.fixture.person_call(person, call, body).await
    }
}

#[tokio::test]
async fn a_0027_store_with_workspaces_reopens_onto_0028_closed_until_an_owner_adopts_each() -> Result
{
    // Arrange: the organization's store as a 0001..=0027 Central left it.
    let root = collaboration_central_tokio::test_support::socket_root()?;
    let central_root = root.path().join("central");
    std::fs::create_dir_all(&central_root)?;
    let prior = ObjectStorage::new(
        central_root.join(format!("{A}.sqlite")),
        Arc::new(before_workspace_members_migrator()),
    );
    let ledger_before = prior
        .read(Statement {
            sql: MIGRATION_LEDGER,
            args: vec![],
        })
        .await?;
    let seeded = prior
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: SEED_WORKSPACES_BEFORE_MEMBERS,
                    args: vec![],
                },
                expect: RowExpectation::Exactly(2),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    if !matches!(seeded, BatchOutcome::Applied { .. }) {
        return Err(format!("pre-0028 workspaces refused: {seeded:?}").into());
    }
    prior.close().await;

    // Act: the host reopens it with the current migrator, then serves people.
    let fixture = Fixture::open_signin_store(root, signed::ISSUER).await?;
    fixture.ready().await?;
    let central = TokioUpgradedCentral {
        runtime: fixture.runtime(A).await?,
        fixture: &fixture,
    };

    // Assert: the shared V6 scenario, on this store.
    let observed = check_membership_upgrade(
        &central,
        UpgradeFacts {
            ledger_before: &ledger_before,
            migrations_now: central_migrator().iter().count(),
            workspaces: WORKSPACES_BEFORE_MEMBERS,
        },
    )
    .await;
    drop(central);
    fixture.close().await?;
    observed
}
