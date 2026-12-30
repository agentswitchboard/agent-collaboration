//! Saved session query costs with fixed target, page and write sizes.
use super::central_migrator;
use sqlx::{Connection, Row, SqliteConnection};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
const MACHINE: &str = "019f0000-0000-7000-8010-000000000010";
const OTHER_MAC: &str = "019f0000-0000-7000-8010-000000000011";
const ENROLLMENT: &str = "019f0000-0000-7000-8010-000000000012";
const OTHER_ENROLLMENT: &str = "019f0000-0000-7000-8010-000000000013";
const WORKSPACE: &str = "019f0000-0000-7000-8010-000000000014";
const PARENT: &str = "019f0000-0000-7000-8001-000000000001";
const CHILD: &str = "019f0000-0000-7000-8001-000000000002";
const THIRD: &str = "019f0000-0000-7000-8001-000000000003";
const FOURTH: &str = "019f0000-0000-7000-8001-000000000004";
const ABSENT: &str = "019f0000-0000-7000-8001-000000000005";
const OLDER: &str = "2026-12-23T12:00:00.000Z";
const REGISTERED: &str = "2026-12-24T12:00:00.000Z";
const CLOSED: &str = "2026-12-25T12:00:00.000Z";
const UPDATED: &str = "2026-12-25T12:01:00.000Z";
const PRIMARY: &str = "sqlite_autoindex_actor_machine_sessions_1";
const CLOSED_PAGE: &str = "actor_machine_sessions_closed_by_machine";
const AGENT_HASH: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

async fn seeded_store(rows: i64, history_machine: &str) -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let history = central_migrator();
    sqlx::migrate::Migrator::with_migrations(
        history
            .iter()
            .filter(|m| m.version <= 20261229221600)
            .cloned()
            .collect::<Vec<_>>(),
    )
    .run(&mut db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at)
        VALUES (?1,'Workspace','active',?2,?2)",
    )
    .bind(WORKSPACE)
    .bind(OLDER)
    .execute(&mut db)
    .await
    .unwrap();

    // A block per state. The four subjects sort after all unrelated session IDs.
    let seeded = sqlx::query(
        "WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n < ?1),
         blocks(kind) AS (VALUES(0),(1),(2))
         INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
         SELECT printf('019f0000-0000-7000-8000-%d%011d',kind,n),'session',?2,?2
         FROM ids CROSS JOIN blocks
         UNION ALL SELECT ?3,'session',?2,?2 UNION ALL SELECT ?4,'session',?2,?2
         UNION ALL SELECT ?5,'session',?2,?2 UNION ALL SELECT ?6,'session',?2,?2",
    )
    .bind(rows)
    .bind(OLDER)
    .bind(PARENT)
    .bind(CHILD)
    .bind(THIRD)
    .bind(FOURTH)
    .execute(&mut db)
    .await
    .unwrap();
    let total = u64::try_from(3 * rows + 4).unwrap();
    assert_eq!(seeded.rows_affected(), total);

    let sessions = sqlx::query(
        "WITH subjects AS (
           SELECT actor_id,
             CASE WHEN actor_id >= ?1 THEN ?2 ELSE ?3 END AS machine,
             CASE WHEN actor_id >= ?1 THEN ?4 ELSE ?5 END AS enrollment,
             CASE WHEN actor_id >= ?1 THEN ?6 ELSE ?7 END AS registered,
             CASE WHEN actor_id >= ?8 THEN 'closed'
                  WHEN actor_id >= ?1 THEN 'active'
                  WHEN substr(actor_id,25,1)='0' THEN 'closed'
                  WHEN substr(actor_id,25,1)='1' THEN 'active'
                  ELSE 'ended' END AS state
           FROM actor_identities WHERE actor_kind='session'
         )
         INSERT INTO actor_machine_sessions(
           central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,
           current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,
           workspace_id,agent_program,session_kind,creator_kind,creator_actor_id,
           secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at,
           closed_at,settled_at,settled_cause)
         SELECT actor_id,machine,enrollment,actor_id,machine,enrollment,actor_id,1,
            ?9,'codex',CASE WHEN actor_id=?10 THEN 'delegate' ELSE 'ordinary' END,
            CASE WHEN actor_id=?10 THEN 'session' ELSE 'operator' END,
            CASE WHEN actor_id=?10 THEN ?1 END,?11,'confirmed',state,registered,registered,?12,
            CASE WHEN state='closed' THEN CASE WHEN actor_id>=?1 THEN ?12 ELSE ?6 END END,
            CASE WHEN state='ended' THEN ?6 END,
            CASE WHEN state='ended' THEN 'ended_for_good' END
         FROM subjects",
    )
    .bind(PARENT)
    .bind(MACHINE)
    .bind(history_machine)
    .bind(ENROLLMENT)
    .bind(OTHER_ENROLLMENT)
    .bind(REGISTERED)
    .bind(OLDER)
    .bind(THIRD)
    .bind(WORKSPACE)
    .bind(CHILD)
    .bind(AGENT_HASH)
    .bind(CLOSED)
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(sessions.rows_affected(), total);
    sqlx::query("INSERT INTO actor_delegates VALUES (?1,?2,?3,?3)")
        .bind(CHILD)
        .bind(PARENT)
        .bind(REGISTERED)
        .execute(&mut db)
        .await
        .unwrap();
    let claims = sqlx::query(
        "INSERT INTO actor_session_address_claims
         SELECT replace(central_session_id,'-7000-','-7001-'),central_session_id,current_machine_id,
            current_agent_session_id,created_at,updated_at FROM actor_machine_sessions",
    )
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(claims.rows_affected(), total);
    let closed = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM actor_machine_sessions
         WHERE current_enrollment_id=? AND session_state='closed'",
    )
    .bind(OTHER_ENROLLMENT)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(closed, rows);
    history.run(&mut db).await.unwrap();
    let visible = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM actor_machine_sessions WHERE is_ephemeral=0",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(visible, 3 * rows + 4);
    db
}

