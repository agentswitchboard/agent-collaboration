use super::*;
use fleet_runtime_ports::workspace_decode_error::corrupt;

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
                        "a" | "r"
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
        let suffix = if sql == INBOX_AFTER_CURSOR_SQL {
            " AND post_id<?"
        } else {
            ""
        };
        let seek = format!(
            "SEARCH a USING COVERING INDEX post_addressees_by_target (target_kind=? AND target_id=? AND target_role=?{suffix})"
        );
        assert_eq!(details.matches(&seek).count(), 3, "{details}");
        assert_eq!(details.matches("SEARCH a ").count(), 3, "{details}");
        assert_eq!(
            details
                .matches("SEARCH p USING INDEX sqlite_autoindex_workspace_posts_1 (post_id=?)")
                .count(),
            4,
            "{details}"
        );
        // Only the two held-role walks and their final merge may sort.
        let actor = plan
            .iter()
            .find(|row| row.get::<&str, _>("detail") == seek)
            .unwrap();
        let actor_parent = actor.get::<i64, _>("parent");
        for sort in plan.iter().filter(|row| {
            row.get::<&str, _>("detail")
                .contains("TEMP B-TREE FOR ORDER BY")
        }) {
            let parent = sort.get::<i64, _>("parent");
            assert_ne!(parent, actor_parent, "{details}");
            assert!(
                plan.iter().any(|row| row.get::<i64, _>("parent") == parent
                    && (row.get::<&str, _>("detail").starts_with("SEARCH r ")
                        || row.get::<&str, _>("detail") == "SCAN c")),
                "{details}"
            );
        }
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
        assert!(details.contains("SEARCH m USING COVERING INDEX read_marks_non_canonical_by_actor (actor_identity_id=?)"),"{details}");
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
    Ok(decode_inbox_rows(&WORKSPACE.parse().unwrap(), &rows)?
        .into_iter()
        .map(|post| post.post_id)
        .collect())
}

#[tokio::test]
async fn inbox_only_includes_roles_held_now_and_resumes_below_the_cursor() {
    let mut db = addressed_board().await;
    let project = "019a0000-0000-7000-8000-000000000030";
    let deliverable = "019a0000-0000-7000-8000-000000000031";
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(r#"
        INSERT INTO workspace_projects VALUES ('{project}','019a0000-0000-7000-8000-000000000002','P','D','open','t','t',1);
        INSERT INTO workspace_deliverables VALUES ('{deliverable}','{project}','D','t','t',1);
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
async fn inbox_refuses_nonpositive_post_positions() {
    let mut db = addressed_board().await;
    for position in [0_i64, -1] {
        sqlx::query("UPDATE workspace_posts SET created_position=? WHERE post_id=?")
            .bind(position)
            .bind(inbox_post(3))
            .execute(&mut db)
            .await
            .unwrap();
        assert_eq!(
            read_ids(&mut db, None).await,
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
