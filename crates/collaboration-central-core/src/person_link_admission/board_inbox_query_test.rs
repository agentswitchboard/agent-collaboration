use super::super::decode_inbox_post;
use super::*;
#[path = "board/board_inbox_upgrade_test.rs"]
mod upgrade;
use fleet_runtime_ports::{stored_values::string, workspace_decode_error::corrupt};

#[tokio::test]
async fn inbox_seeks_marks_active_roles_and_the_post_cursor() {
    let mut db = addressed_board().await;
    for sql in [INBOX_FIRST_PAGE_SQL, INBOX_AFTER_CURSOR_SQL] {
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(&mut db)
            .await
            .unwrap();
        let steps: Vec<_> = plan.iter().map(|r| r.get::<String, _>("detail")).collect();
        let details = steps.join(" | ");
        eprintln!("inbox plan {details}");
        assert!(
            !details.contains("workspace_changes") && !details.contains("json_each"),
            "{details}"
        );
        for step in &steps {
            let scanned = step
                .strip_prefix("SCAN ")
                .and_then(|value| value.split_whitespace().next());
            assert!(
                !matches!(
                    scanned,
                    Some(
                        "a" | "m"
                            | "workspace_read_marks"
                            | "r"
                            | "p"
                            | "workspace_posts"
                            | "workspace_post_addressees"
                            | "workspace_project_roles"
                            | "workspace_deliverable_roles"
                    )
                ),
                "{details}"
            );
        }
        // Each target seek and its post lookup must be siblings in the same
        // scalar subquery. Sorting is allowed only after the walks are bounded.
        let mut walks = Vec::new();
        for node in &plan {
            if !node
                .get::<&str, _>("detail")
                .starts_with("CORRELATED SCALAR SUBQUERY")
            {
                continue;
            }
            let children = plan
                .iter()
                .filter(|row| row.get::<i64, _>("parent") == node.get::<i64, _>("id"))
                .map(|row| row.get::<&str, _>("detail"))
                .collect::<Vec<_>>();
            if children.iter().any(|step| step.starts_with("SEARCH a ")) {
                let parent = plan
                    .iter()
                    .find(|row| row.get::<i64, _>("id") == node.get::<i64, _>("parent"))
                    .unwrap();
                walks.push((parent.get::<&str, _>("detail"), children));
            }
        }
        assert_eq!(walks.len(), 2, "{details}");
        let initial_range = if sql == INBOX_AFTER_CURSOR_SQL {
            " AND post_id<?"
        } else {
            ""
        };
        for ((phase, walk), (expected_phase, range)) in walks.iter().zip([
            ("SETUP", initial_range),
            ("RECURSIVE STEP", " AND post_id<?"),
        ]) {
            assert_eq!(*phase, expected_phase, "{details}");
            let seek = format!(
                "SEARCH a USING COVERING INDEX post_addressees_by_target \
                 (target_kind=? AND target_id=? AND target_role=?{range})"
            );
            assert_eq!(
                walk,
                &[
                    seek.as_str(),
                    "SEARCH p USING INDEX sqlite_autoindex_workspace_posts_1 (post_id=?)"
                ],
                "{details}"
            );
        }
        assert_eq!(details.matches("SEARCH a ").count(), 2, "{details}");
        assert_eq!(
            details
                .matches("SEARCH p USING INDEX sqlite_autoindex_workspace_posts_1 (post_id=?)")
                .count(),
            3,
            "{details}"
        );
        for index in [
            "project_roles_active_by_holder",
            "deliverable_roles_active_by_holder",
        ] {
            assert!(
                ["INDEX", "COVERING INDEX"]
                    .iter()
                    .any(|kind| details
                        .contains(&format!("SEARCH r USING {kind} {index} (holder=?)"))),
                "{details}"
            );
        }
        let malformed_seek = "SEARCH m USING COVERING INDEX read_marks_non_canonical_by_actor";
        assert!(
            details.contains(&format!("{malformed_seek} (actor_identity_id=?)")),
            "{details}"
        );
        let mut correlated = Vec::new();
        for row in &plan {
            if row
                .get::<&str, _>("detail")
                .contains("SEARCH m USING INDEX read_marks_scope (actor_identity_id=? AND scope=?)")
            {
                let parent = plan
                    .iter()
                    .find(|p| p.get::<i64, _>("id") == row.get::<i64, _>("parent"))
                    .unwrap();
                let kind = parent.get::<&str, _>("detail");
                assert!(kind.contains("SCALAR SUBQUERY"), "{details}");
                correlated.push(kind.starts_with("CORRELATED"));
            }
        }
        correlated.sort();
        assert_eq!(correlated, [false, true], "{details}");
    }
}