#[derive(Clone, Copy, Debug)]
enum Bind {
    Text(&'static str),
    Number(i64),
}
use Bind::{Number, Text};

fn bound<'sql>(
    statement: &'sql str,
    values: &[Bind],
) -> sqlx::query::Query<'sql, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    values.iter().fold(
        sqlx::query(sqlx::AssertSqlSafe(statement)),
        |query, value| match *value {
            Text(text) => query.bind(text.to_owned()),
            Number(number) => query.bind(number),
        },
    )
}

#[derive(Clone, Copy)]
struct Statement {
    name: &'static str,
    sql: &'static str,
    index: &'static str,
}

macro_rules! statement {
    ($name:literal, $index:expr) => {
        Statement {
            name: $name,
            sql: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../fleet-actor-identity/src/queries/",
                $name,
                ".sql"
            )),
            index: $index,
        }
    };
}

enum Expected<'a> {
    Changed(u64),
    Sessions(&'a [&'a str]),
}
use Expected::{Changed, Sessions};

type Counts = BTreeMap<String, usize>;
struct Workload {
    db: SqliteConnection,
    counts: Counts,
}

impl Workload {
    async fn measure(
        &mut self,
        statement: Statement,
        case: &str,
        values: &[Bind],
        expected: Expected<'_>,
    ) {
        let label = format!("{} {case}", statement.name);
        let explain = format!("EXPLAIN QUERY PLAN {}", statement.sql);
        let plan = bound(&explain, values)
            .fetch_all(&mut self.db)
            .await
            .unwrap();
        eprintln!("{label} args={values:?}");
        let mut indexed = false;
        for step in plan {
            let id = step.get::<i64, _>("id");
            let parent = step.get::<i64, _>("parent");
            let detail = step.get::<String, _>("detail");
            eprintln!("  {id} parent={parent} {detail}");
            indexed |= detail.starts_with("SEARCH ") && detail.contains(statement.index);
            // The batch expands and deduplicates only the two bound JSON IDs.
            let bounded_input = statement.name == "sessions_by_ids"
                && (detail.starts_with("SCAN json_each ")
                    || detail == "USE TEMP B-TREE FOR DISTINCT");
            assert!(
                bounded_input || (!detail.starts_with("SCAN ") && !detail.contains("TEMP B-TREE")),
                "{label} {detail}"
            );
        }
        assert!(indexed, "{label} must seek {}", statement.index);

        let instructions = Arc::new(AtomicUsize::new(0));
        let counter = instructions.clone();
        self.db
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let query = bound(statement.sql, values);
        match expected {
            Changed(count) => {
                let result = query.execute(&mut self.db).await.unwrap();
                assert_eq!(result.rows_affected(), count, "{label}");
            }
            Sessions(ids) => {
                let rows = query.fetch_all(&mut self.db).await.unwrap();
                let observed: Vec<String> = rows
                    .iter()
                    .map(|row| row.get("central_session_id"))
                    .collect();
                assert_eq!(observed.as_slice(), ids, "{label}");
            }
        }
        self.db
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        let count = instructions.load(Ordering::Relaxed);
        assert!(count > 0, "{label}");
        eprintln!("  steps={count}");
        assert!(self.counts.insert(label, count).is_none());
    }

