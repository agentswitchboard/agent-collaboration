use std::{ffi::OsString, path::Path, process::Command};

use fleet_actor_identity::{
    ListSessionsRequest, LiveSessionFacts, SessionAvailability, SessionListMode,
    SessionListPageSize, SessionListScope,
};
use fleet_identity_protocol::{
    BindFleetSession, CreateSessionKind, EndFleetSession, EndSessionTarget, EnrollmentId,
    PresentedSessionSecret, RouterEndCause, SessionCreator,
};
use sqlx::{Arguments, AssertSqlSafe, Connection, Row, SqliteConnection};
use workspace_ids::MachineId;

use super::{
    enrollment_endings::replace_enrollment,
    fixtures::{FIXED_TIME, Operation, SessionStoreFixture, create, id, reservation},
};

const FIND_ADDRESS: &str = include_str!("../../src/queries/session_at_address.sql");

struct BudgetSample {
    _directory: tempfile::TempDir,
    snapshot: std::path::PathBuf,
}

impl BudgetSample {
    fn begin(store: &SessionStoreFixture) -> Self {
        store.dispatched_reads();
        let directory = tempfile::tempdir().unwrap();
        let snapshot = directory.path().join("before-operation.sqlite");
        std::fs::copy(store.database_path(), &snapshot).unwrap();
        Self {
            _directory: directory,
            snapshot,
        }
    }

    async fn count(self, store: &SessionStoreFixture, address_only: bool) -> u64 {
        let shell = std::env::var_os("SESSION_SQLITE_SCAN_CLI")
            .unwrap_or_else(|| OsString::from("sqlite3"));
        let reads = store.dispatched_reads();
        let selected: Vec<_> = reads
            .into_iter()
            .filter(|read| !address_only || read.sql.trim() == FIND_ADDRESS.trim())
            .collect();
        assert!(
            !selected.is_empty(),
            "the service dispatched no measured reads"
        );
        if address_only {
            assert_eq!(selected.len(), 1, "address lookup dispatch count");
        }
        let mut counted = 0;
        let mut binding_reader = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        for read in selected {
            let bindings = quoted_bindings(&mut binding_reader, read.arguments).await;
            counted += sqlite_loop_visits(&shell, &self.snapshot, &read.sql, &bindings);
        }
        counted
    }
}

// Decode the original encoded SQLx arguments without reconstructing their identities.
async fn quoted_bindings(
    connection: &mut SqliteConnection,
    arguments: Option<sqlx::sqlite::SqliteArguments>,
) -> Vec<String> {
    let Some(arguments) = arguments else {
        return Vec::new();
    };
    let count = arguments.len();
    if count == 0 {
        return Vec::new();
    }
    let fields = (1..=count)
        .map(|index| format!("quote(?{index})"))
        .collect::<Vec<_>>()
        .join(", ");
    let row = sqlx::query_with(AssertSqlSafe(format!("SELECT {fields}")), arguments)
        .fetch_one(connection)
        .await
        .unwrap();
    (0..count).map(|index| row.get(index)).collect()
}

