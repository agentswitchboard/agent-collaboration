use super::{INBOX_AFTER_CURSOR_SQL, INBOX_FIRST_PAGE_SQL, decode_inbox_rows, merge_newest_first};

#[path = "board_inbox_query_test.rs"]
mod query_tests;
use central_storage::{ReadOutcome, SafeInteger, SqlValue};
use hegel::generators as gs;
use sqlx::{Column, Connection, Row, SqliteConnection};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_ids::{PostId, ThreadId, WorkspaceId};
use workspace_model::{Addressee, ReadScope, encode_json};

fn post(serial: u64) -> PostId {
    format!("01890f2e-7b4c-7cc0-98c4-{serial:012x}")
        .parse()
        .unwrap()
}

/// Cases of the merge campaign that must each be drawn at least once.
#[derive(Default)]
struct MergeReach {
    empty_union: AtomicUsize,
    under_limit: AtomicUsize,
    more_follow: AtomicUsize,
    several_workspaces_kept: AtomicUsize,
}

impl MergeReach {
    fn assert_all_reached(&self) {
        let cells = [
            ("empty union", &self.empty_union),
            ("union under the limit", &self.under_limit),
            ("more follow the page", &self.more_follow),
            (
                "page drawn from several workspaces",
                &self.several_workspaces_kept,
            ),
        ];
        let counts: Vec<(&str, usize)> = cells
            .iter()
            .map(|(label, count)| (*label, count.load(Ordering::Relaxed)))
            .collect();
        eprintln!("merged-inbox reach: {counts:?}");
        for (label, count) in counts {
            assert!(count > 0, "the merge campaign never reached: {label}");
        }
    }
}

