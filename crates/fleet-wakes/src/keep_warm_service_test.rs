use super::*;
use crate::keep_warm::{KeepWarmCadence, KeepWarmScopeKind, KeepWarmSource};
use central_engine_model::{EngineTime, IdSource};
use central_engine_test_support::sqlite::{database, key};
use fleet_identity_protocol::OrganizationId;
use sqlx::{Sqlite, SqliteConnection};

#[path = "keep_warm_amendment_service_test.rs"]
mod amendment;
#[path = "keep_warm_chronology_test.rs"]
mod chronology;

/// The organization's transaction over one SQLite connection.
struct Lent<'a> {
    connection: &'a mut SqliteConnection,
    organization: OrganizationId,
}

impl fleet_lent_transaction::CentralTransaction for Lent<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.connection
    }
    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl OrganizationTransaction for Lent<'_> {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }
}

/// Mints UUIDv7s from a counter, or the one id it was given.
struct Ids(u128);
impl IdSource for Ids {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        uuid::Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0000 | self.0)
    }
}

struct VersionFour;
impl IdSource for VersionFour {
    fn next_id(&mut self) -> uuid::Uuid {
        uuid::Uuid::from_u128(0x019f_0000_0000_4000_8000_0000_0000_0001)
    }
}

async fn store() -> SqliteConnection {
    database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await
}

fn lent(connection: &mut SqliteConnection) -> Lent<'_> {
    Lent {
        connection,
        organization: key(1).try_into().unwrap(),
    }
}

fn at(seconds: i64) -> EngineTime {
    EngineTime::from_timestamp(1_900_000_000 + seconds, 0).unwrap()
}

fn warm(minutes: u16, hours: u16) -> KeepWarmPolicy {
    KeepWarmPolicy::Enabled(KeepWarmCadence::new(minutes, hours).unwrap())
}

fn subject(harness: HarnessKind) -> KeepWarmSubject {
    KeepWarmSubject {
        organization: key(1).try_into().unwrap(),
        workspace: key(2).parse().unwrap(),
        machine: key(3).parse().unwrap(),
        session: key(4).try_into().unwrap(),
        harness,
        model: None,
    }
}

async fn set(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    scope: KeepWarmScope,
    harness: HarnessKind,
    policy: KeepWarmPolicy,
    seconds: i64,
) -> KeepWarmOverride {
    let mut tx = lent(connection);
    KeepWarmService::in_transaction(&mut tx)
        .set_override(
            KeepWarmChange {
                scope,
                harness,
                model: None,
                policy,
            },
            &mut Context {
                now: at(seconds),
                ids,
            },
        )
        .await
        .unwrap()
}

async fn resolve(connection: &mut SqliteConnection, asking: &KeepWarmSubject) -> EffectiveKeepWarm {
    let mut tx = lent(connection);
    KeepWarmService::in_transaction(&mut tx)
        .resolve_effective(asking)
        .await
        .unwrap()
}

#[tokio::test]
async fn setting_twice_keeps_the_override_id_and_creation_time() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let machine = subject(HarnessKind::Claude).scope(KeepWarmScopeKind::Machine);

    let first = set(
        &mut connection,
        &mut ids,
        machine.clone(),
        HarnessKind::Claude,
        warm(30, 2),
        0,
    )
    .await;
    let second = set(
        &mut connection,
        &mut ids,
        machine.clone(),
        HarnessKind::Claude,
        KeepWarmPolicy::Disabled,
        60,
    )
    .await;

    assert_eq!(second.override_id, first.override_id);
    assert_eq!((second.created_at, second.updated_at), (at(0), at(60)));
    assert_eq!(second.policy, KeepWarmPolicy::Disabled);
    let mut tx = lent(&mut connection);
    let stored = KeepWarmRepository { tx: &mut tx }
        .find(KeepWarmKey {
            scope: &machine,
            harness: &HarnessKind::Claude,
            model: None,
        })
        .await
        .unwrap();
    assert_eq!(stored, Some(second));
}

