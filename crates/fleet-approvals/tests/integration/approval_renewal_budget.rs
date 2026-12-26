//! Measure the same statement and bindings that the two hosts use after renewal.
use super::{
    approval_store_cases::{first_holder, raise_and_commit, register},
    fixtures::{HOUR, enrollment, key, provider, session},
    native_approval_store::{NativeApprovalStoreFixture, StoredSessionFacts},
    native_session_approval_fixture::{NativeSessionApprovalFixture, ReadOnlyApprovalStore},
    parent_visibility_budget::sqlite_work,
};
use approval_request_protocol::RaiseReply;
use central_storage::{SqlValue, Statement};
use fleet_approvals::{
    ApprovalApplyingStore, ApprovalApplyingTime, ApprovalHolderAdmission,
    approval_renewal_debt::{RenewalItem, RenewalScan, read_renewal_debt},
};
use fleet_runtime_ports::Clock;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

const SAVED_MS: i64 = 0x019a_c19f_aa00;
const MINUTE: i64 = 60_000;

async fn enrolled_store() -> NativeApprovalStoreFixture {
    let store = NativeApprovalStoreFixture::open_fresh().await;
    store.enable_clock_ids();
    store.provision_organization().await;
    store.clock.set_millis(SAVED_MS);
    register(&store, &first_holder()).await;
    store
        .alter_fixture(include_str!("../fixtures/approval_machine_authority.sql"))
        .await;
    store
}

async fn check_once(
    store: &NativeApprovalStoreFixture,
    excluded: Vec<RenewalItem>,
    expected: bool,
) -> Statement {
    let holder = first_holder();
    let reader = ReadOnlyApprovalStore::new(store);
    let scan = RenewalScan {
        run: Some(holder.run.router_run),
        notices: true,
        excluded,
    };
    let actual = read_renewal_debt(
        &reader,
        &holder.organization_id,
        &holder.run.enrollment,
        scan,
        store.clock.now(),
    )
    .await
    .unwrap();
    assert_eq!(actual, expected);
    let [statement]: [Statement; 1] = reader
        .into_reads()
        .try_into()
        .expect("exactly one renewal read");
    statement
}