/// The cross-workspace inbox walk, from any split of distinct posts across
/// workspaces and any page limit, is exactly the newest `limit` posts of the
/// union in descending `postId` order, and says more follow exactly when the
/// union holds more than `limit`.
#[test]
fn merged_inbox_is_the_newest_posts_of_every_workspace() {
    let reach = MergeReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| {
        let serials: BTreeSet<u64> = case
            .draw(gs::vecs(gs::integers::<u64>().max_value(0xffff_ffff)).max_size(40))
            .into_iter()
            .collect();
        let workspaces = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let limit = case.draw(gs::integers::<usize>().min_value(1).max_value(12));
        let mut walks: Vec<Vec<PostId>> = vec![Vec::new(); workspaces];
        let mut home_of = std::collections::BTreeMap::new();
        for serial in &serials {
            let home = case.draw(gs::integers::<usize>().max_value(workspaces - 1));
            walks[home].push(post(*serial));
            home_of.insert(post(*serial), home);
        }
        for walk in &mut walks {
            walk.sort_by(|left, right| right.cmp(left));
            // Each workspace answers at most `limit + 1` of its newest posts.
            walk.truncate(limit + 1);
        }
        let reachable: usize = walks.iter().map(Vec::len).sum();
        let (merged, more) = merge_newest_first(walks, |id| id, limit);

        let mut expected: Vec<PostId> = serials.iter().rev().map(|serial| post(*serial)).collect();
        expected.truncate(limit);
        assert_eq!(merged, expected);
        assert_eq!(more, serials.len() > limit);
        assert!(reachable >= merged.len());

        let counter = match (serials.is_empty(), more) {
            (true, _) => &reach.empty_union,
            (false, false) => &reach.under_limit,
            (false, true) => &reach.more_follow,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        let homes: BTreeSet<usize> = merged.iter().map(|id| home_of[id]).collect();
        if homes.len() > 1 {
            reach
                .several_workspaces_kept
                .fetch_add(1, Ordering::Relaxed);
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}

const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000006";
const READER: &str = "019a0000-0000-7000-8000-000000000001";
const AUTHOR: &str = "019a0000-0000-7000-8000-000000000003";
const OTHER_READER: &str = "019a0000-0000-7000-8000-000000000007";
const MARKED_THREAD: &str = "019a0000-0000-7000-8000-000000000101";
const UNMARKED_THREAD: &str = "019a0000-0000-7000-8000-000000000102";

fn inbox_post(position: u64) -> String {
    format!("019a0000-0000-7000-8000-{:012x}", 0x200 + position)
}

fn read_mark(id: u64, actor: &str, scope: &ReadScope, through: u64) -> String {
    format!(
        "('019a0000-0000-7000-8002-{id:012x}', '{actor}', '{}', {through}, 't', 't')",
        encode_json(scope).unwrap()
    )
}

/// Five posts by `AUTHOR` addressed to `READER`, at positions 1–5, on two
/// threads. The reader's inbox mark covers position 1 and its mark on the
/// marked thread covers through 3; another reader has marked everything. Every
/// mark is stored in the form `mark_read` writes.
async fn addressed_board() -> SqliteConnection {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut connection)
        .await
        .unwrap();
    let addressees = encode_json(&vec![Addressee::Actor {
        actor_identity_id: READER.parse().unwrap(),
    }])
    .unwrap();
    let threads = [
        UNMARKED_THREAD,
        MARKED_THREAD,
        MARKED_THREAD,
        UNMARKED_THREAD,
        MARKED_THREAD,
    ];
    let mut seed = format!(
        "INSERT INTO workspace_areas (area_id, name, description, state, created_at, updated_at, created_position) \
         VALUES ('019a0000-0000-7000-8000-000000000002', 'A', 'D', 'open', 't', 't', 1); \
         INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at, created_position) \
         VALUES ('{MARKED_THREAD}', '019a0000-0000-7000-8000-000000000002', 'T', '{AUTHOR}', 'open', 't', 't', 1), \
                ('{UNMARKED_THREAD}', '019a0000-0000-7000-8000-000000000002', 'T', '{AUTHOR}', 'open', 't', 't', 2);"
    );
    for (position, thread) in (1_u64..).zip(threads) {
        let post_id = inbox_post(position);
        seed.push_str(&format!(
            " INSERT INTO workspace_posts (post_id, thread_id, author, body, addressees, created_at, updated_at, created_position) \
              VALUES ('{post_id}', '{thread}', '{AUTHOR}', 'p', '{addressees}', '2026-12-09T00:00:00Z', 't', {position}); \
              INSERT INTO workspace_post_addressees VALUES ('019a0000-0000-7000-8006-{position:012x}', '{post_id}', 'actor','{READER}','','t','t'); \
              INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id, \
                                             project_id, actor, subject_actor, role, created_at, updated_at) \
              VALUES ('019a0000-0000-7000-8001-{position:012x}', {position}, 'posted', 'post', '{post_id}', \
                      '{thread}', NULL, '{AUTHOR}', NULL, NULL, 't', 't');"
        ));
    }
    let marked_thread: ThreadId = MARKED_THREAD.parse().unwrap();
    let unmarked_thread: ThreadId = UNMARKED_THREAD.parse().unwrap();
    seed.push_str(&format!(
        " INSERT INTO workspace_read_marks (read_mark_id, actor_identity_id, scope, through_position, \
                                            created_at, updated_at) VALUES {}, {}, {}, {};",
        read_mark(1, READER, &ReadScope::Inbox, 1),
        read_mark(
            2,
            READER,
            &ReadScope::Thread {
                thread_id: marked_thread
            },
            3
        ),
        read_mark(3, OTHER_READER, &ReadScope::Inbox, 99),
        read_mark(
            4,
            OTHER_READER,
            &ReadScope::Thread {
                thread_id: unmarked_thread
            },
            99
        ),
    ));
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(&mut connection)
        .await
        .unwrap();
    connection
}

/// Run the inbox read as a workspace store would answer it.
async fn read_inbox(connection: &mut SqliteConnection, after: Option<&PostId>) -> ReadOutcome {
    let query = match after {
        None => sqlx::query(INBOX_FIRST_PAGE_SQL).bind(READER),
        Some(cursor) => sqlx::query(INBOX_AFTER_CURSOR_SQL)
            .bind(READER)
            .bind(cursor.as_str()),
    };
    let rows = query.bind(11_i64).fetch_all(connection).await.unwrap();
    let columns = rows.first().map_or_else(Vec::new, |row| {
        row.columns()
            .iter()
            .map(|column| column.name().to_owned())
            .collect()
    });
    let rows = rows
        .iter()
        .map(|row| {
            row.columns()
                .iter()
                .map(|column| {
                    let name = column.name();
                    match name {
                        "position" | "inbox_mark" | "thread_mark" => row
                            .try_get::<Option<i64>, _>(name)
                            .unwrap()
                            .map_or(SqlValue::Null, |value| {
                                SqlValue::Integer(SafeInteger::new(value).unwrap())
                            }),
                        _ => row
                            .try_get::<Option<String>, _>(name)
                            .unwrap()
                            .map_or(SqlValue::Null, SqlValue::Text),
                    }
                })
                .collect()
        })
        .collect();
    ReadOutcome { columns, rows }
}

#[tokio::test]
async fn thread_and_inbox_read_marks_cover_the_posts_they_reach() {
    // Arrange
    let mut connection = addressed_board().await;
    let workspace: WorkspaceId = WORKSPACE.parse().unwrap();

    // Act
    let rows = read_inbox(&mut connection, None).await;
    let read: Vec<(PostId, bool)> = decode_inbox_rows(&mut Default::default(), &workspace, &rows)
        .unwrap()
        .into_iter()
        .map(|post| (post.post_id, post.read))
        .collect();

    // Assert: newest first; the inbox mark covers position 1, the thread
    // mark positions 2 and 3 of its own thread; nothing covers 4 or 5.
    let expected: Vec<(PostId, bool)> = [(5, false), (4, false), (3, true), (2, true), (1, true)]
        .into_iter()
        .map(|(position, read)| (inbox_post(position).parse().unwrap(), read))
        .collect();
    assert_eq!(read, expected);
}

use central_storage::{
    BatchOutcome, Statement, StatementBatch, StoreCall, StoreFailure, StoreReply,
};
use fleet_runtime_ports::{CentralStore, Clock, SyncTime, WorkspaceStores};
use std::sync::Arc;

#[derive(Clone)]
struct InboxStore {
    posts: ReadOutcome,
    after: Option<PostId>,
    reads: Arc<AtomicUsize>,
    failure: Option<(usize, StoreFailure)>,
}

impl Clock for InboxStore {
    fn now(&self) -> SyncTime {
        panic!("the page must not sample time")
    }
}

impl WorkspaceStores for InboxStore {
    async fn call_workspace(
        &self,
        workspace: &WorkspaceId,
        call: StoreCall,
    ) -> Result<StoreReply, StoreFailure> {
        assert_eq!(workspace.as_str(), WORKSPACE);
        let StoreCall::Read(statement) = call else {
            panic!("unexpected write")
        };
        let actor = SqlValue::Text(READER.to_owned());
        let fetch = SqlValue::Integer(11.try_into().unwrap());
        match &self.after {
            None => {
                assert_eq!(statement.sql, INBOX_FIRST_PAGE_SQL);
                assert_eq!(statement.args, vec![actor, fetch]);
            }
            Some(cursor) => {
                assert_eq!(statement.sql, INBOX_AFTER_CURSOR_SQL);
                assert_eq!(
                    statement.args,
                    vec![actor, SqlValue::Text(cursor.to_string()), fetch]
                );
            }
        }
        Ok(StoreReply::Read(self.posts.clone()))
    }
}

impl CentralStore for InboxStore {
    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let text = |value: &str| SqlValue::Text(value.to_owned());
        let index = self.reads.fetch_add(1, Ordering::Relaxed);
        if let Some((target, error)) = &self.failure
            && index == *target
        {
            return Err(error.clone());
        }
        Ok(match index {
            0 => {
                assert!(statement.sql.contains("FROM actor_persons"));
                ReadOutcome {
                    columns: vec!["actor_id".into(), "actor_kind".into()],
                    rows: vec![vec![text(READER), text("person")]],
                }
            }
            1 => {
                assert!(statement.sql.contains("JOIN actor_identities"));
                ReadOutcome {
                    columns: [
                        "actor_id",
                        "actor_kind",
                        "machine_id",
                        "agent_session_id",
                        "session_title",
                        "person_id",
                    ]
                    .map(str::to_owned)
                    .to_vec(),
                    rows: vec![vec![
                        text(AUTHOR),
                        text("session"),
                        text(WORKSPACE),
                        text("writer"),
                        SqlValue::Null,
                        SqlValue::Null,
                    ]],
                }
            }
            _ => panic!("extra Central read"),
        })
    }
    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("no writes")
    }
    async fn read_timed_due_entries(
        &self,
        _: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        panic!("no timers")
    }
    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        panic!("no alarms")
    }
    async fn published_alarm(
        &self,
    ) -> Result<Option<fleet_runtime_ports::EngineTime>, StoreFailure> {
        panic!("no alarms")
    }
}

