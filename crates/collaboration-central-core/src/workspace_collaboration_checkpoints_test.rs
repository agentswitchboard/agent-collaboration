use super::{
    LiveRelationParent, NoticeItemKind, SELECT_LINK_PARENT_THREAD_SQL,
    SELECT_REFERENCE_PARENT_THREAD_SQL, SELECT_RELATION_CREATED_THREAD_SQL,
    classify_notice_item_kind, decode_created_relation_thread, decode_relation_parent_thread,
};
use central_storage::{ReadOutcome, SqlValue, StoreFailure};
use workspace_ids::{LinkId, PostId, ProjectId, ReferenceId, ThreadId, WorkLogEntryId};
use workspace_model::ItemRef;

fn id<T: std::str::FromStr>(tail: u16) -> T
where
    T::Err: std::fmt::Debug,
{
    format!("019f0000-0000-7000-8000-00000000{tail:04x}")
        .parse()
        .unwrap()
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn a_missing_actor_cannot_supply_a_direct_sender_origin() {
    use crate::central_timers::{HeldTime, OutsideWakeDispatch};
    use crate::mcp_control_plane::SqliteCentral;
    use central_engine_test_support::sqlite::{database, key};
    use fleet_runtime::{ClockIds, FleetRuntime};
    use fleet_runtime_ports::SyncTime;
    use std::sync::Arc;
    use workspace_model::central_mail::MessageSender;

    let db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let clock = HeldTime(SyncTime::from_unix_millis(1_794_571_200_000));
    let runtime = FleetRuntime::open(
        key(1).try_into().unwrap(),
        Arc::new(SqliteCentral::from_connection(db)),
        OutsideWakeDispatch,
        Arc::new(clock),
        Arc::new(ClockIds::new(clock)),
        Default::default(),
        Arc::new(|_| panic!("strict sender lookup used display fallback")),
    );
    let sender = MessageSender::Actor(id(2));
    assert!(matches!(
        super::resolve_direct_sender(&runtime, &sender, None).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        super::resolve_direct_sender(&runtime, &MessageSender::Central, None).await,
        Ok(None)
    ));
}

#[test]
fn private_items_with_invited_thread_id_never_classify_as_thread() {
    let invited: ThreadId = id(1);
    let other: ThreadId = id(2);
    let post: PostId = id(3);
    let project: ProjectId = id(4);
    let work_log: WorkLogEntryId = id(5);
    let link: LinkId = id(6);
    let reference: ReferenceId = id(7);

    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), None),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Thread(invited.clone()), Some(&other)),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Post(post.clone()), Some(&invited)),
        NoticeItemKind::Thread(&invited)
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Post(post), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Link(link.clone()), Some(&invited)),
        NoticeItemKind::LinkOnThread {
            link_id: &link,
            thread_id: &invited,
        }
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Link(link), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Reference(reference.clone()), Some(&invited)),
        NoticeItemKind::ReferenceOnThread {
            reference_id: &reference,
            thread_id: &invited,
        }
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Reference(reference), None),
        NoticeItemKind::InternalWorkLog
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::Project(project), Some(&invited)),
        NoticeItemKind::InternalProject
    );
    assert_eq!(
        classify_notice_item_kind(&ItemRef::WorkLogEntry(work_log), Some(&invited)),
        NoticeItemKind::InternalWorkLog
    );
}

