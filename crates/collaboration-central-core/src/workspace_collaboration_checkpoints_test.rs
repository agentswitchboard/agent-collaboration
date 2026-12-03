use super::{
    NoticeItemKind, SELECT_LINK_PARENT_THREAD_SQL, SELECT_REFERENCE_PARENT_THREAD_SQL,
    classify_notice_item_kind,
};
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

    sqlx::query("INSERT INTO workspace_areas (area_id, name, description, state, created_at, updated_at) VALUES (?1, 'Area', 'Desc', 'active', ?2, ?2)")
        .bind(area).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at) VALUES (?1, ?2, 'Thread', ?3, 'open', ?4, ?4)")
        .bind(thread).bind(area).bind(actor).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_posts (post_id, thread_id, author, body, addressees, created_at, updated_at) VALUES (?1, ?2, ?3, 'Post', '[]', ?4, ?4)")
        .bind(post).bind(thread).bind(actor).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_projects (project_id, area_id, title, description, status, created_at, updated_at) VALUES (?1, ?2, 'Project', 'Desc', 'open', ?3, ?3)")
        .bind(project).bind(area).bind(ts).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO workspace_work_log_entries (entry_id, project_id, author, body, category, status, created_at, updated_at) VALUES (?1, ?2, ?3, 'Log', 'log', 'active', ?4, ?4)")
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
        sqlx::query("INSERT INTO workspace_links (link_id, source_kind, source_id, url, title, created_at, updated_at) VALUES (?1, ?2, ?3, 'https://example.invalid', 'Title', ?4, ?4)")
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
        sqlx::query("INSERT INTO workspace_item_references (reference_id, source_kind, source_id, target_kind, target_id, created_at, updated_at) VALUES (?1, ?2, ?3, 'thread', ?4, ?5, ?5)")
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
}