#[tokio::test]
async fn inbox_describes_live_and_missing_authors_without_a_standing_dispatcher() {
    use central_link_protocol::person_link_rpc::PersonBoardIdentity;
    let mut db = addressed_board().await;
    sqlx::query("UPDATE workspace_posts SET author=? WHERE post_id=?")
        .bind(OTHER_READER)
        .bind(inbox_post(5))
        .execute(&mut db)
        .await
        .unwrap();
    for after in [None, Some(inbox_post(6).parse::<PostId>().unwrap())] {
        let store = InboxStore {
            posts: read_inbox(&mut db, after.as_ref()).await,
            after: after.clone(),
            reads: Arc::default(),
            failure: None,
        };
        let org = WORKSPACE.to_owned().try_into().unwrap();
        let runtime = fleet_runtime::FleetRuntime::open(
            org,
            Arc::new(store.clone()),
            store.clone(),
            Arc::new(store.clone()),
            Arc::new(fleet_runtime::ClockIds::new(store.clone())),
            Arc::default(),
            Arc::new(|_| {}),
        );
        let page = super::read_person_inbox_page(
            &runtime,
            &READER.parse().unwrap(),
            vec![WORKSPACE.parse().unwrap()],
            after,
            10,
            &serde_json::from_value(serde_json::json!(READER)).unwrap(),
            runtime.organization(),
        )
        .await
        .unwrap();
        assert_eq!(store.reads.load(Ordering::Relaxed), 2);
        assert_eq!(page.items.len(), 5);
        assert_eq!(page.items[0].author_actor_id.as_str(), OTHER_READER);
        assert_eq!(
            page.items[0].author_identity,
            PersonBoardIdentity::Unknown {}
        );
        assert_eq!(
            page.items[1].author_identity,
            PersonBoardIdentity::AgentSession {
                session: workspace_ids::SessionRef {
                    machine_id: WORKSPACE.parse().unwrap(),
                    session_id: "writer".parse().unwrap()
                }
            }
        );
    }
}

