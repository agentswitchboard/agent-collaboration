use super::{SessionWorkspaceStanding, read_session_workspace_standings_batch};
use crate::{SessionEnrollmentStatus, read_session_enrollments_batch};
use fleet_identity_protocol::UnreadableStanding;
use fleet_lent_transaction::CentralTransaction;
use sqlx::{Connection, Sqlite, SqliteConnection};

struct CountingLoan {
    db: SqliteConnection,
    statements: usize,
}

impl CentralTransaction for CountingLoan {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        self.statements += 1;
        &mut self.db
    }
    fn rows_affected(result: <Sqlite as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

#[tokio::test]
async fn empty_batches_skip_storage_and_duplicates_share_one_read_per_projection() {
    let mut loan = CountingLoan {
        db: SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        statements: 0,
    };
    assert!(
        read_session_enrollments_batch(&mut loan, &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        read_session_workspace_standings_batch(&mut loan, &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(loan.statements, 0);
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut loan.db)
        .await
        .unwrap();
    let machine: workspace_ids::MachineId = "019ac1b0-0000-7000-8000-000000000003".parse().unwrap();
    let enrollment = (
        machine.clone(),
        "019ac1b0-0000-7000-8000-000000000004"
            .to_owned()
            .try_into()
            .unwrap(),
    );
    let enrollments =
        read_session_enrollments_batch(&mut loan, &[enrollment.clone(), enrollment.clone()])
            .await
            .unwrap();
    assert_eq!(
        enrollments,
        std::collections::BTreeMap::from([(enrollment, Ok(SessionEnrollmentStatus::Unavailable))])
    );
    let workspace = "019ac1b0-0000-7000-8000-000000000005";
    let active = (machine.clone(), workspace.parse().unwrap());
    let missing = (
        machine,
        "019ac1b0-0000-7000-8000-000000000006".parse().unwrap(),
    );
    sqlx::query("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?1,'Board','active',?2,?2)").bind(workspace).bind("2026-12-01T00:00:00.000Z").execute(&mut loan.db).await.unwrap();
    let pairs = [active.clone(), missing.clone(), active.clone()];
    let standings = read_session_workspace_standings_batch(&mut loan, &pairs)
        .await
        .unwrap();
    assert_eq!(
        standings,
        std::collections::BTreeMap::from([
            (active.clone(), Ok(SessionWorkspaceStanding::NotAllowed)),
            (missing.clone(), Ok(SessionWorkspaceStanding::Missing))
        ])
    );
    assert_eq!(loan.statements, 2);
    sqlx::query("UPDATE directory_workspaces SET state='bad'")
        .execute(&mut loan.db)
        .await
        .unwrap();
    let standings = read_session_workspace_standings_batch(&mut loan, &pairs)
        .await
        .unwrap();
    assert_eq!(standings[&active], Err(UnreadableStanding));
    assert_eq!(standings[&missing], Ok(SessionWorkspaceStanding::Missing));
    assert!(matches!(
        super::read_session_workspace_standing(&mut loan, &active.0, &active.1).await,
        Err(central_storage::StoreFailure::Corrupt { .. })
    ));
}