async fn read_ids(
    db: &mut SqliteConnection,
    after: Option<u64>,
) -> Result<Vec<PostId>, StoreFailure> {
    let cursor = after.map(|n| inbox_post(n).parse().unwrap());
    let rows = read_inbox(db, cursor.as_ref()).await;
    Ok(
        decode_inbox_rows(&mut Default::default(), &WORKSPACE.parse().unwrap(), &rows)?
            .into_iter()
            .map(|post| post.post_id)
            .collect(),
    )
}

#[tokio::test]
async fn inbox_only_includes_roles_held_now_and_resumes_below_the_cursor() {
    let mut db = addressed_board().await;
    let project = "019a0000-0000-7000-8000-000000000030";
    let deliverable = "019a0000-0000-7000-8000-000000000031";
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        INSERT INTO workspace_projects VALUES ('{project}','019a0000-0000-7000-8000-000000000002','P','D','open','t','t',1);
        INSERT INTO workspace_deliverables(deliverable_id,project_id,title,created_at,updated_at,created_position) VALUES ('{deliverable}','{project}','D','t','t',1);
        INSERT INTO workspace_project_roles VALUES ('019a0000-0000-7000-8000-000000000032','{project}','advisor','{READER}','t',NULL,'t','t',1);
        INSERT INTO workspace_deliverable_roles VALUES ('019a0000-0000-7000-8000-000000000033','{deliverable}','reviewer','{READER}','t',NULL,'t','t',1);
        DELETE FROM workspace_post_addressees WHERE post_id IN (SELECT post_id FROM workspace_posts WHERE created_position IN (2,3));
        INSERT INTO workspace_post_addressees SELECT '019a0000-0000-7000-8006-000000000003',post_id,'projectRole','{project}','advisor','t','t' FROM workspace_posts WHERE created_position=3;
        INSERT INTO workspace_post_addressees SELECT '019a0000-0000-7000-8006-000000000002',post_id,'deliverableRole','{deliverable}','reviewer','t','t' FROM workspace_posts WHERE created_position=2;
        UPDATE workspace_posts SET addressees='[{{"kind":"projectRole","projectId":"{project}","role":"advisor"}}]' WHERE created_position=3;
        UPDATE workspace_posts SET addressees='[{{"kind":"deliverableRole","deliverableId":"{deliverable}","role":"reviewer"}}]' WHERE created_position=2;
    "#))).execute(&mut db).await.unwrap();
    let id = |n| inbox_post(n).parse::<PostId>().unwrap();
    assert_eq!(
        read_ids(&mut db, Some(4)).await.unwrap(),
        [id(3), id(2), id(1)]
    );
    // The same post reaches the reader via two roles, then only one, then neither.
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        INSERT INTO workspace_post_addressees SELECT '019a0000-0000-7000-8006-000000000009',post_id,'projectRole','{project}','advisor','t','t' FROM workspace_posts WHERE created_position=2;
        UPDATE workspace_posts SET addressees=json_insert(addressees,'$[#]',json_object('kind','projectRole','projectId','{project}','role','advisor')) WHERE created_position=2;
    "#))).execute(&mut db).await.unwrap();
    assert_eq!(
        read_ids(&mut db, Some(4)).await.unwrap(),
        [id(3), id(2), id(1)]
    );
    sqlx::query("UPDATE workspace_project_roles SET ended_at='2026-12-10T00:00:00Z'")
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(read_ids(&mut db, Some(4)).await.unwrap(), [id(2), id(1)]);
    sqlx::query("UPDATE workspace_deliverable_roles SET ended_at='2026-12-10T00:00:00Z'")
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(
        read_ids(&mut db, None).await.unwrap(),
        [id(5), id(4), id(1)]
    );
    sqlx::query("INSERT INTO workspace_project_roles SELECT '019a0000-0000-7000-8000-000000000034',project_id,role,holder,'t',NULL,'t','t',2 FROM workspace_project_roles").execute(&mut db).await.unwrap();
    assert_eq!(
        read_ids(&mut db, Some(4)).await.unwrap(),
        [id(3), id(2), id(1)]
    );
    sqlx::query("UPDATE workspace_posts SET author=? WHERE created_position IN (1,2)")
        .bind(READER)
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(read_ids(&mut db, Some(4)).await.unwrap(), [id(3)]);
}

