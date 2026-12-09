use super::{INBOX_SQL, decode_inbox_post, merge_newest_first};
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
        "INSERT INTO workspace_areas (area_id, name, description, state, created_at, updated_at) \
         VALUES ('019a0000-0000-7000-8000-000000000002', 'A', 'D', 'open', 't', 't'); \
         INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at) \
         VALUES ('{MARKED_THREAD}', '019a0000-0000-7000-8000-000000000002', 'T', '{AUTHOR}', 'open', 't', 't'), \
                ('{UNMARKED_THREAD}', '019a0000-0000-7000-8000-000000000002', 'T', '{AUTHOR}', 'open', 't', 't');"
    );
    for (position, thread) in (1_u64..).zip(threads) {
        let post_id = inbox_post(position);
        seed.push_str(&format!(
            " INSERT INTO workspace_posts (post_id, thread_id, author, body, addressees, created_at, updated_at) \
              VALUES ('{post_id}', '{thread}', '{AUTHOR}', 'p', '{addressees}', '2026-12-09T00:00:00Z', 't'); \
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
async fn read_inbox(connection: &mut SqliteConnection) -> ReadOutcome {
    let rows = sqlx::query(INBOX_SQL)
        .bind(READER)
        .bind(None::<String>)
        .bind(10_i64)
        .fetch_all(connection)
        .await
        .unwrap();
    let columns = rows.first().map_or_else(Vec::new, |row| {
        row.columns()
            .iter()
            .map(|column| column.name().to_owned())
            .collect()
    });
    let rows = rows
        .iter()
        .map(|row| {
            (0..row.len())
                .map(|index| match row.try_get::<i64, _>(index) {
                    Ok(value) => SqlValue::Integer(SafeInteger::new(value).unwrap()),
                    Err(_) => SqlValue::Text(row.get::<String, _>(index)),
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
    let rows = read_inbox(&mut connection).await;
    let read: Vec<(PostId, bool)> = rows
        .rows
        .iter()
        .map(|row| {
            let post = decode_inbox_post(&workspace, &rows, row).unwrap();
            (post.post_id, post.read)
        })
        .collect();

    // Assert: newest first; the inbox mark covers position 1, the thread
    // mark positions 2 and 3 of its own thread; nothing covers 4 or 5.
    let expected: Vec<(PostId, bool)> = [(5, false), (4, false), (3, true), (2, true), (1, true)]
        .into_iter()
        .map(|(position, read)| (inbox_post(position).parse().unwrap(), read))
        .collect();
    assert_eq!(read, expected);
}