    async fn check_saved_row(&mut self, id: &str, state: &str, at: Option<&str>, generation: i64) {
        let row = sqlx::query(
            "SELECT session_state,closed_at,attachment_generation,settled_cause
             FROM actor_machine_sessions WHERE central_session_id=?",
        )
        .bind(id.to_owned())
        .fetch_one(&mut self.db)
        .await
        .unwrap();
        assert_eq!(row.get::<String, _>("session_state"), state);
        assert_eq!(row.get::<Option<String>, _>("closed_at").as_deref(), at);
        assert_eq!(row.get::<i64, _>("attachment_generation"), generation);
        assert_eq!(
            row.get::<Option<String>, _>("settled_cause").as_deref(),
            (state == "ended").then_some("ended_for_good")
        );
    }

    async fn read_sessions(&mut self) {
        const ADDRESS: &str = "actor_machine_sessions_current_address";
        const CLAIM: &str = "actor_session_address_claims_address";
        const REGISTERED_ORDER: &str = "actor_machine_sessions_by_registered";
        const MACHINE_ORDER: &str = "actor_machine_sessions_by_machine_registered";
        for (case, id, expected) in [
            ("late hit", PARENT, &[PARENT][..]),
            ("miss", ABSENT, &[][..]),
        ] {
            self.measure(
                statement!("session_by_id", PRIMARY),
                case,
                &[Text(MACHINE), Text(id)],
                Sessions(expected),
            )
            .await;
            self.measure(
                statement!("session_by_address", ADDRESS),
                case,
                &[Text(MACHINE), Text(id)],
                Sessions(expected),
            )
            .await;
            self.measure(
                statement!("session_by_claimed_address", CLAIM),
                case,
                &[Text(MACHINE), Text(id)],
                Sessions(expected),
            )
            .await;
            self.measure(
                statement!("session_for_approval_chain", PRIMARY),
                case,
                &[Text(id)],
                Sessions(expected),
            )
            .await;
            self.measure(
                statement!("session_in_enrollment", PRIMARY),
                case,
                &[Text(id), Text(MACHINE), Text(ENROLLMENT)],
                Sessions(expected),
            )
            .await;
            self.measure(
                statement!("parent_scope", PRIMARY),
                case,
                &[Text(CHILD), Text(id)],
                Sessions(expected),
            )
            .await;
        }
        const DUPLICATE: &str =
            r#"["019f0000-0000-7000-8001-000000000001","019f0000-0000-7000-8001-000000000001"]"#;
        self.measure(
            statement!("sessions_by_ids", PRIMARY),
            "duplicate",
            &[Text(DUPLICATE)],
            Sessions(&[PARENT]),
        )
        .await;
        self.measure(
            statement!("list_org_sessions_first", REGISTERED_ORDER),
            "first",
            &[Text(OLDER), Number(2)],
            Sessions(&[FOURTH, THIRD]),
        )
        .await;
        self.measure(
            statement!("list_org_sessions_after", REGISTERED_ORDER),
            "cursor",
            &[Text(OLDER), Text(REGISTERED), Text(THIRD), Number(2)],
            Sessions(&[CHILD, PARENT]),
        )
        .await;
        self.measure(
            statement!("list_machine_sessions_first", MACHINE_ORDER),
            "first",
            &[Text(MACHINE), Text(OLDER), Number(2)],
            Sessions(&[FOURTH, THIRD]),
        )
        .await;
        self.measure(
            statement!("list_machine_sessions_after", MACHINE_ORDER),
            "cursor",
            &[
                Text(MACHINE),
                Text(OLDER),
                Text(REGISTERED),
                Text(THIRD),
                Number(2),
            ],
            Sessions(&[CHILD, PARENT]),
        )
        .await;
    }