#[tokio::test]
async fn renewal_finds_the_moved_parent_until_read_or_ended() {
    let fixture = NativeSessionApprovalFixture::open().await;
    let store = &fixture.store;
    store.clock.set_millis(SAVED_MS);
    let holder = first_holder();
    let parent = session(&enrollment(0xa111, 0xa112), 0xb902);
    let child = session(&holder.run.enrollment, 0xb901);
    store
        .store_session(&holder.organization_id, &parent, None, true)
        .await;
    store
        .store_session(&holder.organization_id, &child, Some(&parent), true)
        .await;
    add_other_macs(store, 1, 999).await;
    store.clock.set_millis(SAVED_MS + 1);
    let request = provider(&key(&holder.run, 0xb903), &child, "Moved parent");
    assert!(matches!(
        raise_and_commit(store, &holder, &request).await.0,
        RaiseReply::Receipt { .. }
    ));
    store.clock.set_millis(SAVED_MS + 1 + 59 * MINUTE);
    check_once(store, vec![], false).await;
    assert!(approval_notice_recovery::recover(&fixture).await.is_empty());

    // The right machine with the old enrollment is still ineligible.
    store.alter_fixture("UPDATE actor_machine_sessions SET current_machine_id='019ac19f-aa00-7000-8000-00000000a101' WHERE central_session_id='019ac19f-aa00-7000-8000-00000000b902'").await;
    check_once(store, vec![], false).await;
    assert!(approval_notice_recovery::recover(&fixture).await.is_empty());

    // Only the session owner moves. The original destination still names the old Mac.
    store
        .alter_fixture(
            "UPDATE actor_machine_sessions SET
        current_machine_id='019ac19f-aa00-7000-8000-00000000a101',
        current_enrollment_id='019ac19f-aa00-7000-8000-00000000a102',
        attachment_generation=attachment_generation+1
        WHERE central_session_id='019ac19f-aa00-7000-8000-00000000b902'",
        )
        .await;
    check_once(store, vec![], true).await;
    assert_eq!(
        approval_notice_recovery::recover(&fixture).await,
        vec![(request.request_id().clone(), parent.session_id.clone())]
    );
    check_once(
        store,
        vec![RenewalItem::Notice(
            request.request_id().clone(),
            parent.session_id,
        )],
        false,
    )
    .await;
    store
        .alter_fixture(
            "UPDATE approval_request_destinations SET first_read_at=created_at
         WHERE session_id='019ac19f-aa00-7000-8000-00000000b902'",
        )
        .await;
    check_once(store, vec![], false).await;
    assert!(approval_notice_recovery::recover(&fixture).await.is_empty());

    store
        .alter_fixture(
            "UPDATE approval_request_destinations SET first_read_at=NULL
         WHERE session_id='019ac19f-aa00-7000-8000-00000000b902';
         UPDATE approval_lifecycle_requests SET record_state='ended', ended_at=created_at,
             delivery_state='received_by_holder'
         WHERE request_id='019ac19f-aa00-7000-8000-00000000b903'",
        )
        .await;
    check_once(store, vec![], false).await;
    assert!(approval_notice_recovery::recover(&fixture).await.is_empty());
    store
        .alter_fixture(
            "UPDATE approval_lifecycle_requests SET delivery_state='owed'
         WHERE request_id='019ac19f-aa00-7000-8000-00000000b903'",
        )
        .await;
    check_once(store, vec![], true).await;
    check_once(
        store,
        vec![RenewalItem::Ending(
            request.request_id().clone(),
            holder.run.router_run,
        )],
        false,
    )
    .await;
}

#[tokio::test]
async fn renewal_finds_a_59_minute_request_minted_during_a_23_hour_rollback() {
    let store = enrolled_store().await;
    let holder = first_holder();
    let parent = session(&holder.run.enrollment, 0xb902);
    let child = session(&holder.run.enrollment, 0xb901);
    store
        .store_session(&holder.organization_id, &parent, None, true)
        .await;
    store
        .store_session(&holder.organization_id, &child, Some(&parent), true)
        .await;
    let (advanced, _) = store
        .apply_on_loan(None, async |loan, _, _| {
            ApprovalApplyingTime::read(loan, store.clock.now())
                .await?
                .persist(loan)
                .await?;
            Ok(())
        })
        .await;
    advanced.unwrap();

    let minted = SAVED_MS - 23 * HOUR;
    store.clock.set_millis(minted);
    let request = provider(&key(&holder.run, 0xb903), &child, "Clock rollback");
    let (raised, _) = store
        .apply_on_loan(None, async |loan, commit, ids| {
            let logical = ApprovalApplyingTime::read(loan, store.clock.now()).await?;
            let mut approvals =
                ApprovalApplyingStore::new(&commit, loan, &StoredSessionFacts, &logical, ids);
            approvals
                .raise_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    Box::new(request),
                )
                .await
        })
        .await;
    let (proof, reply) = raised.unwrap();
    let RaiseReply::Receipt { receipt } = reply.take_fixture_reply(&proof).unwrap() else {
        panic!("expected the request to be saved");
    };
    assert_eq!(receipt.window.raised_at().timestamp_millis(), SAVED_MS);
    let ids = store
        .inspect_rows("SELECT approval_destination_id FROM approval_request_destinations")
        .await;
    let [id] = ids.as_slice() else {
        panic!("expected one destination");
    };
    assert_eq!(
        uuid::Uuid::parse_str(id).unwrap().as_u128() >> 80,
        u128::try_from(SAVED_MS).unwrap()
    );

    store.clock.set_millis(SAVED_MS + 59 * MINUTE);
    // The same request on an older store has the raw ID stamp. The upgrade
    // margin must still include it while the original request waits.
    let legacy =
        uuid::Uuid::from_u128((u128::try_from(minted).unwrap() << 80) | 0x7000_8000_0000_0000_0001);
    let options = SqliteConnectOptions::new().filename(store.database_path());
    let mut db = SqliteConnection::connect_with(&options).await.unwrap();
    let changed =
        sqlx::query("UPDATE approval_request_destinations SET approval_destination_id=?1")
            .bind(legacy.to_string())
            .execute(&mut db)
            .await
            .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    db.close().await.unwrap();
    let statement = check_once(&store, vec![], true).await;
    assert_eq!(
        statement.args.get(3),
        Some(&SqlValue::Integer((25 * HOUR).try_into().unwrap()))
    );
}