// The case owns an isolated pre-operation snapshot. Replaying the observed reads
// with their original binds preserves an address miss even when Bind inserts it.
fn sqlite_loop_visits(shell: &OsString, database: &Path, sql: &str, bindings: &[String]) -> u64 {
    let mut command = Command::new(shell);
    command
        .arg("-batch")
        .arg("-readonly")
        .arg(database)
        .arg(".parameter init");
    for (position, quoted) in bindings.iter().enumerate() {
        let escaped = quoted.replace('\\', "\\\\").replace('"', "\\\"");
        command.arg(format!(".parameter set ?{} \"{escaped}\"", position + 1));
    }
    let output = command
        .arg(".scanstats on")
        .arg(sql)
        .output()
        .unwrap_or_else(|error| {
            panic!("native row counter requires a SQLite 3 shell with scan status: {error}")
        });
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let visits = stdout
        .lines()
        .filter_map(|line| line.rsplit_once("rows="))
        .map(|(_, count)| count.trim_end_matches(')').trim().parse::<u64>().unwrap())
        .collect::<Vec<_>>();
    assert!(
        !visits.is_empty(),
        "SQLite scan status did not report loop visits for {sql:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    visits.into_iter().sum()
}

#[tokio::test]
async fn service_dispatches_bounded_reads_at_twenty_and_ten_thousand_rows() {
    for size in [20_i64, 10_000] {
        let mut store = SessionStoreFixture::new().await;
        let mut connection = store.open().await;
        // Fill with rows of the same machine so an unindexed machine scan cannot pass.
        sqlx::query("WITH RECURSIVE fixture_seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM fixture_seq")
            .bind(size - 2).bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
        sqlx::query("WITH RECURSIVE fixture_seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('unrelated-%d', n),printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active',?,?,?,? FROM fixture_seq")
            .bind(size - 2).bind(store.caller.machine_id.as_str()).bind(store.caller.enrollment_id.as_str())
            .bind("2026-11-22T10:10:00.000Z").bind(FIXED_TIME).bind(FIXED_TIME).bind(FIXED_TIME)
            .execute(&mut connection).await.unwrap();
        connection.close().await.unwrap();

        let (parent, parent_secret) = reservation(
            store
                .apply(Operation::Create(create(10, 1)), 0)
                .await
                .unwrap(),
        );
        let sample = BudgetSample::begin(&store);
        store
            .apply(
                Operation::Bind(BindFleetSession {
                    session_id: parent.clone(),
                    harness_session_id: "budget-parent".parse().unwrap(),
                    secret: parent_secret.clone(),
                }),
                0,
            )
            .await
            .unwrap();
        let address_missing = sample.count(&store, true).await;
        assert!(address_missing <= 1);

        let mut delegate_create = create(11, 1);
        delegate_create.creator = SessionCreator::Session {
            session_id: parent.clone(),
            presented: PresentedSessionSecret::Secret {
                secret: parent_secret,
            },
        };
        delegate_create.session_kind = CreateSessionKind::Delegate {
            parent: parent.clone(),
        };
        let (delegate, delegate_secret) = reservation(
            store
                .apply(Operation::Create(delegate_create), 0)
                .await
                .unwrap(),
        );
        let sample = BudgetSample::begin(&store);
        store
            .apply(
                Operation::Bind(BindFleetSession {
                    session_id: delegate.clone(),
                    harness_session_id: "budget-parent".parse().unwrap(),
                    secret: delegate_secret.clone(),
                }),
                0,
            )
            .await
            .unwrap();
        let address_found = sample.count(&store, true).await;
        assert!(address_found <= 2);
        store
            .apply(
                Operation::Bind(BindFleetSession {
                    session_id: delegate.clone(),
                    harness_session_id: "budget-child".parse().unwrap(),
                    secret: delegate_secret,
                }),
                0,
            )
            .await
            .unwrap();

        let sample = BudgetSample::begin(&store);
        assert!(
            matches!(store.facts(&delegate).await, SessionAvailability::Live(LiveSessionFacts::Delegate { parent: recorded })
            if recorded.session_id == parent)
        );
        let live_delegate = sample.count(&store, false).await;
        assert!(live_delegate <= 5);

        let sample = BudgetSample::begin(&store);
        assert_eq!(
            store.facts(&parent).await,
            SessionAvailability::Live(LiveSessionFacts::Owner)
        );
        let live = sample.count(&store, false).await;
        assert!(live <= 5);
        store
            .apply(
                Operation::End(EndFleetSession {
                    target: EndSessionTarget::CentralId {
                        session_id: parent.clone(),
                    },
                    cause: RouterEndCause::EndedForGood {},
                }),
                1,
            )
            .await
            .unwrap();
        let sample = BudgetSample::begin(&store);
        assert_eq!(store.facts(&parent).await, SessionAvailability::Unavailable);
        let ended = sample.count(&store, false).await;
        assert!(ended <= 3);
        let sample = BudgetSample::begin(&store);
        assert_eq!(
            store.facts(&id(999).parse().unwrap()).await,
            SessionAvailability::Unavailable
        );
        let missing = sample.count(&store, false).await;
        assert!(missing <= 1);

        let prior_enrollment = store.caller.enrollment_id.clone();
        replace_enrollment(&mut store, "idle", "2026-11-22T10:00:00.002Z").await;
        store.caller.enrollment_id = prior_enrollment;
        let sample = BudgetSample::begin(&store);
        assert_eq!(
            store.facts(&delegate).await,
            SessionAvailability::Unavailable
        );
        let ended_delegate = sample.count(&store, false).await;
        assert!(ended_delegate <= 3);
        println!(
            "{size} sessions: address found/missing {address_found}/{address_missing}; ordinary admission live/ended/missing {live}/{ended}/{missing}; delegate admission live/ended-enrollment {live_delegate}/{ended_delegate}"
        );
    }
}

#[tokio::test]
async fn list_queries_stay_within_row_ceilings_at_ten_thousand_actors_and_fail_without_indexes() {
    let store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let machine_a = store.caller.machine_id.clone();
    let machine_b: MachineId = id(20).parse().unwrap();
    let enrollment_b: EnrollmentId = id(21).try_into().unwrap();
    store.add_machine(&machine_b, &enrollment_b, 22).await;

    // Seed 10,000 actors:
    // - 1..=1000: machine A recent bound sessions (newest 25 include delegates)
    // - 1001..=9500: machine B bound sessions (mix of recent and >30d old)
    // - 9501..=10000: machine A reserved (unbound) sessions
    let mut connection = store.open().await;
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM seq")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    // Machine A bound sessions (1..=1000)
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 1000) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('ma-%d', n),printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active','2026-11-22T10:10:00.000Z',printf('2026-11-22T09:%02d:%02d.000Z', (n / 60) % 60, n % 60),?,? FROM seq")
        .bind(machine_a.as_str()).bind(store.caller.enrollment_id.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    // Machine B bound sessions (1001..=9500), mostly older than 30 days plus some recent
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1001 UNION ALL SELECT n + 1 FROM seq WHERE n < 9500) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,printf('mb-%d', n),printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'claude','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active',CASE WHEN n > 9400 THEN '2026-11-22T10:10:00.000Z' ELSE '2026-10-10T10:10:00.000Z' END,CASE WHEN n > 9400 THEN printf('2026-11-22T09:50:%02d.000Z', n % 60) ELSE '2026-10-10T10:00:00.000Z' END,?,? FROM seq")
        .bind(machine_b.as_str()).bind(enrollment_b.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    // Reserved (unbound) sessions (9501..=10000)
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 9501 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?,?,NULL,printf('019cc1c0-0000-7000-8000-%012x', n),'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'cursor','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','reserved','2026-11-22T10:10:00.000Z',NULL,?,? FROM seq")
        .bind(machine_a.as_str()).bind(store.caller.enrollment_id.as_str())
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    // Mark 5 of machine A's newest sessions as delegates of session #1.
    sqlx::query("UPDATE actor_sessions SET session_kind='delegate', creator_kind='session', creator_actor_id='019bc1c0-0000-7000-8000-000000000001' WHERE actor_id IN ('019bc1c0-0000-7000-8000-0000000003e0','019bc1c0-0000-7000-8000-0000000003e1','019bc1c0-0000-7000-8000-0000000003e2','019bc1c0-0000-7000-8000-0000000003e3','019bc1c0-0000-7000-8000-0000000003e4')")
        .execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO actor_delegates (actor_id,parent_actor_id,created_at,updated_at) SELECT actor_id,'019bc1c0-0000-7000-8000-000000000001',?,? FROM actor_sessions WHERE session_kind='delegate'")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    connection.close().await.unwrap();

    // 1. Organization list first page (25) and next page (25)
    let sample = BudgetSample::begin(&store);
    let org_first = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            0,
        )
        .await
        .unwrap();
    let org_first_reads = sample.count(&store, false).await;
    assert_eq!(org_first.sessions.len(), 25);
    let org_cursor = org_first.next_cursor.expect("org list must have next page");

    let sample = BudgetSample::begin(&store);
    let org_next = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::DEFAULT,
                cursor: Some(org_cursor),
            },
            0,
        )
        .await
        .unwrap();
    let org_next_reads = sample.count(&store, false).await;
    assert_eq!(org_next.sessions.len(), 25);

    // 2. Machine A list first page (25) and next page (5)
    let sample = BudgetSample::begin(&store);
    let machine_first = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Machine {
                    machine_id: machine_a.clone(),
                },
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            0,
        )
        .await
        .unwrap();
    let machine_first_reads = sample.count(&store, false).await;
    assert_eq!(machine_first.sessions.len(), 25);
    let machine_cursor = machine_first
        .next_cursor
        .expect("machine list must have next page");

    let sample = BudgetSample::begin(&store);
    let machine_next = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Machine {
                    machine_id: machine_a.clone(),
                },
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::try_from(5).unwrap(),
                cursor: Some(machine_cursor),
            },
            0,
        )
        .await
        .unwrap();
    let machine_next_reads = sample.count(&store, false).await;
    assert_eq!(machine_next.sessions.len(), 5);

    println!(
        "10,000 actors list scans: org first/next = {org_first_reads}/{org_next_reads}; machine first(25)/next(5) = {machine_first_reads}/{machine_next_reads}"
    );
    // Ceilings: 26 fetched rows + up to 25 delegate joins + 2 rows per distinct active enrollment.
    const ORG_PAGE_25_CEILING: u64 = 60;
    const MACHINE_PAGE_25_CEILING: u64 = 60;
    const MACHINE_PAGE_5_CEILING: u64 = 20;
    assert!(
        org_first_reads <= ORG_PAGE_25_CEILING,
        "org first page exceeded ceiling: {org_first_reads} > {ORG_PAGE_25_CEILING}"
    );
    assert!(
        org_next_reads <= ORG_PAGE_25_CEILING,
        "org next page exceeded ceiling: {org_next_reads} > {ORG_PAGE_25_CEILING}"
    );
    assert!(
        machine_first_reads <= MACHINE_PAGE_25_CEILING,
        "machine first page exceeded ceiling: {machine_first_reads} > {MACHINE_PAGE_25_CEILING}"
    );
    assert!(
        machine_next_reads <= MACHINE_PAGE_5_CEILING,
        "machine next page exceeded ceiling: {machine_next_reads} > {MACHINE_PAGE_5_CEILING}"
    );

    // 3. V2 negative control: dropping the indexes MUST cause the same queries to exceed the ceilings!
    let mut connection = store.open().await;
    sqlx::query("DROP INDEX actor_sessions_by_bound")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("DROP INDEX actor_sessions_by_machine_bound")
        .execute(&mut connection)
        .await
        .unwrap();
    connection.close().await.unwrap();

    let sample = BudgetSample::begin(&store);
    let _ = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            0,
        )
        .await
        .unwrap();
    let org_unindexed = sample.count(&store, false).await;
    assert!(
        org_unindexed > ORG_PAGE_25_CEILING * 10,
        "dropping actor_sessions_by_bound must violate the org list ceiling (observed {org_unindexed})"
    );

    let sample = BudgetSample::begin(&store);
    let _ = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Machine {
                    machine_id: machine_a,
                },
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            0,
        )
        .await
        .unwrap();
    let machine_unindexed = sample.count(&store, false).await;
    assert!(
        machine_unindexed > MACHINE_PAGE_25_CEILING * 10,
        "dropping actor_sessions_by_machine_bound must violate the machine list ceiling (observed {machine_unindexed})"
    );
    println!("10,000 actors unindexed controls: org={org_unindexed}, machine={machine_unindexed}");
}
