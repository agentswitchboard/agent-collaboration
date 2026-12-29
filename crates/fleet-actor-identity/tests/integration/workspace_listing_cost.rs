//! VM cost of the real listing transaction, including machine-session proof and refill.
use super::*;
use fleet_actor_identity::{SessionListMode, SessionListScope};
use sqlx::{AssertSqlSafe, Row};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
impl SessionStoreFixture {
    pub async fn list_sessions(
        &self,
        organization_id: &OrganizationId,
        request: ListSessionsRequest,
        at: i64,
    ) -> Result<ListSessionsPage, SessionListError> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let page = SessionService::in_transaction(&mut lent)
                    .list_sessions(organization_id, request, time(at))
                    .await;
                Ok(match page {
                    Ok(page) => ControlFlow::Continue(page),
                    Err(error) => ControlFlow::Break(error),
                })
            })
            .await;
        store.close().await;
        match result? {
            ControlFlow::Continue(page) => Ok(page),
            ControlFlow::Break(error) => Err(error),
        }
    }
}

async fn measure(size: i64) -> Vec<usize> {
    let mut fixture = SessionStoreFixture::new().await;
    let (caller, secret) = registered(
        fixture
            .apply(Operation::Register(register("listing-caller")), 0)
            .await
            .unwrap(),
    );
    let link = fixture.capture_connection(0).await;
    let other: MachineId = id(20).parse().unwrap();
    let enrollment: EnrollmentId = id(21).try_into().unwrap();
    fixture.add_machine(&other, &enrollment, 22).await;
    fixture.add_workspace(801, "active").await;
    fixture.allow(&other, WORKSPACE).await;
    fixture.allow(&other, 801).await;
    let mut db = fixture.open().await;
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?) INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x',n),'session',?,? FROM seq")
        .bind(size-1).bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut db).await.unwrap();
    let machine = fixture.caller.machine_id.clone();
    let old = "2026-10-01T10:00:00.000Z";
    for (start, end, host, grant, workspace_number, at) in [
        (
            1,
            44,
            &machine,
            &fixture.caller.enrollment_id,
            WORKSPACE,
            FIXED_TIME,
        ),
        (
            45,
            50,
            &other,
            &enrollment,
            WORKSPACE,
            "2026-11-21T10:00:00.000Z",
        ),
        (
            51,
            50 + (size - 51) / 3,
            &other,
            &enrollment,
            801,
            "2026-11-20T10:00:00.000Z",
        ),
        (
            51 + (size - 51) / 3,
            50 + 2 * (size - 51) / 3,
            &other,
            &enrollment,
            WORKSPACE,
            old,
        ),
        (
            51 + 2 * (size - 51) / 3,
            size - 1,
            &machine,
            &fixture.caller.enrollment_id,
            WORKSPACE,
            old,
        ),
    ] {
        sqlx::query(super::super::query_budgets::SEED_SESSIONS)
            .bind(start)
            .bind(end)
            .bind(host.as_str())
            .bind(grant.as_str())
            .bind(id(workspace_number))
            .bind(at)
            .bind(FIXED_TIME)
            .bind(FIXED_TIME)
            .execute(&mut db)
            .await
            .unwrap();
    }
    // One invalid recent sibling must not consume a result position.
    sqlx::query("UPDATE actor_machine_sessions SET agent_program='bad-program' WHERE current_agent_session_id='seeded-44'").execute(&mut db).await.unwrap();
    let mut totals = Vec::new();
    for scope in [
        SessionListScope::Workspace {
            workspace_id: workspace(WORKSPACE),
            machine_id: None,
        },
        SessionListScope::Workspace {
            workspace_id: workspace(WORKSPACE),
            machine_id: Some(machine.clone()),
        },
        SessionListScope::Organization {},
        SessionListScope::Machine {
            machine_id: machine.clone(),
        },
    ] {
        let mut cursor = None;
        for page_number in 0..2 {
            fixture.dispatched_reads();
            let steps = Arc::new(AtomicUsize::new(0));
            let counter = steps.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
            let mut tx = db.begin().await.unwrap();
            let mut loan = SqliteTransaction {
                connection: &mut tx,
                organization: &fixture.organization,
                reads: fixture.reads.clone(),
            };
            let mut service = SessionService::in_transaction(&mut loan);
            if let SessionListScope::Workspace { workspace_id, .. } = &scope {
                let mut context = Context {
                    now: time(0),
                    ids: &mut fixture.ids,
                };
                let authorized = service
                    .workspace_for_remote_caller(&link, &caller, &presented(&secret), &mut context)
                    .await
                    .unwrap();
                assert_eq!(authorized.as_ref(), Some(workspace_id));
            }
            let request = ListSessionsRequest {
                scope: scope.clone(),
                mode: SessionListMode::LastThirtyDays,
                page_size: 25.try_into().unwrap(),
                cursor,
            };
            let result = service
                .list_sessions(&fixture.organization, request, time(0))
                .await
                .unwrap();
            tx.commit().await.unwrap();
            db.lock_handle().await.unwrap().remove_progress_handler();
            let work = steps.load(Ordering::Relaxed);
            assert!(work > 0);
            totals.push(work);
            let expected = match (&scope, page_number) {
                (
                    SessionListScope::Workspace {
                        machine_id: Some(_),
                        ..
                    }
                    | SessionListScope::Machine { .. },
                    1,
                ) => 19,
                _ => 25,
            };
            assert_eq!(
                result.sessions.len(),
                expected,
                "{scope:?} page {page_number}"
            );
            assert!(
                result
                    .sessions
                    .iter()
                    .all(|row| row.registered_at >= time(-30 * 86_400_000))
            );
            cursor = result.next_cursor;
            if page_number == 0 {
                assert!(cursor.is_some());
            }
            let mut plans = vec![];
            for read in fixture.dispatched_reads() {
                if !read.sql.contains("FROM actor_machine_sessions s ")
                    || !read.sql.contains("LEFT JOIN actor_delegates")
                    || !read.sql.contains("ORDER BY")
                {
                    continue;
                }
                let plan = sqlx::query_with(
                    AssertSqlSafe(format!("EXPLAIN QUERY PLAN {}", read.sql)),
                    read.arguments.unwrap_or_default(),
                )
                .fetch_all(&mut db)
                .await
                .unwrap();
                plans.extend(plan.iter().map(|row| row.get::<String, _>("detail")));
            }
            println!(
                "SQLITE-COST-01 rows={size} scope={scope:?} page={page_number} steps={work} plan={plans:?}"
            );
            assert!(
                !plans.is_empty()
                    && plans
                        .iter()
                        .all(|p| !p.contains("TEMP B-TREE") && !p.contains("SCAN s"))
            );
            if let SessionListScope::Workspace { machine_id, .. } = &scope {
                let index = if machine_id.is_some() {
                    "actor_machine_sessions_by_workspace_machine_registered"
                } else {
                    "actor_machine_sessions_by_workspace_registered"
                };
                assert!(plans.iter().any(|p| p.contains(index)));
            }
        }
    }
    totals
}

#[tokio::test]
async fn workspace_and_person_listing_work_stays_bounded_as_unrelated_rows_grow() {
    let small = measure(100).await;
    let large = measure(5000).await;
    assert_eq!(small.len(), 8);
    for (baseline, observed) in small.iter().zip(large) {
        assert!(
            observed < 2 * baseline,
            "VM steps grew from {baseline} to {observed}"
        );
    }
}