async fn add_other_macs(store: &NativeApprovalStoreFixture, first: i64, last: i64) {
    let options = SqliteConnectOptions::new().filename(store.database_path());
    let mut connection = SqliteConnection::connect_with(&options).await.unwrap();
    let count = u64::try_from(last - first + 1).unwrap();
    let requests = sqlx::query(
        "WITH RECURSIVE ids(i) AS (
        SELECT ?1 UNION ALL SELECT i+1 FROM ids WHERE i<?2)
        INSERT INTO approval_lifecycle_requests (
        approval_row_id,organization_id,machine_id,enrollment_id,router_run_id,request_id,
        contents_digest,record_state,deadline_ms,created_at,updated_at)
        SELECT printf('019ac19f-aa00-7000-8100-%012x',i),'019ac19f-aa00-7000-8000-00000000a100',
        printf('019ac19f-aa00-7000-8200-%012x',i),printf('019ac19f-aa00-7000-8300-%012x',i),
        printf('019ac19f-aa00-7000-8400-%012x',i),printf('019ac19f-aa00-7000-8500-%012x',i),
        'fixture','waiting',?3,'2025-11-26T19:24:17.792Z','2025-11-26T19:24:17.792Z' FROM ids",
    )
    .bind(first)
    .bind(last)
    .bind(SAVED_MS + HOUR)
    .execute(&mut connection)
    .await
    .unwrap();
    assert_eq!(requests.rows_affected(), count);
    let destinations = sqlx::query(
        "INSERT INTO approval_request_destinations (
        approval_destination_id,approval_row_id,organization_id,request_id,destination_kind,
        session_machine_id,session_enrollment_id,session_id,raised_notice_at,created_at,updated_at)
        SELECT replace(approval_row_id,'-8100-','-8600-'),approval_row_id,organization_id,request_id,
        'parent_session',machine_id,enrollment_id,replace(approval_row_id,'-8100-','-8700-'),
        created_at,created_at,updated_at FROM approval_lifecycle_requests
        WHERE approval_row_id BETWEEN printf('019ac19f-aa00-7000-8100-%012x',?1)
        AND printf('019ac19f-aa00-7000-8100-%012x',?2)",
    )
    .bind(first)
    .bind(last)
    .execute(&mut connection)
    .await
    .unwrap();
    assert_eq!(destinations.rows_affected(), count);
    let actors = sqlx::query(
        "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
        SELECT session_id,'session',created_at,updated_at FROM approval_request_destinations
        WHERE approval_row_id BETWEEN printf('019ac19f-aa00-7000-8100-%012x',?1)
        AND printf('019ac19f-aa00-7000-8100-%012x',?2)",
    )
    .bind(first)
    .bind(last)
    .execute(&mut connection)
    .await
    .unwrap();
    assert_eq!(actors.rows_affected(), count);
    let sessions = sqlx::query(
        "INSERT INTO actor_machine_sessions (
        central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id,
        current_machine_id, current_enrollment_id, current_agent_session_id,
        workspace_id, agent_program, session_kind, creator_kind, secret_hash, secret_binding_state,
        session_state, registered_at, created_at, updated_at)
        SELECT session_id,session_machine_id,session_enrollment_id,session_id,
        session_machine_id,session_enrollment_id,session_id,
        '019ac19f-aa00-7000-8000-00000000a1f0','codex','ordinary','operator',
        'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',created_at,created_at,updated_at
        FROM approval_request_destinations
        WHERE approval_row_id BETWEEN printf('019ac19f-aa00-7000-8100-%012x',?1)
        AND printf('019ac19f-aa00-7000-8100-%012x',?2)",
    )
    .bind(first)
    .bind(last)
    .execute(&mut connection)
    .await
    .unwrap();
    assert_eq!(sessions.rows_affected(), count);
    connection.close().await.unwrap();
}

