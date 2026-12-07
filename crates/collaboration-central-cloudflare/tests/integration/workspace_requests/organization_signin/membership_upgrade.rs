//! `workspace-collaboration/DEL-04` V6 on Workerd: a real 0001..=0027 Central
//! Durable Object store with workspaces, reopened by the object onto
//! 0001..=0028.
use super::support::{Fixture, ORG, REVISIONS};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, SqlValue, Statement, StatementBatch,
    StoreFailure,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{self as signed, NOW_SECONDS, Person},
    workspace_membership_upgrade_scenario::{
        UpgradeFacts, UpgradedCentral, check_membership_upgrade,
    },
};
use fleet_storage_schema::workspace_migrations::{WORKSPACES_BEFORE_MEMBERS, central_migrator};
use serde_json::{Value, json};
use workspace_ids::{PersonId, WorkspaceId};
use workspace_model::workspace_membership::WorkspaceRole;

struct WorkerdUpgradedCentral<'fixture> {
    fixture: &'fixture Fixture,
}

impl UpgradedCentral for WorkerdUpgradedCentral<'_> {
    fn organization(&self) -> &str {
        ORG
    }

    fn now_seconds(&self) -> i64 {
        self.fixture.clock_time()
    }

    async fn read(&self, sql: &'static str, args: Vec<SqlValue>) -> Result<ReadOutcome> {
        let runtime = self.fixture.runtime().await;
        Ok(runtime.read(Statement { sql, args }).await?)
    }

    async fn write(&self, statement: GuardedStatement) -> Result<()> {
        let outcome = self
            .fixture
            .runtime()
            .await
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
        Ok(self
            .fixture
            .runtime()
            .await
            .control("raw-active-workspace-roles", &(ORG, person))
            .await?)
    }

    async fn person_call(&self, person: &Person, call: &'static str, body: Value) -> Result<Value> {
        self.fixture.person_call(person, call, body).await
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Provisioning and floor delivery are fixture preconditions; the scenario's own failures propagate."
)]
#[tokio::test]
async fn a_0027_store_with_workspaces_reopens_onto_0028_closed_until_an_owner_adopts_each()
-> Result<()> {
    // Arrange: the object's store as a 0001..=0027 Central left it, reopened.
    let (fixture, ledger_before) = Fixture::new_before_workspace_members().await;
    assert_eq!(fixture.provision().await.0, 200);
    fixture.floors().await;
    let member_floor = json!({"kind":"person","organizationId":ORG,"personId":signed::MEMBER,
        "subjectId":signed::MEMBER_SUBJECT,"revision":1,"state":"active"});
    assert_eq!(fixture.post(REVISIONS, &member_floor).await.0, 200);
    assert_eq!(fixture.clock_time(), NOW_SECONDS);

    // Act and assert: the shared V6 scenario, on this store.
    let observed = check_membership_upgrade(
        &WorkerdUpgradedCentral { fixture: &fixture },
        UpgradeFacts {
            ledger_before: &ledger_before,
            migrations_now: central_migrator().iter().count(),
            workspaces: WORKSPACES_BEFORE_MEMBERS,
        },
    )
    .await;
    fixture.close().await;
    observed
}
