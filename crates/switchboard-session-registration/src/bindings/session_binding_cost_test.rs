//! Count the entire incremental write and read across the two production connections.
use super::*;
use sqlx::{Row, SqliteConnection};
use std::sync::atomic::{AtomicUsize, Ordering};

const CENTRAL: &str = "019abcde-f001-7a23-8b45-6789abcdef25";

async fn measure_steps(connection: &mut SqliteConnection, counter: Arc<AtomicUsize>) {
    connection
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
}

async fn indexed_plan(connection: &mut SqliteConnection, sql: &str, key: &str) {
    let query = format!("EXPLAIN QUERY PLAN {sql}");
    let rows = sqlx::query(sqlx::AssertSqlSafe(query))
        .bind(key)
        .fetch_all(connection)
        .await
        .unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        let detail = row.get::<String, _>("detail");
        eprintln!("{sql}: {detail}");
        assert!(detail.starts_with("SEARCH "), "{detail}");
    }
}

async fn binding_steps(count: i64) -> [usize; 4] {
    let rig = Rig::open().await;
    let id = read_id("zz-target");
    let machine = MACHINE.parse().unwrap();
    rig.record_at_endpoint(id.as_str(), ENDPOINT, Some(StoredHarness::Claude))
        .await;
    rig.bind_to_workspace(id.as_str(), 3).await;
    let steps = Arc::new(AtomicUsize::new(0));
    {
        let mut sessions = rig.sessions.lock().await;
        let db = sessions.binding_cost_connection().await.unwrap();
        let seeded = sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                registration_phase,registration_attachment_json,central_session_id)
            SELECT target_service_id,target_endpoint_id,'other-'||i,working_directory,requested_policy_json,
                created_by_json,approver_json,updated_at_ms,'registered',registration_attachment_json,
                printf('019abcde-f002-7a23-8b45-%012x',i)
            FROM ids CROSS JOIN provider_session_records WHERE target_session_id='zz-target'")
            .bind(count).execute(&mut *db).await.unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(count).unwrap());
        indexed_plan(
            db,
            "SELECT 1 FROM provider_session_records WHERE target_session_id = ? LIMIT 1",
            id.as_str(),
        )
        .await;
        indexed_plan(
            db,
            "SELECT target_session_id FROM provider_session_records WHERE central_session_id = ?",
            CENTRAL,
        )
        .await;
        indexed_plan(db, "SELECT target_service_id,target_endpoint_id,target_session_id,
            registration_phase,registration_attachment_json,registration_launch_json,central_session_id,central_settlement_json
            FROM provider_session_records WHERE target_session_id=? AND registration_phase IS NOT NULL",id.as_str()).await;
        indexed_plan(db, "SELECT target_service_id,target_endpoint_id,registration_phase,registration_attachment_json,
            registration_launch_json,central_session_id,central_settlement_json,attachment_generation
            FROM provider_session_records WHERE target_session_id=? LIMIT 2",id.as_str()).await;
        measure_steps(db, steps.clone()).await;
    }
    {
        let mut credentials = rig.credentials.lock().await;
        let db = credentials.binding_cost_connection().await.unwrap();
        let seeded = sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,workspace_id,
                agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,created_at,updated_at)
            SELECT printf('019abcde-f002-7a23-8b45-%012x',i),machine_id,organization_id,enrollment_id,workspace_id,
                agent_program,endpoint_service_id,endpoint_id,'other-'||i,secret_sealed,created_at,updated_at
            FROM ids CROSS JOIN session_credentials WHERE agent_session_id='zz-target'")
            .bind(count).execute(&mut *db).await.unwrap();
        assert_eq!(seeded.rows_affected(), u64::try_from(count).unwrap());
        indexed_plan(
            db,
            include_str!(
                "../../../switchboard-credentials-store/src/queries/session_binding_id.sql"
            ),
            CENTRAL,
        )
        .await;
        indexed_plan(db, "SELECT central_session_id,machine_id,organization_id,enrollment_id,workspace_id,
            agent_program,endpoint_service_id,endpoint_id,agent_session_id,secret_sealed,attachment_generation,
            secret_generation,created_at,updated_at,desired_state,closed_at_ms FROM session_credentials WHERE agent_session_id = ?",id.as_str()).await;
        measure_steps(db, steps.clone()).await;
    }
    let mut changes = rig.directory.subscribe_commits().await;
    let write = credential_write(
        CENTRAL,
        id.as_str(),
        ENDPOINT,
        StoredCredentialHarness::Claude,
    )
    .with_attachment_generation(4)
    .unwrap();
    rig.credentials
        .lock()
        .await
        .upsert_authorized_session_credential(&write, 1020)
        .await
        .unwrap();
    changes.changed().await.unwrap();
    let BindingChange::Sessions(ids) = rig.directory.take_binding_change(&mut changes).await else {
        panic!("single credential change requested a full snapshot");
    };
    assert_eq!(ids.as_slice(), std::slice::from_ref(&id));
    let binding = rig
        .directory
        .registered_workspace_for_session(&machine, ORG, &ids[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.session_id, id.as_str());
    assert_eq!(binding.attachment_generation, 4);
    assert_eq!(binding.workspace_id.as_str(), WORKSPACE);
    let update = steps.swap(0, Ordering::Relaxed);
    assert!(
        rig.directory
            .registered_workspace_for_session(&machine, ORG, &read_id("zz-unknown"))
            .await
            .unwrap()
            .is_none()
    );
    let miss = steps.swap(0, Ordering::Relaxed);
    assert!(
        rig.credentials
            .lock()
            .await
            .delete_session_credential(&CENTRAL.parse().unwrap())
            .await
            .unwrap()
    );
    changes.changed().await.unwrap();
    assert!(
        matches!(rig.directory.take_binding_change(&mut changes).await, BindingChange::Sessions(ids) if ids.as_slice() == std::slice::from_ref(&id))
    );
    assert!(
        rig.directory
            .registered_workspace_for_session(&machine, ORG, &id)
            .await
            .unwrap()
            .is_none()
    );
    let withdrawal = steps.swap(0, Ordering::Relaxed);
    assert!(
        !rig.credentials
            .lock()
            .await
            .delete_session_credential(&CENTRAL.parse().unwrap())
            .await
            .unwrap()
    );
    let delete_miss = steps.swap(0, Ordering::Relaxed);
    rig.sessions
        .lock()
        .await
        .binding_cost_connection()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    rig.credentials
        .lock()
        .await
        .binding_cost_connection()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    let measured = [update, miss, withdrawal, delete_miss];
    eprintln!(
        "rows={count} SQLite VM steps [update, miss, withdrawal, delete miss] = {measured:?}"
    );
    measured
}

#[tokio::test]
async fn incremental_binding_work_is_independent_of_unrelated_history() {
    let small = binding_steps(100).await;
    let large = binding_steps(5000).await;
    for (before, after) in small.into_iter().zip(large) {
        assert!(
            before > 0 && after > 0 && after < before * 2,
            "{small:?} vs {large:?}"
        );
    }
}