#[tokio::test]
async fn inbox_keeps_author_failures_separate_from_reader_and_alarm_failures() {
    use central_link_protocol::person_link_rpc::PersonBoardIdentity;
    use fleet_contracts::{ActorDisplayFailure, ActorDisplaySurface, CentralObservation};
    let posts = read_inbox(&mut addressed_board().await, None).await;
    for index in [0, 1] {
        for error in [
            StoreFailure::Unavailable,
            StoreFailure::AnswerLost,
            StoreFailure::Corrupt {
                reason: central_storage::CorruptReason::BadValue {
                    column: AUTHOR.into(),
                },
            },
            StoreFailure::AlarmUnpublishable {
                reason: central_storage::AlarmPublicationFailure::ClockUnavailable,
            },
        ] {
            let store = InboxStore {
                posts: posts.clone(),
                after: None,
                reads: Arc::default(),
                failure: Some((index, error.clone())),
            };
            let observations = Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = observations.clone();
            let runtime = fleet_runtime::FleetRuntime::open(
                WORKSPACE.to_owned().try_into().unwrap(),
                Arc::new(store.clone()),
                store.clone(),
                Arc::new(store.clone()),
                Arc::new(fleet_runtime::ClockIds::new(store.clone())),
                Arc::default(),
                Arc::new(move |event| sink.lock().unwrap().push(event)),
            );
            let result = super::read_person_inbox_page(
                &runtime,
                &READER.parse().unwrap(),
                vec![WORKSPACE.parse().unwrap()],
                None,
                10,
                &serde_json::from_value(serde_json::json!(READER)).unwrap(),
                runtime.organization(),
            )
            .await;
            assert_eq!(store.reads.load(Ordering::Relaxed), index + 1);
            let events = observations.lock().unwrap();
            if index == 0 || matches!(error, StoreFailure::AlarmUnpublishable { .. }) {
                assert_eq!(result.unwrap_err(), error);
                assert!(events.is_empty());
            } else {
                let page = result.unwrap();
                assert_eq!(page.items.len(), 5);
                assert!(!page.items[0].read);
                assert!(
                    page.items
                        .iter()
                        .all(|post| post.author_actor_id.as_str() == AUTHOR
                            && post.author_identity == (PersonBoardIdentity::Unknown {}))
                );
                assert_eq!(
                    *events,
                    vec![CentralObservation::UnresolvedDisplayActors {
                        organization: runtime.organization().clone(),
                        workspace: Some(WORKSPACE.parse().unwrap()),
                        surface: ActorDisplaySurface::WebInbox,
                        reason: ActorDisplayFailure::LookupFailed(error),
                        count: 1,
                    }]
                );
            }
        }
    }
}