    async fn close_and_reopen(&mut self, same_machine: bool) {
        let close = statement!("close_machine_session", PRIMARY);
        let reopen = statement!("reopen_machine_session", PRIMARY);
        for (case, id, generation, count) in [
            ("miss", ABSENT, 1, 0),
            ("stale", PARENT, 2, 0),
            ("hit", PARENT, 1, 1),
        ] {
            self.measure(
                close,
                case,
                &[Text(CLOSED), Text(CLOSED), Text(id), Number(generation)],
                Changed(count),
            )
            .await;
        }
        self.check_saved_row(PARENT, "closed", Some(CLOSED), 1)
            .await;

        // The repository reads limit + 1. A tie on closed_at must advance
        // by central_session_id, even with a long prefix before the cursor.
        let first = if same_machine {
            [
                "019f0000-0000-7000-8000-000000000001",
                "019f0000-0000-7000-8000-000000000002",
                "019f0000-0000-7000-8000-000000000003",
            ]
        } else {
            [PARENT, THIRD, FOURTH]
        };
        self.measure(
            statement!("list_closed_machine_sessions_first", CLOSED_PAGE),
            "first",
            &[Text(MACHINE), Number(3)],
            Sessions(&first),
        )
        .await;
        let after = statement!("list_closed_machine_sessions_after", CLOSED_PAGE);
        if !same_machine {
            self.measure(
                after,
                "continuation",
                &[Text(MACHINE), Text(CLOSED), Text(THIRD), Number(3)],
                Sessions(&[FOURTH]),
            )
            .await;
            let walk = self.counts["list_closed_machine_sessions_first first"]
                + self.counts["list_closed_machine_sessions_after continuation"];
            self.counts
                .insert("all target closed pages".to_owned(), walk);
        }
        self.measure(
            after,
            "cursor",
            &[Text(MACHINE), Text(CLOSED), Text(PARENT), Number(3)],
            Sessions(&[THIRD, FOURTH]),
        )
        .await;
        self.measure(
            after,
            "end",
            &[Text(MACHINE), Text(CLOSED), Text(FOURTH), Number(3)],
            Sessions(&[]),
        )
        .await;

        for (case, id, generation, count) in [
            ("miss", ABSENT, 1, 0),
            ("stale", PARENT, 2, 0),
            ("hit", PARENT, 1, 1),
        ] {
            self.measure(
                reopen,
                case,
                &[Text(UPDATED), Text(id), Number(generation)],
                Changed(count),
            )
            .await;
        }
        self.check_saved_row(PARENT, "active", None, 1).await;
    }