const NOTICES: &str = include_str!("../../src/queries/read_approval_notices.sql");

#[test]
fn renewal_and_recovery_use_the_same_floor_and_session_selection() {
    let renewal = include_str!("../../src/queries/read_approval_renewal_debt.sql");
    let (shared, _) = NOTICES
        .split_once("\nSELECT approval_destination_id, approval_row_id")
        .unwrap();
    assert_eq!(
        renewal.split_once(", excluded AS MATERIALIZED").unwrap().0,
        shared
    );
}

async fn measure_miss(store: &NativeApprovalStoreFixture) -> (u64, u64) {
    let statement = check_once(store, vec![], false).await;
    let mut args: Vec<_> = statement.args.iter().take(5).cloned().collect();
    args.push(SqlValue::Integer(100.try_into().unwrap()));
    let recovery = Statement { sql: NOTICES, args };
    (
        measure_statement(store, &statement, true),
        measure_statement(store, &recovery, false),
    )
}

fn measure_statement(
    store: &NativeApprovalStoreFixture,
    statement: &Statement,
    renewal: bool,
) -> u64 {
    let arguments: Vec<_> = statement
        .args
        .iter()
        .map(|arg| match arg {
            SqlValue::Text(text) => text.clone(),
            SqlValue::Integer(number) => number.get().to_string(),
            SqlValue::Null => "NULL".to_owned(),
            SqlValue::Blob(_) => panic!("unexpected approval binding"),
        })
        .collect();
    let (plan, observed, steps) = sqlite_work(
        &store.database_path(),
        statement.sql,
        arguments.iter().map(String::as_str),
    );
    if renewal {
        assert!(
            observed.lines().any(|line| line.trim() == "0"),
            "{observed}"
        );
    } else {
        assert!(
            !observed.lines().any(|line| line
                .split_once('|')
                .is_some_and(|(key, _)| uuid::Uuid::parse_str(key).is_ok())),
            "{observed}"
        );
    }
    if renewal {
        assert!(
            plan.iter().any(|line| line
                .contains("SEARCH approval_lifecycle_requests USING INDEX approval_requests_owed")),
            "{plan:?}"
        );
    }
    for (table, index) in [
        (
            "approval_lifecycle_requests",
            "approval_requests_waiting_deadline",
        ),
        ("s", "actor_machine_sessions_active_by_enrollment"),
        ("d", "approval_destinations_waiting_parent_session"),
        ("r", "sqlite_autoindex_approval_lifecycle_requests_1"),
    ] {
        let search = format!("SEARCH {table} USING");
        assert!(
            plan.iter()
                .any(|line| line.contains(&search) && line.contains(index)),
            "{plan:?}"
        );
    }
    assert!(
        plan.iter()
            .any(|line| line.contains("approval_destination_id>?")),
        "{plan:?}"
    );
    for line in &plan {
        if let Some((_, scan)) = line.split_once("SCAN ") {
            assert!(
                !matches!(
                    scan.split_whitespace().next(),
                    Some(
                        "s" | "d"
                            | "r"
                            | "actor_machine_sessions"
                            | "approval_request_destinations"
                            | "approval_lifecycle_requests"
                    )
                ),
                "{line}"
            );
        }
    }
    assert!(steps > 0);
    steps
}