#[tokio::test]
async fn inbox_skips_nonpositive_post_positions_and_reports_one_skip() {
    let mut db = addressed_board().await;
    let workspace = WORKSPACE.parse().unwrap();
    let damaged_id = inbox_post(3);
    for position in [0_i64, -1] {
        sqlx::query("UPDATE workspace_posts SET created_position=? WHERE post_id=?")
            .bind(position)
            .bind(&damaged_id)
            .execute(&mut db)
            .await
            .unwrap();
        let rows = read_inbox(&mut db, None).await;
        let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
        let posts = decode_inbox_rows(&mut skipped, &workspace, &rows).unwrap();
        assert_eq!(
            posts
                .into_iter()
                .map(|post| post.post_id)
                .collect::<Vec<_>>(),
            [5, 4, 2, 1].map(|n| inbox_post(n).parse::<PostId>().unwrap())
        );
        assert_eq!(skipped.count(), 1);

        let damaged_row = rows
            .rows
            .iter()
            .find(|row| string(&rows, row, "post_id").unwrap() == damaged_id)
            .unwrap();
        assert_eq!(
            decode_inbox_post(&workspace, &rows, damaged_row).map(|_| ()),
            Err(corrupt("workspace_posts.created_position"))
        );
    }
}

#[tokio::test]
async fn malformed_marks_fail_even_when_the_page_is_empty() {
    for scope in [
        "{".to_owned(),
        format!(r#"{{"thread_id":"{MARKED_THREAD}","kind":"thread"}}"#),
    ] {
        let mut db = addressed_board().await;
        assert!(read_ids(&mut db, Some(1)).await.unwrap().is_empty());
        sqlx::query("UPDATE workspace_read_marks SET scope=? WHERE actor_identity_id=? AND through_position=3")
            .bind(scope).bind(READER).execute(&mut db).await.unwrap();
        for after in [None, Some(4), Some(1)] {
            assert_eq!(
                read_ids(&mut db, after).await,
                Err(corrupt("workspace_read_marks.scope"))
            );
        }
        sqlx::query("DELETE FROM workspace_post_addressees")
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query("DELETE FROM workspace_posts")
            .execute(&mut db)
            .await
            .unwrap();
        assert_eq!(
            read_ids(&mut db, None).await,
            Err(corrupt("workspace_read_marks.scope"))
        );
    }
}

#[tokio::test]
async fn inbox_work_skips_newer_posts_and_unrelated_reader_marks() {
    let mut work = Vec::new();
    for size in [200, 2000] {
        let mut db = addressed_board().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("
            WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<{size})
            INSERT INTO workspace_posts SELECT printf('019a0000-0000-7000-8003-%012x',n),
                '{MARKED_THREAD}','{AUTHOR}','Newer','[]','t','t',n+5 FROM seq;
            WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<{size})
            INSERT INTO workspace_read_marks SELECT printf('019a0000-0000-7000-8004-%012x',n),'{READER}',
                json_object('kind','thread','thread_id',printf('019a0000-0000-7000-8005-%012x',n)),99,'t','t' FROM seq;
        "))).execute(&mut db).await.unwrap();
        let instructions = Arc::new(AtomicUsize::new(0));
        let counter = instructions.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let ids = read_ids(&mut db, Some(4)).await.unwrap();
        db.lock_handle().await.unwrap().remove_progress_handler();
        assert_eq!(
            ids,
            [3, 2, 1].map(|n| inbox_post(n).parse::<PostId>().unwrap())
        );
        work.push(instructions.load(Ordering::Relaxed));
    }
    eprintln!("inbox instructions {work:?}");
    assert!(work[0] > 0 && work[1] < work[0] * 2, "{work:?}");
}