#[tokio::test]
async fn a_damaged_post_leaves_other_inbox_posts_visible_and_reports_one_skip() {
    let mut db = addressed_board().await;
    sqlx::query("UPDATE workspace_posts SET body='' WHERE post_id=?")
        .bind(inbox_post(5))
        .execute(&mut db)
        .await
        .unwrap();
    let store = InboxStore {
        posts: read_inbox(&mut db, None).await,
        after: None,
        reads: Arc::default(),
        failure: None,
    };
    let reports = Arc::new(AtomicUsize::new(0));
    let sink = reports.clone();
    let runtime = fleet_runtime::FleetRuntime::open(
        WORKSPACE.to_owned().try_into().unwrap(),
        Arc::new(store.clone()),
        store.clone(),
        Arc::new(store.clone()),
        Arc::new(fleet_runtime::ClockIds::new(store)),
        Arc::default(),
        Arc::new(move |event| {
            if let fleet_contracts::CentralObservation::UnreadableStoredRows {
                list: fleet_contracts::StoredList::Inbox,
                skipped,
            } = event
            {
                sink.fetch_add(skipped.count(), Ordering::Relaxed);
            }
        }),
    );
    let page = super::read_person_inbox_page(
        &runtime,
        &READER.parse().unwrap(),
        vec![WORKSPACE.parse().unwrap()],
        None,
        10,
        &serde_json::from_value(serde_json::json!(READER)).unwrap(),
        runtime.organization(),
    )
    .await
    .unwrap();
    assert_eq!(page.items.len(), 4);
    assert_eq!(reports.load(Ordering::Relaxed), 1);
}