#[tokio::test]
async fn the_narrowest_stored_override_wins_and_clearing_it_falls_back() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let claude = subject(HarnessKind::Claude);
    let default = resolve(&mut connection, &claude).await;
    assert_eq!(default.source, KeepWarmSource::CompiledDefault);
    assert_eq!(default.policy, warm(55, 3));

    set(
        &mut connection,
        &mut ids,
        claude.scope(KeepWarmScopeKind::Organization),
        HarnessKind::Claude,
        warm(20, 1),
        0,
    )
    .await;
    set(
        &mut connection,
        &mut ids,
        claude.scope(KeepWarmScopeKind::Workspace),
        HarnessKind::Claude,
        warm(25, 2),
        0,
    )
    .await;
    let session_off = set(
        &mut connection,
        &mut ids,
        claude.scope(KeepWarmScopeKind::Session),
        HarnessKind::Claude,
        KeepWarmPolicy::Disabled,
        0,
    )
    .await;
    // Another harness's override at the session does not apply to Claude.
    set(
        &mut connection,
        &mut ids,
        claude.scope(KeepWarmScopeKind::Session),
        HarnessKind::Codex,
        warm(10, 1),
        0,
    )
    .await;

    let resolved = resolve(&mut connection, &claude).await;
    assert_eq!(resolved.policy, KeepWarmPolicy::Disabled);
    assert_eq!(
        resolved.source,
        KeepWarmSource::Override {
            scope: session_off.scope.clone(),
            override_id: session_off.override_id.clone(),
            model: None,
        }
    );

    let mut tx = lent(&mut connection);
    let mut service = KeepWarmService::in_transaction(&mut tx);
    let cleared = service
        .clear_override(&session_off.scope, &HarnessKind::Claude, None)
        .await
        .unwrap();
    let again = service
        .clear_override(&session_off.scope, &HarnessKind::Claude, None)
        .await
        .unwrap();
    assert_eq!(
        (cleared, again),
        (KeepWarmCleared::Cleared, KeepWarmCleared::NotFound)
    );
    assert_eq!(resolve(&mut connection, &claude).await.policy, warm(25, 2));
}

#[tokio::test]
async fn pages_walk_every_override_once_in_key_order() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let asking = subject(HarnessKind::Codex);
    for kind in KeepWarmScopeKind::ALL {
        for harness in [HarnessKind::Codex, HarnessKind::Claude] {
            set(
                &mut connection,
                &mut ids,
                asking.scope(kind),
                harness,
                KeepWarmPolicy::Disabled,
                0,
            )
            .await;
        }
    }
    let size = KeepWarmPageSize::try_from(3).unwrap();
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let mut tx = lent(&mut connection);
        let page = KeepWarmService::in_transaction(&mut tx)
            .list_overrides(after.as_ref(), size)
            .await
            .unwrap();
        assert!(page.overrides.len() <= 3);
        seen.extend(
            page.overrides
                .iter()
                .map(|row| (scope_tag(&row.scope), harness_name(&row.harness))),
        );
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let mut expected = seen.clone();
    expected.sort();
    expected.dedup();
    assert_eq!(seen, expected, "pages are in key order with no repeats");
    assert_eq!(seen.len(), 8);
    assert_eq!(
        KeepWarmPageSize::try_from(0),
        Err(KeepWarmServiceError::InvalidPageSize)
    );
    assert_eq!(
        KeepWarmPageSize::try_from(101),
        Err(KeepWarmServiceError::InvalidPageSize)
    );
}