#[tokio::test]
async fn renewal_work_does_not_grow_with_unrelated_waiting_requests() {
    let store = enrolled_store().await;
    let holder = first_holder();
    let parent = session(&holder.run.enrollment, 0xb902);
    store
        .store_session(&holder.organization_id, &parent, None, true)
        .await;
    add_other_macs(&store, 1, 100).await;
    let small = measure_miss(&store).await;
    add_other_macs(&store, 101, 5000).await;
    let large = measure_miss(&store).await;
    println!(
        "Renewal/recovery VM steps for 100 and 5,000 unrelated requests: {small:?} and {large:?}"
    );
    assert_eq!(small, large);
}

async fn add_history(store: &NativeApprovalStoreFixture, first: i64, last: i64, own: bool) {
    let options = SqliteConnectOptions::new().filename(store.database_path());
    let mut db = SqliteConnection::connect_with(&options).await.unwrap();
    let count = u64::try_from(last - first + 1).unwrap();
    let requests = sqlx::query(
        "WITH RECURSIVE ids(i) AS (SELECT ?1 UNION ALL SELECT i+1 FROM ids WHERE i<?2)
         INSERT INTO approval_lifecycle_requests (approval_row_id, organization_id, machine_id, enrollment_id,
             router_run_id, request_id, contents_digest, record_state, deadline_ms, created_at, updated_at)
         SELECT printf('019a0000-0000-7000-8100-%012x',i),organization_id,machine_id,enrollment_id,
             router_run_id,printf('019a0000-0000-7000-8500-%012x',i),contents_digest,'ended',
             1760940191360,'2025-10-20T05:03:11.360Z','2025-10-20T05:03:11.360Z'
         FROM approval_lifecycle_requests CROSS JOIN ids WHERE record_state='waiting'")
        .bind(first).bind(last).execute(&mut db).await.unwrap();
    assert_eq!(requests.rows_affected(), count);
    let session_id = if own {
        "019ac19f-aa00-7000-8000-00000000b902"
    } else {
        "019ac19f-aa00-7000-8700-000000000001"
    };
    let inserted = sqlx::query(
        "INSERT INTO approval_request_destinations(approval_destination_id, approval_row_id,
             organization_id, request_id, destination_kind, session_machine_id, session_enrollment_id,
             session_id, raised_notice_at, created_at, updated_at)
         SELECT replace(r.approval_row_id,'-8100-','-8600-'),r.approval_row_id,r.organization_id,
             r.request_id,'parent_session',s.current_machine_id,s.current_enrollment_id,s.central_session_id,
             r.created_at,r.created_at,r.updated_at
         FROM approval_lifecycle_requests r CROSS JOIN actor_machine_sessions s
         WHERE s.central_session_id=?3
         AND r.approval_row_id BETWEEN printf('019a0000-0000-7000-8100-%012x',?1)
         AND printf('019a0000-0000-7000-8100-%012x',?2)")
        .bind(first).bind(last).bind(session_id).execute(&mut db).await.unwrap();
    assert_eq!(inserted.rows_affected(), count);
    db.close().await.unwrap();
}

#[tokio::test]
async fn ended_notice_history_does_not_change_renewal_or_recovery_work() {
    for own in [true, false] {
        let store = enrolled_store().await;
        let holder = first_holder();
        let parent = session(&holder.run.enrollment, 0xb902);
        store
            .store_session(&holder.organization_id, &parent, None, true)
            .await;
        // Keep one unrelated request waiting so a no-work shortcut cannot mask a scan.
        add_other_macs(&store, 1, 1).await;
        add_history(&store, 1, 100, own).await;
        let small = measure_miss(&store).await;
        add_history(&store, 101, 50000, own).await;
        let large = measure_miss(&store).await;
        println!(
            "Renewal/recovery VM steps, local={own}, 100 vs 50,000 ended: {small:?} vs {large:?}"
        );
        assert_eq!(small, large);
    }
}

#[path = "approval_notice_recovery.rs"]
mod approval_notice_recovery;
