//! Run the production query and cursor walk against migrated in-memory SQLite.
use super::{ReachTracker, correlation, fill_reply_frame, gs, organization};
use crate::{
    mcp_control_plane::SqliteCentral,
    person_link_admission::tests::seed_machine_sessions,
    person_session_reads::{PersonSessionQuery, read_person_sessions},
};
use central_engine_test_support::sqlite::{database, key};
use central_storage::{
    BatchOutcome, EngineAlarmTimes, ReadOutcome, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{CentralStore, DueEntry, DueListQuery, EngineTime};
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountedStore {
    sqlite: SqliteCentral,
    reads: AtomicUsize,
    budget: usize,
    statements: std::sync::Mutex<Vec<Statement>>,
}

impl CentralStore for CountedStore {
    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        if self.reads.fetch_add(1, Ordering::Relaxed) >= self.budget {
            return Err(StoreFailure::Unavailable);
        }
        self.statements.lock().unwrap().push(statement.clone());
        self.sqlite.read(statement).await
    }
    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("listing must not write")
    }
    async fn read_timed_due_entries(&self, _: DueListQuery) -> Result<Vec<DueEntry>, StoreFailure> {
        panic!("listing must not inspect timers")
    }
    async fn engine_alarm_inputs(&self) -> Result<EngineAlarmTimes, StoreFailure> {
        panic!("listing must not inspect alarms")
    }
    async fn published_alarm(&self) -> Result<Option<EngineTime>, StoreFailure> {
        panic!("listing must not inspect alarms")
    }
}

const EARLY: &str = "2026-12-10T10:00:00.000Z";
const LATE: &str = "2026-12-11T10:00:00.000Z";

async fn inventory(rows: &[(bool, &str)]) -> CountedStore {
    let mut db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    seed_machine_sessions(&mut db).await;
    for (index, &(bad, time)) in rows.iter().enumerate() {
        let id = row_id(index);
        sqlx::query("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)")
            .bind(&id).bind(time).execute(&mut db).await.unwrap();
        sqlx::query("INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at,title)
            SELECT ?1,launch_machine_id,launch_enrollment_id,?1,current_machine_id,current_enrollment_id,?1,1,workspace_id,?2,'ordinary','operator',secret_hash,'confirmed','active',?3,created_at,updated_at,'refill'
            FROM actor_machine_sessions WHERE central_session_id=?4")
            .bind(id).bind(if bad { "invalid" } else { "codex" }).bind(time).bind(key(56))
            .execute(&mut db).await.unwrap();
    }
    CountedStore {
        sqlite: SqliteCentral::from_connection(db),
        reads: AtomicUsize::new(0),
        budget: rows.len() + 1,
        statements: Default::default(),
    }
}

fn row_id(index: usize) -> String {
    key(10_000 - u32::try_from(index).unwrap())
}

async fn walk(damaged: &[bool], empty_times: usize, limit: u16) -> Vec<usize> {
    let rows: Vec<_> = damaged
        .iter()
        .enumerate()
        .map(|(index, &bad)| {
            (
                bad,
                if index + empty_times >= damaged.len() {
                    ""
                } else {
                    EARLY
                },
            )
        })
        .collect();
    walk_rows(&rows, limit).await
}

async fn walk_rows(rows: &[(bool, &str)], limit: u16) -> Vec<usize> {
    let store = inventory(rows).await;
    let mut expected: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (bad, time))| !bad && !time.is_empty())
        .map(|(index, &(_, time))| (time.to_owned(), row_id(index)))
        .collect();
    expected.sort_unstable_by(|a, b| b.cmp(a));
    let workspaces = [key(20).parse().unwrap()].into_iter().collect();
    let person = key(3).parse().unwrap();
    let title = "refill".parse().unwrap();
    let mut cursor = None;
    let mut visited = Vec::new();
    let mut costs = Vec::new();
    loop {
        let (mut fetched, skipped) = read_person_sessions(
            &store,
            PersonSessionQuery {
                readable_workspaces: &workspaces,
                person: &person,
                title_contains: Some(&title),
                target_machine_id: None,
                after: cursor.as_ref(),
                read_limit: limit + 1,
            },
        )
        .await
        .unwrap();
        costs.push(store.reads.swap(0, Ordering::Relaxed));
        let size = usize::from(limit);
        let more = fetched.len() > size;
        fetched.truncate(size);
        let count = u32::try_from(skipped.count()).unwrap();
        let page = fill_reply_frame(
            fetched,
            more,
            (count > 0).then_some(count),
            &correlation(),
            &organization(),
        )
        .unwrap();
        assert_eq!(page.unreadable_records.unwrap_or_default(), count);
        let end = (visited.len() + size).min(expected.len());
        let ids: Vec<_> = page
            .sessions
            .iter()
            .map(|s| {
                (
                    s.registered_at.as_str().to_owned(),
                    s.central_session_id.as_str().to_owned(),
                )
            })
            .collect();
        assert_eq!(ids, expected[visited.len()..end]);
        assert_eq!(page.next.is_some(), end < expected.len());
        if let Some(next) = &page.next {
            assert_eq!(next.central_session_id.as_str(), expected[end - 1].1);
            assert_eq!(next.registered_at.as_str(), expected[end - 1].0);
        }
        if visited.is_empty() && expected.len() <= size {
            assert_eq!(skipped.count(), rows.len() - expected.len());
            assert_eq!(skipped.ids().len(), skipped.count().min(20));
        }
        visited.extend(ids);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(visited, expected);
    costs
}