#[tokio::test]
async fn another_organization_and_a_non_v7_id_change_nothing() {
    let mut connection = store().await;
    let other: OrganizationId = key(9).try_into().unwrap();
    let mut tx = lent(&mut connection);
    let mut service = KeepWarmService::in_transaction(&mut tx);
    let foreign = KeepWarmChange {
        scope: KeepWarmScope::Organization(other.clone()),
        harness: HarnessKind::Claude,
        model: None,
        policy: KeepWarmPolicy::Disabled,
    };
    assert_eq!(
        service
            .set_override(
                foreign,
                &mut Context {
                    now: at(0),
                    ids: &mut Ids(0)
                }
            )
            .await,
        Err(KeepWarmServiceError::WrongOrganization)
    );
    let mut elsewhere = subject(HarnessKind::Claude);
    elsewhere.organization = other;
    assert_eq!(
        service.resolve_effective(&elsewhere).await,
        Err(KeepWarmServiceError::WrongOrganization)
    );
    let local = KeepWarmChange {
        scope: subject(HarnessKind::Claude).scope(KeepWarmScopeKind::Machine),
        harness: HarnessKind::Claude,
        model: None,
        policy: KeepWarmPolicy::Disabled,
    };
    assert_eq!(
        service
            .set_override(
                local,
                &mut Context {
                    now: at(0),
                    ids: &mut VersionFour
                }
            )
            .await,
        Err(KeepWarmServiceError::InvalidIdentifier)
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM keep_warm_overrides")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn a_corrupt_covering_row_is_refused_not_coerced() {
    let mut connection = store().await;
    let claude = subject(HarnessKind::Claude);
    sqlx::query(
        "INSERT INTO keep_warm_overrides VALUES (?,'machine',?,'claude',1,NULL,NULL,?,?,NULL)",
    )
    .bind(key(50))
    .bind(claude.machine.as_str())
    .bind("2030-01-01T00:00:00.000Z")
    .bind("2030-01-01T00:00:00.000Z")
    .execute(&mut connection)
    .await
    .unwrap();
    let mut tx = lent(&mut connection);
    let refused = KeepWarmService::in_transaction(&mut tx)
        .resolve_effective(&claude)
        .await;
    assert!(
        matches!(
            refused,
            Err(KeepWarmServiceError::Store(StoreFailure::Corrupt { .. }))
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn resolving_reads_keyed_rows_only_whatever_the_table_holds() {
    let mut connection = store().await;
    sqlx::query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000) INSERT INTO keep_warm_overrides SELECT printf('019f0000-0000-7000-8000-%012x',i),'machine',printf('019f0000-0000-7000-8000-1%011x',i),'claude',0,NULL,NULL,'2030-01-01T00:00:00.000Z','2030-01-01T00:00:00.000Z',NULL FROM n")
        .execute(&mut connection)
        .await
        .unwrap();
    let explain = format!(
        "EXPLAIN QUERY PLAN {}",
        include_str!("queries/read_keep_warm_for_subject.sql")
    );
    let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(explain))
        .bind("a")
        .bind("b")
        .bind("c")
        .bind("d")
        .bind("claude")
        .fetch_all(&mut connection)
        .await
        .unwrap()
        .iter()
        .map(|row| sqlx::Row::get::<String, _>(row, "detail"))
        .collect();
    assert!(!plan.is_empty());
    assert!(
        plan.iter()
            .filter(|step| step.contains("keep_warm_overrides"))
            .all(|step| step.starts_with("SEARCH")),
        "every arm must be a keyed search: {plan:?}"
    );
    assert_eq!(
        resolve(&mut connection, &subject(HarnessKind::Claude))
            .await
            .source,
        KeepWarmSource::CompiledDefault
    );
}

fn scope_tag(scope: &KeepWarmScope) -> &'static str {
    crate::keep_warm_store::scope_kind_tag(scope)
}

fn harness_name(harness: &HarnessKind) -> &'static str {
    crate::keep_warm_store::harness_tag(harness)
}

