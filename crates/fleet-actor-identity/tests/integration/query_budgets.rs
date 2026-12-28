use std::{ffi::OsString, path::Path, process::Command};

use fleet_actor_identity::{
    ListSessionsRequest, LiveSessionFacts, SessionAvailability, SessionListMode,
    SessionListPageSize, SessionListScope,
};
use fleet_identity_protocol::{EndFleetSession, EndSessionTarget, EnrollmentId, RouterEndCause};
use sqlx::{Arguments, AssertSqlSafe, Connection, Row, SqliteConnection};
use workspace_ids::MachineId;

use super::{
    enrollment_endings::replace_enrollment,
    fixtures::{
        FIXED_TIME, Operation, SessionStoreFixture, WORKSPACE, delegate, id, register, registered,
    },
};

const FIND_ADDRESS: &str = include_str!("../../src/queries/session_by_address.sql");
const FIND_ADDRESS_CLAIM: &str = include_str!("../../src/queries/session_by_claimed_address.sql");

/// Seeds `count` sessions of one machine, registered at `registered_at`.
const SEED_SESSIONS: &str = "WITH RECURSIVE fixture_seq(n) AS (SELECT ?1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?2) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?3,?4,printf('seeded-%d', n),?3,?4,printf('seeded-%d', n),1,?5,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?6,?7,?8 FROM fixture_seq";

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
        // Registration also records writes. Only reads can be replayed against the immutable snapshot.
        let selected: Vec<_> = reads
            .into_iter()
            .filter(|read| {
                !read.sql.trim_start().starts_with("INSERT ")
                    && !read.sql.trim_start().starts_with("UPDATE ")
            })
            .filter(|read| {
                !address_only
                    || read.sql.trim() == FIND_ADDRESS.trim()
                    || read.sql.trim() == FIND_ADDRESS_CLAIM.trim()
            })
            .collect();
        assert!(
            !selected.is_empty(),
            "the service dispatched no measured reads"
        );
        if address_only {
            assert!(
                (1..=2).contains(&selected.len()),
                "address lookup dispatch count {}",
                selected.len()
            );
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
    let uri = format!("file:{}?mode=ro&immutable=1", database.display());
    let mut command = Command::new(shell);
    command.arg("-batch").arg(uri).arg(".parameter init");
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
        "sqlite3 failed for {sql:?} binds={bindings:?}: stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout),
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

/// Rows SQLite visits for one live ordinary session's facts: its session row
/// by primary key (1), the enrollment and its machine (2), and the workspace
/// standing's constant row, directory row and allowance (3).
const LIVE_ORDINARY_FACTS_ROWS: u64 = 6;
/// A live delegate's facts add its delegate row and its parent's session row.
const LIVE_DELEGATE_FACTS_ROWS: u64 = LIVE_ORDINARY_FACTS_ROWS + 2;

#[tokio::test]
async fn service_dispatches_bounded_reads_at_twenty_and_ten_thousand_rows() {
    let mut counts_by_size = Vec::new();
    for size in [20_i64, 10_000] {
        let mut store = SessionStoreFixture::new().await;
        let mut connection = store.open().await;
        // Fill with rows of the same machine so an unindexed machine scan cannot pass.
        sqlx::query("WITH RECURSIVE fixture_seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM fixture_seq WHERE n < ?) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM fixture_seq")
            .bind(size - 3).bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
        sqlx::query(SEED_SESSIONS)
            .bind(1_i64)
            .bind(size - 3)
            .bind(store.caller.machine_id.as_str())
            .bind(store.caller.enrollment_id.as_str())
            .bind(id(WORKSPACE))
            .bind(FIXED_TIME)
            .bind(FIXED_TIME)
            .bind(FIXED_TIME)
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();

        let sample = BudgetSample::begin(&store);
        let (parent, parent_secret) = registered(
            store
                .apply(Operation::Register(register("budget-parent")), 0)
                .await
                .unwrap(),
        );
        let address_missing = sample.count(&store, true).await;
        assert!(address_missing <= 1);

        let sample = BudgetSample::begin(&store);
        store
            .apply(Operation::Register(register("budget-parent")), 0)
            .await
            .unwrap();
        let address_found = sample.count(&store, true).await;
        assert!(
            address_found <= 3,
            "address_found visited {address_found} rows"
        );
        let (delegate, child_secret) = registered(
            store
                .apply(
                    Operation::Register(delegate("budget-child", &parent, &parent_secret, None)),
                    0,
                )
                .await
                .unwrap(),
        );

        let sample = BudgetSample::begin(&store);
        let (grandchild, _) = registered(
            store
                .apply(
                    Operation::Register(super::fixtures::delegate(
                        "budget-grandchild",
                        &delegate,
                        &child_secret,
                        None,
                    )),
                    0,
                )
                .await
                .unwrap(),
        );
        let nested_register = sample.count(&store, false).await;
        assert!(
            (1..=32).contains(&nested_register),
            "{size}: nested registration visited {nested_register} rows"
        );
        let sample = BudgetSample::begin(&store);
        assert!(matches!(store.facts(&grandchild).await,
            SessionAvailability::Live(LiveSessionFacts::Delegate { parent: recorded }) if recorded.session_id == delegate));
        let nested_facts = sample.count(&store, false).await;
        assert!(nested_facts <= LIVE_DELEGATE_FACTS_ROWS);
        println!("{size} sessions: nested registration/facts {nested_register}/{nested_facts}");

        // One facts call: a live session also reads its workspace's directory
        // row and allowance, and a delegate its recorded parent.
        let sample = BudgetSample::begin(&store);
        assert!(
            matches!(store.facts(&delegate).await, SessionAvailability::Live(LiveSessionFacts::Delegate { parent: recorded })
            if recorded.session_id == parent)
        );
        let live_delegate = sample.count(&store, false).await;
        assert!(
            live_delegate <= LIVE_DELEGATE_FACTS_ROWS,
            "{size} sessions: live delegate facts visited {live_delegate} rows, expected <= {LIVE_DELEGATE_FACTS_ROWS}"
        );

        let sample = BudgetSample::begin(&store);
        assert_eq!(
            store.facts(&parent).await,
            SessionAvailability::Live(LiveSessionFacts::Owner)
        );
        let live = sample.count(&store, false).await;
        assert!(
            live <= LIVE_ORDINARY_FACTS_ROWS,
            "{size} sessions: live ordinary facts visited {live} rows, expected <= {LIVE_ORDINARY_FACTS_ROWS}"
        );
        store
            .apply(
                Operation::End(EndFleetSession {
                    target: EndSessionTarget::CentralId {
                        session_id: parent.clone(),
                        attachment_generation:
                            fleet_identity_protocol::AttachmentGeneration::INITIAL,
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
        counts_by_size.push((
            size,
            [
                address_found,
                address_missing,
                live,
                ended,
                missing,
                live_delegate,
                nested_register,
                nested_facts,
                ended_delegate,
            ],
        ));
    }
    // Every read is keyed: 10,000 sessions visit exactly the rows 20 do.
    let [(_, twenty), (_, ten_thousand)] = counts_by_size.as_slice() else {
        panic!("expected one sample per size, got {counts_by_size:?}");
    };
    assert_eq!(
        twenty, ten_thousand,
        "row visits grew with the table (address found/missing, live/ended/missing, delegate live/ended-enrollment)"
    );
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
    // - 1..=1000: machine A recent sessions (newest 25 include delegates)
    // - 1001..=9500: machine B sessions (mostly older than 30 days, some recent)
    // - 9501..=10000: machine A sessions registered 50 days ago
    let mut connection = store.open().await;
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 10000) INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),'session',?,? FROM seq")
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 1000) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?1,?2,printf('ma-%d', n),?1,?2,printf('ma-%d', n),1,?3,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',printf('2026-11-22T09:%02d:%02d.000Z', (n / 60) % 60, n % 60),?4,?5 FROM seq")
        .bind(machine_a.as_str()).bind(store.caller.enrollment_id.as_str()).bind(id(WORKSPACE))
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    sqlx::query("WITH RECURSIVE seq(n) AS (SELECT 1001 UNION ALL SELECT n + 1 FROM seq WHERE n < 9500) INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) SELECT printf('019bc1c0-0000-7000-8000-%012x', n),?1,?2,printf('mb-%d', n),?1,?2,printf('mb-%d', n),1,?3,'claude','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',CASE WHEN n > 9400 THEN printf('2026-11-22T09:50:%02d.000Z', n % 60) ELSE '2026-10-10T10:00:00.000Z' END,?4,?5 FROM seq")
        .bind(machine_b.as_str()).bind(enrollment_b.as_str()).bind(id(WORKSPACE))
        .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
    sqlx::query(SEED_SESSIONS)
        .bind(9_501_i64)
        .bind(10_000_i64)
        .bind(machine_a.as_str())
        .bind(store.caller.enrollment_id.as_str())
        .bind(id(WORKSPACE))
        .bind("2026-10-03T10:00:00.000Z")
        .bind(FIXED_TIME)
        .bind(FIXED_TIME)
        .execute(&mut connection)
        .await
        .unwrap();
    // Mark 5 of machine A's newest sessions as delegates of session #1.
    sqlx::query("UPDATE actor_machine_sessions SET session_kind='delegate', creator_kind='session', creator_actor_id='019bc1c0-0000-7000-8000-000000000001' WHERE central_session_id IN ('019bc1c0-0000-7000-8000-0000000003e0','019bc1c0-0000-7000-8000-0000000003e1','019bc1c0-0000-7000-8000-0000000003e2','019bc1c0-0000-7000-8000-0000000003e3','019bc1c0-0000-7000-8000-0000000003e4')")
        .execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO actor_delegates (delegate_session_id,parent_session_id,created_at,updated_at) SELECT central_session_id,'019bc1c0-0000-7000-8000-000000000001',?,? FROM actor_machine_sessions WHERE session_kind='delegate'")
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
    sqlx::query("DROP INDEX actor_machine_sessions_by_registered")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("DROP INDEX actor_machine_sessions_by_machine_registered")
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
        "dropping actor_machine_sessions_by_registered must violate the org list ceiling (observed {org_unindexed})"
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
        "dropping actor_machine_sessions_by_machine_registered must violate the machine list ceiling (observed {machine_unindexed})"
    );
    println!("10,000 actors unindexed controls: org={org_unindexed}, machine={machine_unindexed}");
}