async fn seed_unrelated_posts(db: &mut SqliteConnection, size: usize) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<{size})
        INSERT INTO workspace_posts SELECT printf('01990000-0000-7000-8003-%012x',n),
          '{MARKED_THREAD}','{AUTHOR}','Older',
          CASE n%3 WHEN 0 THEN '[]'
          WHEN 1 THEN '[{{"kind":"actor","actorIdentityId":"{OTHER_READER}"}}]'
          ELSE '[{{"kind":"projectRole","projectId":"{WORKSPACE}","role":"advisor"}},{{"kind":"deliverableRole","deliverableId":"{MARKED_THREAD}","role":"reviewer"}}]' END,
          '2026-12-08T00:00:00Z','t',n+5 FROM seq;
        INSERT INTO workspace_post_addressees
        SELECT printf('01990000-0000-7000-8004-%012x',p.created_position*2+j.key),p.post_id,
          j.value->>'kind',coalesce(j.value->>'actorIdentityId',j.value->>'projectId',j.value->>'deliverableId'),
          coalesce(j.value->>'role',''),'t','t'
        FROM workspace_posts p,json_each(p.addressees) j WHERE p.created_position>5;
    "#))).execute(&mut *db).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_post_addressees")
        .fetch_one(db)
        .await
        .unwrap();
    assert!(count >= i64::try_from(size).unwrap());
}

#[tokio::test]
async fn inbox_work_skips_unrelated_older_targets_on_both_pages() {
    let mut work = [Vec::new(), Vec::new()];
    for size in [100, 5000] {
        let mut db = addressed_board().await;
        seed_unrelated_posts(&mut db, size).await;
        for (steps, after) in work.iter_mut().zip([None, Some(4)]) {
            let instructions = Arc::new(AtomicUsize::new(0));
            let counter = instructions.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
            let ids = read_ids(&mut db, after).await.unwrap();
            db.lock_handle().await.unwrap().remove_progress_handler();
            let expected = (1..after.unwrap_or(6))
                .rev()
                .map(|n| inbox_post(n).parse::<PostId>().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(ids, expected);
            steps.push(instructions.load(Ordering::Relaxed));
        }
    }
    eprintln!("inbox VM steps first/cursor {work:?}");
    for steps in work {
        assert!(steps[0] > 0 && steps[1] < steps[0] * 2, "{steps:?}");
    }
}

const HISTORY_PROJECT: &str = "019a0000-0000-7000-8000-000000000030";
const HISTORY_DELIVERABLE: &str = "019a0000-0000-7000-8000-000000000031";

fn history_post(serial: usize) -> PostId {
    format!("01990000-0000-7000-8003-{serial:012x}")
        .parse()
        .unwrap()
}

async fn held_role_history(size: usize) -> SqliteConnection {
    let mut db = addressed_board().await;
    let seed = format!(
        r#"
        INSERT INTO workspace_projects VALUES
          ('{HISTORY_PROJECT}','019a0000-0000-7000-8000-000000000002','P','D','open','t','t',1);
        INSERT INTO workspace_deliverables(deliverable_id,project_id,title,created_at,updated_at,created_position) VALUES
          ('{HISTORY_DELIVERABLE}','{HISTORY_PROJECT}','D','t','t',1);
        INSERT INTO workspace_project_roles VALUES
          ('019a0000-0000-7000-8000-000000000032','{HISTORY_PROJECT}','advisor',
           '{READER}','t',NULL,'t','t',1);
        INSERT INTO workspace_deliverable_roles VALUES
          ('019a0000-0000-7000-8000-000000000033','{HISTORY_DELIVERABLE}','reviewer',
           '{READER}','t',NULL,'t','t',1);
        WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<{size}),
        targets(roles) AS (SELECT json_array(
            json_object('kind','projectRole','projectId','{HISTORY_PROJECT}','role','advisor'),
            json_object('kind','deliverableRole','deliverableId','{HISTORY_DELIVERABLE}',
                        'role','reviewer')))
        INSERT INTO workspace_posts
        SELECT printf('01990000-0000-7000-8003-%012x',n),'{MARKED_THREAD}','{AUTHOR}','History',
            CASE WHEN n%4=0 THEN json_insert(roles,'$[#]',
                 json_object('kind','actor','actorIdentityId','{READER}'))
                 ELSE roles END,
            '2026-12-08T00:00:00Z','t',n+5 FROM seq CROSS JOIN targets;
        INSERT INTO workspace_post_addressees
        SELECT printf('01990000-0000-7000-8004-%012x',p.created_position*3+j.key),p.post_id,
            j.value->>'kind',
            coalesce(j.value->>'actorIdentityId',j.value->>'projectId',j.value->>'deliverableId'),
            coalesce(j.value->>'role',''),'t','t'
        FROM workspace_posts p,json_each(p.addressees) j WHERE p.created_position>5;
    "#
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(&mut db)
        .await
        .unwrap();
    db
}

async fn history_page(
    db: &mut SqliteConnection,
    cursor: Option<PostId>,
    fetch: i64,
) -> Vec<PostId> {
    let statement = match &cursor {
        None => sqlx::query(INBOX_FIRST_PAGE_SQL).bind(READER),
        Some(after) => sqlx::query(INBOX_AFTER_CURSOR_SQL)
            .bind(READER)
            .bind(after.as_str()),
    };
    statement
        .bind(fetch)
        .fetch_all(db)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<&str, _>("post_id").parse().unwrap())
        .collect()
}