#[tokio::test]
async fn keep_warm_override_query_work_is_bounded_by_page_size() {
    use sqlx::Row;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut baseline = Vec::new();
    for size in [100_i64, 5000] {
        let mut db = store().await;
        for (table, model) in [
            ("keep_warm_overrides", ""),
            ("keep_warm_model_overrides", ",'opus'"),
        ] {
            let sql = format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?) INSERT INTO {table} SELECT printf('019f0000-0000-7000-8000-%012x',i),'machine',printf('019f0000-0000-7000-8000-1%011x',i),'claude'{model},1,55,3,'2030-01-01T00:00:00.000Z','2030-01-01T00:00:00.000Z',3 FROM n"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(size)
                .execute(&mut db)
                .await
                .unwrap();
        }
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let id = key(99);
        let owner = key(20);
        let stamp = "2030-01-01T00:00:00.000Z";
        let cursor = format!("019f0000-0000-7000-8000-1{:011x}", size - 30);
        for (index, (name, sql, args)) in [
            (
                "insert",
                include_str!("queries/insert_keep_warm_override.sql"),
                vec![
                    id.as_str(),
                    "machine",
                    &owner,
                    "claude",
                    "1",
                    "55",
                    "3",
                    "3",
                    stamp,
                    stamp,
                ],
            ),
            (
                "insert model",
                include_str!("queries/insert_keep_warm_model_override.sql"),
                vec![
                    &id, "machine", &owner, "claude", "opus", "1", "55", "3", "3", stamp, stamp,
                ],
            ),
            (
                "find",
                include_str!("queries/read_keep_warm_override.sql"),
                vec!["machine", &owner, "claude"],
            ),
            (
                "find model",
                include_str!("queries/read_keep_warm_model_override.sql"),
                vec!["machine", &owner, "claude", "opus"],
            ),
            (
                "resolve",
                include_str!("queries/read_keep_warm_for_subject.sql"),
                vec![&owner, &owner, &owner, &owner, "claude"],
            ),
            (
                "resolve model",
                include_str!("queries/read_keep_warm_model_for_subject.sql"),
                vec![&owner, &owner, &owner, "claude", "opus"],
            ),
            (
                "update",
                include_str!("queries/update_keep_warm_override.sql"),
                vec!["1", "20", "1", "2", stamp, &id, "1", "55", "3", "3", stamp],
            ),
            (
                "update model",
                include_str!("queries/update_keep_warm_model_override.sql"),
                vec!["1", "20", "1", "2", stamp, &id, "1", "55", "3", "3", stamp],
            ),
            (
                "first page",
                include_str!("queries/list_keep_warm_overrides.sql"),
                vec!["", "", "", "", "10"],
            ),
            (
                "list",
                include_str!("queries/list_keep_warm_overrides.sql"),
                vec!["machine", &cursor, "claude", "opus", "10"],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut explain = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
            let mut statement = sqlx::query(sql);
            for (position, value) in args.into_iter().enumerate() {
                if name == "first page" && position < 4 {
                    explain = explain.bind(None::<String>);
                    statement = statement.bind(None::<String>);
                } else if let Ok(number) = value.parse::<i64>() {
                    explain = explain.bind(number);
                    statement = statement.bind(number);
                } else {
                    explain = explain.bind(value);
                    statement = statement.bind(value);
                }
            }
            let plan = explain
                .fetch_all(&mut db)
                .await
                .unwrap()
                .iter()
                .map(|row| row.get::<String, _>("detail"))
                .collect::<Vec<_>>();
            assert!(
                plan.iter().all(|line| !line.starts_with("SCAN keep_warm")),
                "{plan:?}"
            );
            steps.store(0, Ordering::Relaxed);
            if sql.starts_with("SELECT") {
                let rows = statement.fetch_all(&mut db).await.unwrap();
                assert_eq!(
                    rows.len(),
                    if matches!(name, "list" | "first page") {
                        10
                    } else {
                        1
                    }
                );
            } else {
                assert_eq!(statement.execute(&mut db).await.unwrap().rows_affected(), 1);
            }
            let work = steps.load(Ordering::Relaxed);
            eprintln!("{name}: {size} rows, {work} VM steps, {plan:?}");
            if size == 100 {
                baseline.push(work)
            } else {
                assert!(
                    work > 0 && work < 2 * baseline[index],
                    "{name} {work} vs {}",
                    baseline[index]
                );
            }
        }
    }
}