#[test]
fn strict_reference_source_decoder_accepts_only_six_valid_kinds_and_rejects_invalid_as_corrupt() {
    let tid: ThreadId = id(0x20);
    let make_row = |source_kind: &str, resolved: SqlValue| ReadOutcome {
        columns: vec!["source_kind".to_owned(), "resolved_thread_id".to_owned()],
        rows: vec![vec![SqlValue::Text(source_kind.to_owned()), resolved]],
    };

    // Absent live row signals fallback to append-only workspace_changes.
    assert_eq!(
        decode_relation_parent_thread(
            &ReadOutcome {
                columns: vec!["source_kind".to_owned(), "resolved_thread_id".to_owned()],
                rows: vec![],
            },
            "workspace_links.source_kind",
        )
        .unwrap(),
        LiveRelationParent::Absent
    );

    // 1-2: thread & post resolve to thread parent.
    assert_eq!(
        decode_relation_parent_thread(
            &make_row("thread", SqlValue::Text(tid.to_string())),
            "workspace_links.source_kind",
        )
        .unwrap(),
        LiveRelationParent::FoundThread(tid.clone())
    );
    assert_eq!(
        decode_relation_parent_thread(
            &make_row("post", SqlValue::Text(tid.to_string())),
            "workspace_item_references.source_kind",
        )
        .unwrap(),
        LiveRelationParent::FoundThread(tid.clone())
    );
    assert_eq!(
        decode_relation_parent_thread(
            &make_row("post", SqlValue::Null),
            "workspace_item_references.source_kind",
        )
        .unwrap(),
        LiveRelationParent::FoundPrivate
    );
    assert!(matches!(
        decode_relation_parent_thread(
            &make_row("thread", SqlValue::Null),
            "workspace_links.source_kind",
        ),
        Err(StoreFailure::Corrupt { .. })
    ));

    // 3-6: the remaining 4 valid ReferenceSource variants decode cleanly as private non-thread.
    for private_kind in ["initiative", "deliverable", "workLogEntry", "backlogItem"] {
        assert_eq!(
            decode_relation_parent_thread(
                &make_row(private_kind, SqlValue::Null),
                "workspace_links.source_kind",
            )
            .unwrap(),
            LiveRelationParent::FoundPrivate,
            "valid ReferenceSource kind {private_kind} must decode cleanly as FoundPrivate"
        );
    }

    // Invalid source_kind values MUST fail closed with StoreFailure::Corrupt.
    for invalid_kind in [
        "project",
        "issue",
        "link",
        "reference",
        "area",
        "workspace",
        "threadMember",
        "projectRole",
        "deliverableRole",
        "garbage",
    ] {
        for field in [
            "workspace_links.source_kind",
            "workspace_item_references.source_kind",
        ] {
            assert!(
                matches!(
                    decode_relation_parent_thread(&make_row(invalid_kind, SqlValue::Null), field),
                    Err(StoreFailure::Corrupt { .. })
                ),
                "invalid source_kind {invalid_kind:?} on {field} must return StoreFailure::Corrupt"
            );
        }
    }

    // Created-change fallback decoder.
    assert_eq!(
        decode_created_relation_thread(&ReadOutcome {
            columns: vec!["thread_id".to_owned()],
            rows: vec![],
        })
        .unwrap(),
        None
    );
    assert_eq!(
        decode_created_relation_thread(&ReadOutcome {
            columns: vec!["thread_id".to_owned()],
            rows: vec![vec![SqlValue::Null]],
        })
        .unwrap(),
        None
    );
    assert_eq!(
        decode_created_relation_thread(&ReadOutcome {
            columns: vec!["thread_id".to_owned()],
            rows: vec![vec![SqlValue::Text(tid.to_string())]],
        })
        .unwrap(),
        Some(tid)
    );
    assert!(matches!(
        decode_created_relation_thread(&ReadOutcome {
            columns: vec!["thread_id".to_owned()],
            rows: vec![vec![SqlValue::Text("not-a-thread-id".to_owned())]],
        }),
        Err(StoreFailure::Corrupt { .. })
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn link_and_reference_parent_queries_resolve_thread_post_and_private_sources() {
    use sqlx::{Connection, Row, SqliteConnection};

    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut connection)
        .await
        .unwrap();
    let area = "019f0000-0000-7000-8000-00000000aa01";
    let thread = "019f0000-0000-7000-8000-00000000aa02";
    let post = "019f0000-0000-7000-8000-00000000aa03";
    let project = "019f0000-0000-7000-8000-00000000aa04";
    let work_log = "019f0000-0000-7000-8000-00000000aa05";
    let actor = "019f0000-0000-7000-8000-00000000aa06";
    let ts = "2026-12-03T10:00:00.000Z";

    sqlx::query("INSERT INTO workspace_areas (area_id, name, description, state, created_at, updated_at, created_position) VALUES (?1, 'Area', 'Desc', 'active', ?2, ?2, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_areas))")
        .bind(area).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at, created_position) VALUES (?1, ?2, 'Thread', ?3, 'open', ?4, ?4, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_threads))")
        .bind(thread).bind(area).bind(actor).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_posts (post_id, thread_id, author, body, addressees, created_at, updated_at, created_position) VALUES (?1, ?2, ?3, 'Post', '[]', ?4, ?4, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_posts))")
        .bind(post).bind(thread).bind(actor).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_projects (project_id, area_id, title, description, status, created_at, updated_at, created_position) VALUES (?1, ?2, 'Project', 'Desc', 'open', ?3, ?3, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_projects))")
        .bind(project).bind(area).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_work_log_entries (entry_id, project_id, author, body, category, status, created_at, updated_at, created_position) VALUES (?1, ?2, ?3, 'Log', 'log', 'active', ?4, ?4, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_work_log_entries))")
        .bind(work_log).bind(project).bind(actor).bind(ts).execute(&mut connection).await.unwrap();

    // Links: on thread, on post (in thread), and on private workLogEntry.
    for (link_id, kind, source) in [
        ("019f0000-0000-7000-8000-00000000ab01", "thread", thread),
        ("019f0000-0000-7000-8000-00000000ab02", "post", post),
        (
            "019f0000-0000-7000-8000-00000000ab03",
            "workLogEntry",
            work_log,
        ),
    ] {
        sqlx::query("INSERT INTO workspace_links (link_id, source_kind, source_id, url, title, created_at, updated_at, created_position) VALUES (?1, ?2, ?3, 'https://example.invalid', 'Title', ?4, ?4, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_links))")
            .bind(link_id).bind(kind).bind(source).bind(ts).execute(&mut connection).await.unwrap();
    }

    // References: on thread, on post (in thread), and on private workLogEntry.
    for (ref_id, kind, source) in [
        ("019f0000-0000-7000-8000-00000000ac01", "thread", thread),
        ("019f0000-0000-7000-8000-00000000ac02", "post", post),
        (
            "019f0000-0000-7000-8000-00000000ac03",
            "workLogEntry",
            work_log,
        ),
    ] {
        sqlx::query("INSERT INTO workspace_item_references (reference_id, source_kind, source_id, target_kind, target_id, created_at, updated_at, created_position) VALUES (?1, ?2, ?3, 'thread', ?4, ?5, ?5, (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_item_references))")
            .bind(ref_id).bind(kind).bind(source).bind(thread).bind(ts).execute(&mut connection).await.unwrap();
    }

    for (link_id, expected) in [
        ("019f0000-0000-7000-8000-00000000ab01", Some(thread)),
        ("019f0000-0000-7000-8000-00000000ab02", Some(thread)),
        ("019f0000-0000-7000-8000-00000000ab03", None),
    ] {
        let row = sqlx::query(SELECT_LINK_PARENT_THREAD_SQL)
            .bind(link_id)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        let resolved: Option<String> = row.try_get("resolved_thread_id").unwrap();
        assert_eq!(resolved.as_deref(), expected);
    }

    for (ref_id, expected) in [
        ("019f0000-0000-7000-8000-00000000ac01", Some(thread)),
        ("019f0000-0000-7000-8000-00000000ac02", Some(thread)),
        ("019f0000-0000-7000-8000-00000000ac03", None),
    ] {
        let row = sqlx::query(SELECT_REFERENCE_PARENT_THREAD_SQL)
            .bind(ref_id)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        let resolved: Option<String> = row.try_get("resolved_thread_id").unwrap();
        assert_eq!(resolved.as_deref(), expected);
    }

    // Verify created-change fallback query against workspace_changes (and its index plan).
    sqlx::query("INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id, project_id, actor, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, ?8)")
        .bind("019f0000-0000-7000-8000-00000000ad01").bind(1_i64).bind("created").bind("link").bind("019f0000-0000-7000-8000-00000000ab01").bind(Some(thread)).bind(actor).bind(ts)
        .execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id, project_id, actor, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, ?8)")
        .bind("019f0000-0000-7000-8000-00000000ad02").bind(2_i64).bind("created").bind("link").bind("019f0000-0000-7000-8000-00000000ab03").bind(Option::<&str>::None).bind(actor).bind(ts)
        .execute(&mut connection).await.unwrap();
    // Even if a subsequent removed row carries a thread_id, created-change fallback reads the created row.
    sqlx::query("INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id, project_id, actor, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, ?8)")
        .bind("019f0000-0000-7000-8000-00000000ad03").bind(3_i64).bind("removed").bind("link").bind("019f0000-0000-7000-8000-00000000ab03").bind(Some(thread)).bind(actor).bind(ts)
        .execute(&mut connection).await.unwrap();

    let created_shared: Option<String> = sqlx::query(SELECT_RELATION_CREATED_THREAD_SQL)
        .bind("link")
        .bind("019f0000-0000-7000-8000-00000000ab01")
        .fetch_one(&mut connection)
        .await
        .unwrap()
        .try_get("thread_id")
        .unwrap();
    assert_eq!(created_shared.as_deref(), Some(thread));

    let created_private: Option<String> = sqlx::query(SELECT_RELATION_CREATED_THREAD_SQL)
        .bind("link")
        .bind("019f0000-0000-7000-8000-00000000ab03")
        .fetch_one(&mut connection)
        .await
        .unwrap()
        .try_get("thread_id")
        .unwrap();
    assert_eq!(created_private, None);

    let plan_rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {SELECT_RELATION_CREATED_THREAD_SQL}"
    )))
    .bind("link")
    .bind("019f0000-0000-7000-8000-00000000ab01")
    .fetch_all(&mut connection)
    .await
    .unwrap();
    let plan: String = plan_rows
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        plan.contains("changes_by_item"),
        "expected changes_by_item index in EXPLAIN QUERY PLAN, got: {plan}"
    );
}