#[tokio::test]
async fn inbox_work_stays_bounded_as_held_role_history_grows_on_both_pages() {
    let mut work = [Vec::new(), Vec::new()];
    for size in [100, 5000] {
        let mut db = held_role_history(size).await;
        // Five newer direct posts precede the shared history. Every fourth
        // history post is also addressed directly, so it must appear only once.
        let expected = (1..=5)
            .rev()
            .map(|n| inbox_post(n).parse::<PostId>().unwrap())
            .chain((1..=size).rev().map(history_post))
            .collect::<Vec<_>>();
        for (steps, offset) in work.iter_mut().zip([0, 11]) {
            let cursor = (offset > 0).then(|| expected[offset - 1].clone());
            let instructions = Arc::new(AtomicUsize::new(0));
            let counter = instructions.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
            let page = history_page(&mut db, cursor, 11).await;
            db.lock_handle().await.unwrap().remove_progress_handler();
            assert_eq!(page, expected[offset..offset + 11]);
            steps.push(instructions.load(Ordering::Relaxed));
        }
    }
    eprintln!("held-role VM steps first/cursor {work:?}");
    for steps in work {
        assert!(steps[0] > 0 && steps[1] < steps[0] * 2, "{steps:?}");
    }
}

#[tokio::test]
async fn repeated_grants_and_addressees_do_not_spend_page_slots() {
    let mut db = held_role_history(12).await;
    let duplicate_grant = "INSERT INTO workspace_project_roles
        SELECT '019a0000-0000-7000-8000-000000000034',project_id,role,holder,'t',NULL,'t','t',2
        FROM workspace_project_roles";
    let duplicate_address = "INSERT INTO workspace_post_addressees
        SELECT '019a0000-0000-7000-8000-000000000035',post_id,target_kind,
               target_id,target_role,'t','t'
        FROM workspace_post_addressees
        WHERE target_kind='projectRole' ORDER BY post_id DESC LIMIT 1";
    for insert in [duplicate_grant, duplicate_address] {
        let error = sqlx::query(insert).execute(&mut db).await.unwrap_err();
        assert!(error.as_database_error().unwrap().is_unique_violation());
    }
    // Permit deliberately duplicated rows only in this private in-memory database.
    sqlx::raw_sql(
        "DROP INDEX project_roles_one_active;
         DROP INDEX post_addressees_by_target;
         CREATE INDEX post_addressees_by_target ON workspace_post_addressees(
             target_kind,target_id,target_role,post_id DESC);",
    )
    .execute(&mut db)
    .await
    .unwrap();
    for insert in [duplicate_grant, duplicate_address] {
        assert_eq!(
            sqlx::query(insert)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
    }
    // Only the duplicated project target now covers the full history.
    sqlx::query("UPDATE workspace_deliverable_roles SET ended_at='2026-12-10T00:00:00Z'")
        .execute(&mut db)
        .await
        .unwrap();
    let newest = inbox_post(5).parse::<PostId>().unwrap();
    let before_history = inbox_post(1).parse::<PostId>().unwrap();
    assert_eq!(history_page(&mut db, None, 1).await, [newest]);
    assert_eq!(
        history_page(&mut db, Some(before_history.clone()), 1).await,
        [history_post(12)]
    );
    assert_eq!(
        history_page(&mut db, Some(history_post(12)), 1).await,
        [history_post(11)]
    );
    assert_eq!(
        history_page(&mut db, Some(before_history), 4).await,
        [12, 11, 10, 9].map(history_post)
    );
}