#[tokio::test]
async fn full_bad_batches_cost_one_read_each_and_empty_time_never_restarts() {
    assert_eq!(walk(&[false; 3], 0, 2).await, [1, 1]);
    assert_eq!(
        walk(&[true, true, true, false, false, false], 0, 2).await,
        [2, 1]
    );
    let mut mixed = [true; 17];
    for index in [1, 3, 11, 12] {
        mixed[index] = false;
    }
    assert_eq!(walk(&mixed, 4, 2).await, [4, 5]);
    assert_eq!(walk(&[false; 4], 4, 2).await, [2]);
    assert_eq!(walk(&[true; 25], 0, 2).await, [9]);
}

#[tokio::test]
async fn refill_storage_failure_refuses_the_partial_result() {
    let mut store = inventory(&[(false, EARLY), (true, EARLY), (false, EARLY)]).await;
    store.budget = 1;
    let result = read_person_sessions(
        &store,
        PersonSessionQuery {
            readable_workspaces: &[key(20).parse().unwrap()].into_iter().collect(),
            person: &key(3).parse().unwrap(),
            title_contains: Some(&"refill".parse().unwrap()),
            target_machine_id: None,
            after: None,
            read_limit: 2,
        },
    )
    .await;
    assert!(matches!(result, Err(StoreFailure::Unavailable)));
    assert_eq!(store.reads.load(Ordering::Relaxed), 2);
}

#[test]
fn hegel_person_pages_match_the_readable_subsequence() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(&[
        "mixed",
        "multiple pages",
        "refill",
        "empty time",
        "different times",
        "tied times",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let damaged = case.draw(gs::vecs(gs::booleans()).max_size(160));
        let limit = if case.draw(gs::booleans()) {
            case.draw(gs::integers::<u16>().min_value(1).max_value(4))
        } else {
            case.draw(
                gs::integers::<u16>()
                    .min_value(1)
                    .max_value(super::PERSON_SESSION_PAGE_LIMIT),
            )
        };
        let rows: Vec<_> = damaged
            .iter()
            .map(|&bad| {
                let time = match case.draw(gs::integers::<u8>().max_value(2)) {
                    0 => "",
                    1 => EARLY,
                    _ => LATE,
                };
                (bad, time)
            })
            .collect();
        let costs = runtime.block_on(walk_rows(&rows, limit));
        if rows.contains(&(false, "")) {
            reach.mark("empty time");
        }
        if rows.contains(&(false, EARLY)) && rows.contains(&(false, LATE)) {
            reach.mark("different times");
        }
        if rows.iter().filter(|row| **row == (false, EARLY)).count() >= 2 {
            reach.mark("tied times");
        }
        if damaged.contains(&true) && damaged.contains(&false) {
            reach.mark("mixed");
        }
        if costs.len() > 1 {
            reach.mark("multiple pages");
        }
        if costs.iter().any(|&reads| reads > 1) {
            reach.mark("refill");
        }
    })
    .settings(
        hegel::Settings::new()
            .seed(Some(0x6200))
            .test_cases(64)
            .suppress_health_check([hegel::HealthCheck::TooSlow]),
    )
    .run();
    reach.assert_all_reached();
}

#[path = "person_session_reads_cost_test.rs"]
mod person_session_reads_cost;

#[tokio::test]
async fn metadata_upgrade_keeps_existing_sessions_readable_without_fabricated_values() {
    let migrations = fleet_storage_schema::workspace_migrations::central_migrator();
    let before = sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .take_while(|m| m.version <= 20261229145800)
            .cloned()
            .collect(),
    );
    let mut db = database(&before).await;
    seed_machine_sessions(&mut db).await;
    sqlx::query(
        "UPDATE actor_machine_sessions SET title='Release', title_seq=2 WHERE central_session_id=?",
    )
    .bind(key(56))
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("UPDATE actor_machine_sessions SET session_state='closed', closed_at=? WHERE central_session_id=?")
        .bind(LATE).bind(key(57)).execute(&mut db).await.unwrap();
    migrations.run(&mut db).await.unwrap();

    let store = SqliteCentral::from_connection(db);
    let (sessions, skipped) = read_person_sessions(
        &store,
        PersonSessionQuery {
            readable_workspaces: &[key(20).parse().unwrap()].into_iter().collect(),
            person: &key(3).parse().unwrap(),
            target_machine_id: None,
            title_contains: None,
            after: None,
            read_limit: 10,
        },
    )
    .await
    .unwrap();
    assert_eq!(skipped.count(), 0);
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].central_session_id.as_str(), key(57));
    assert_eq!(sessions[0].closed_at.as_ref().unwrap().as_str(), LATE);
    assert_eq!(sessions[1].central_session_id.as_str(), key(56));
    assert_eq!(sessions[1].title.as_ref().unwrap().as_str(), "Release");
    assert!(
        sessions
            .iter()
            .all(|s| s.working_folder.is_none() && s.summary.is_none())
    );
}