    async fn detach_move_and_settle(&mut self) {
        let args = [Text(UPDATED), Text(MACHINE), Text(ENROLLMENT)];
        self.measure(
            statement!(
                "detach_closed_enrollment_sessions",
                "actor_machine_sessions_closed_by_enrollment"
            ),
            "two closed",
            &args,
            Changed(2),
        )
        .await;
        self.measure(
            statement!(
                "detach_enrollment_sessions",
                "actor_machine_sessions_active_by_enrollment"
            ),
            "two open",
            &args,
            Changed(2),
        )
        .await;
        self.check_saved_row(PARENT, "detached", None, 1).await;
        self.check_saved_row(THIRD, "detached", Some(CLOSED), 1)
            .await;
        let detached = self.counts["detach_closed_enrollment_sessions two closed"]
            + self.counts["detach_enrollment_sessions two open"];
        self.counts
            .insert("both detach statements".to_owned(), detached);

        for (case, id, generation, changed) in [
            ("miss", ABSENT, 1, 0),
            ("stale", THIRD, 2, 0),
            ("open", PARENT, 1, 1),
            ("closed", THIRD, 1, 1),
        ] {
            self.measure(
                statement!("reattach_machine_session", PRIMARY),
                case,
                &[
                    Text(OTHER_MAC),
                    Text(OTHER_ENROLLMENT),
                    Text(id),
                    Number(generation + 1),
                    Text(AGENT_HASH),
                    Text(UPDATED),
                    Text(id),
                    Number(generation),
                ],
                Changed(changed),
            )
            .await;
        }
        self.check_saved_row(PARENT, "active", None, 2).await;
        self.check_saved_row(THIRD, "closed", Some(CLOSED), 2).await;
        for (case, id, generation, changed) in [
            ("miss", ABSENT, 1, 0),
            ("stale", THIRD, 1, 0),
            ("closed", THIRD, 2, 1),
            ("open", PARENT, 2, 1),
            ("detached", FOURTH, 1, 1),
        ] {
            self.measure(
                statement!("record_session_settlement", PRIMARY),
                case,
                &[
                    Text("ended_for_good"),
                    Text(UPDATED),
                    Text(UPDATED),
                    Text(id),
                    Number(generation),
                ],
                Changed(changed),
            )
            .await;
        }
        self.check_saved_row(THIRD, "ended", None, 2).await;
        self.check_saved_row(FOURTH, "ended", None, 1).await;
        self.check_saved_row(PARENT, "ended", None, 2).await;
    }
}

#[path = "sessions/session_metadata_cost_test.rs"]
mod session_metadata;

async fn measure_work(rows: i64, history_machine: &str) -> Counts {
    eprintln!("history_machine={history_machine} rows_per_state={rows}");
    let mut work = Workload {
        db: seeded_store(rows, history_machine).await,
        counts: Counts::new(),
    };
    work.read_sessions().await;
    session_metadata::measure(&mut work).await;
    work.close_and_reopen(history_machine == MACHINE).await;
    work.detach_move_and_settle().await;
    work.counts
}

#[tokio::test]
async fn saved_session_queries_seek_bounded_rows_as_history_grows() {
    for history_machine in [OTHER_MAC, MACHINE] {
        let small = measure_work(100, history_machine).await;
        let large = measure_work(5_000, history_machine).await;
        // 39 individual cases, the two-statement detach, and, when only
        // unrelated history grows, the continuation and whole walk.
        assert_eq!(
            small.len(),
            if history_machine == MACHINE { 40 } else { 42 }
        );
        assert_eq!(small.len(), large.len());
        for (label, before) in small {
            let after = large[&label];
            let ratio = f64::from(u32::try_from(after).unwrap())
                / f64::from(u32::try_from(before).unwrap());
            eprintln!(
                "{history_machine} {label} steps[100]={before} steps[5000]={after} ratio={ratio:.3}"
            );
            assert!(
                after > 0 && after < 2 * before,
                "{history_machine} {label} {before} -> {after}"
            );
        }
    }
}

#[path = "upgrades/ephemeral_visibility_test.rs"]
mod ephemeral_visibility;

#[path = "sessions/parity_cost_test.rs"]
mod parity_cost;
