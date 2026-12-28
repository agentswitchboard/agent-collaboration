use std::sync::Arc;

use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, Statement, StatementBatch,
    StoreFailure,
};
use collaboration_central_core::storage_conformance;
use collaboration_central_tokio::ObjectStorage;
use fleet_storage_schema::workspace_migrations::central_migrator;
use sqlx::migrate::Migrator;

use super::text;

const WORKSPACE: &str = "019f0000-0000-7000-8000-000000002601";
const HOLDER: &str = "019f0000-0000-7000-8000-000000002602";
const MACHINE: &str = "019f0000-0000-7000-8000-000000002603";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-000000002604";
const OTHER_ENROLLMENT: &str = "019f0000-0000-7000-8000-000000002605";
const ROW: &str = "019f0000-0000-7000-8000-000000002606";
const PARKED: &str = "019f0000-0000-7000-8000-000000002607";
const AT: &str = "2030-03-17T17:46:40.000Z";

fn up_to_25() -> Arc<Migrator> {
    Arc::new(Migrator::with_migrations(
        central_migrator()
            .iter()
            .filter(|step| step.version <= 25)
            .cloned()
            .collect(),
    ))
}

#[tokio::test]
async fn approval_workspace_migration_preserves_exact_binding_and_rolls_back_an_unprovable_one() {
    let root = tempfile::tempdir().unwrap();
    for (name, enrollment) in [("compatible", ENROLLMENT), ("unprovable", OTHER_ENROLLMENT)] {
        let path = root.path().join(format!("{name}.sqlite"));
        let old = ObjectStorage::new(path.clone(), up_to_25());
        let original_history = old
            .read(storage_conformance::list_applied_migrations())
            .await
            .unwrap();
        assert_eq!(original_history.rows.len(), 25);
        seed_approval_rows(&old, enrollment).await;
        old.close().await;

        let upgrade = ObjectStorage::new(path.clone(), Arc::new(central_migrator()));
        let history = upgrade
            .read(storage_conformance::list_applied_migrations())
            .await;
        if enrollment == OTHER_ENROLLMENT {
            assert_eq!(history, Err(StoreFailure::Unavailable));
            upgrade.close().await;

            let reopened = ObjectStorage::new(path, up_to_25());
            assert_eq!(
                reopened
                    .read(storage_conformance::list_applied_migrations())
                    .await
                    .unwrap(),
                original_history
            );
            let bindings = reopened.read(Statement {
                sql: "SELECT record_state, request_kind, enrollment_id FROM approval_requests ORDER BY approval_row_id",
                args: vec![],
            }).await.unwrap();
            assert_eq!(
                bindings.rows,
                [
                    vec![
                        text("waiting"),
                        text("provider_approval"),
                        text(OTHER_ENROLLMENT)
                    ],
                    vec![text("waiting"), text("unproven_call"), text(ENROLLMENT)]
                ]
            );
            reopened.close().await;
            continue;
        }

        let history = history.unwrap();
        assert_eq!(&history.rows[..25], original_history.rows.as_slice());
        assert_eq!(history.rows.len(), central_migrator().iter().count());
        upgrade.close().await;

        let reopened = ObjectStorage::new(path, Arc::new(central_migrator()));
        assert_eq!(
            reopened
                .read(storage_conformance::list_applied_migrations())
                .await
                .unwrap(),
            history
        );
        let provider = reopened.read(Statement {
            sql: "SELECT approval_row_id, workspace_id, origin_kind, machine_id FROM approval_requests",
            args: vec![],
        }).await.unwrap();
        assert_eq!(
            provider.rows,
            [vec![
                text(ROW),
                text(WORKSPACE),
                text("machine_session"),
                text(MACHINE)
            ]]
        );
        let parked = reopened.read(Statement {
            sql: "SELECT approval_row_id, record_state, request_kind FROM approval_lifecycle_requests WHERE request_kind='unproven_call'",
            args: vec![],
        }).await.unwrap();
        assert_eq!(
            parked.rows,
            [vec![text(PARKED), text("waiting"), text("unproven_call")]]
        );
        reopened.close().await;
    }
}

async fn seed_approval_rows(store: &ObjectStorage, enrollment: &str) {
    let guarded = |sql, args| GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    };
    let statements = vec![
        guarded(
            "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?1,'Approval fixture','active',?2,?2)",
            vec![text(WORKSPACE), text(AT)],
        ),
        guarded(
            "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)",
            vec![text(HOLDER), text(AT)],
        ),
        guarded(
            "INSERT INTO actor_machine_sessions (central_session_id,machine_id,enrollment_id,agent_session_id,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'approval-test',?4,'claude','ordinary','external','fixture','confirmed','active',?5,?5,?5)",
            vec![
                text(HOLDER),
                text(MACHINE),
                text(ENROLLMENT),
                text(WORKSPACE),
                text(AT),
            ],
        ),
        guarded(
            "INSERT INTO approval_requests (approval_row_id,organization_id,machine_id,enrollment_id,router_run_id,request_id,contents_digest,record_state,request_kind,holder_session_id,created_at,updated_at) VALUES (?1,'fixture',?2,?3,?4,?5,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','waiting','provider_approval',?6,?7,?7)",
            vec![
                text(ROW),
                text(MACHINE),
                text(enrollment),
                text("019f0000-0000-7000-8000-000000002608"),
                text("019f0000-0000-7000-8000-000000002609"),
                text(HOLDER),
                text(AT),
            ],
        ),
        guarded(
            "INSERT INTO approval_requests (approval_row_id,organization_id,machine_id,enrollment_id,router_run_id,request_id,contents_digest,record_state,request_kind,created_at,updated_at) VALUES (?1,'fixture',?2,?3,?4,?5,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','waiting','unproven_call',?6,?6)",
            vec![
                text(PARKED),
                text(MACHINE),
                text(ENROLLMENT),
                text("019f0000-0000-7000-8000-000000002608"),
                text("019f0000-0000-7000-8000-000000002610"),
                text(AT),
            ],
        ),
    ];
    assert!(matches!(
        store
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
}
