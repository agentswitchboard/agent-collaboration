use central_storage::{GuardedStatement, SqlValue};
use fleet_runtime::workspace_request_log::retain_workspace_request;
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use workspace_model::WorkspaceResult;

const CUTOFF: &str = "2026-12-10T10:00:00Z";

fn retention_batch(serial: u32) -> Vec<GuardedStatement> {
    retain_workspace_request(
        &format!("019a0000-0000-7000-8001-{serial:012x}")
            .parse()
            .unwrap(),
        &"019a0000-0000-7000-8002-000000000001".parse().unwrap(),
        "digest",
        &WorkspaceResult::Refused(workspace_model::RefusalReason::RequestIdReused),
        "2026-12-11T10:00:00Z",
        CUTOFF,
    )
    .unwrap()
}

async fn request_log(expired: i64) -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1+5)
        INSERT INTO workspace_request_log
        SELECT printf('019a0000-0000-7000-8000-%012x',n),'caller','digest',printf('answer%d',n),
          strftime('%Y-%m-%dT%H:%M:%SZ',?2,printf('%d seconds',n-?1)),?2 FROM seq",
    )
    .bind(expired)
    .bind(CUTOFF)
    .execute(&mut db)
    .await
    .unwrap();
    db
}

async fn retain_batch(db: &mut SqliteConnection, serial: u32) {
    let mut tx = db.begin().await.unwrap();
    for guarded in retention_batch(serial) {
        let mut query = sqlx::query(guarded.statement.sql);
        for arg in guarded.statement.args {
            let SqlValue::Text(value) = arg else {
                panic!("unexpected retention bind")
            };
            query = query.bind(value);
        }
        query.execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn request_prune_seeks_the_age_index_and_deletes_by_rowid() {
    let mut db = request_log(200).await;
    let sql = retention_batch(1)[1].statement.sql;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .bind(CUTOFF)
        .fetch_all(&mut db)
        .await
        .unwrap();
    let plan = rows
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect::<Vec<_>>()
        .join(" | ");
    eprintln!("prune plan {plan}");
    assert!(
        plan.contains(
            "SEARCH workspace_request_log USING COVERING INDEX request_log_age (created_at<?)"
        ),
        "{plan}"
    );
    assert!(
        plan.contains("SEARCH workspace_request_log USING INTEGER PRIMARY KEY (rowid=?)"),
        "{plan}"
    );
    assert!(
        !plan.contains("SCAN workspace_request_log") && !plan.contains("TEMP B-TREE FOR ORDER BY"),
        "{plan}"
    );
}

#[tokio::test]
async fn request_prune_drains_oldest_first_including_the_cutoff() {
    let mut db = request_log(200).await;
    for serial in 1..=4 {
        retain_batch(&mut db, serial).await;
        let answers: Vec<String> = sqlx::query_scalar(
            "SELECT answer FROM workspace_request_log WHERE caller='caller' ORDER BY created_at",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        let removed = (serial * 64).min(200);
        assert_eq!(answers.len(), (205 - removed) as usize);
        assert_eq!(
            answers,
            (removed + 1..=205)
                .map(|n| format!("answer{n}"))
                .collect::<Vec<_>>()
        );
        let retained: u32 = sqlx::query_scalar("SELECT count(*) FROM workspace_request_log WHERE caller='019a0000-0000-7000-8002-000000000001' AND created_at>?")
            .bind(CUTOFF).fetch_one(&mut db).await.unwrap();
        assert_eq!(retained, serial);
    }
}

#[tokio::test]
async fn request_prune_cost_is_bounded_across_expired_backlogs() {
    let mut work = Vec::new();
    for size in [100, 5000] {
        let mut db = request_log(size).await;
        let steps = Arc::new(AtomicUsize::new(0));
        let meter = steps.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                meter.fetch_add(1, Ordering::Relaxed);
                true
            });
        retain_batch(&mut db, 1).await;
        db.lock_handle().await.unwrap().remove_progress_handler();
        work.push(steps.load(Ordering::Relaxed));
    }
    eprintln!("retention VM steps {work:?}");
    assert!(work[0] > 0 && work[1] < work[0] * 2, "{work:?}");
}

#[test]
fn committed_workspace_live_topics_maps_board_inbox_and_non_board_ops_strictly() {
    use super::committed_workspace_live_topics;
    use central_link_protocol::LiveTopic::{Boards, Inbox};
    use workspace_model::{
        ActorIdentityId, ActorRef, Addressee, AreaId, ChangePosition, DeliverableId,
        DeliverableRole, Description, IssueTitle, ItemRef, LinkId, ListCursor, ListOrder,
        ListQuery, MemberRole, NotificationSetting, PageLimit, ProjectId, ProjectRole, ReadScope,
        ReferenceId, ReferenceSource, ReferenceTarget, RefusalReason, ResourceName, ThreadId,
        TrailText, WorkLogCategory, WorkspaceAnswer, WorkspaceId, WorkspaceOperation as Op,
        WorkspaceResult,
    };

    let area_id: AreaId = "019a0000-0000-7000-8003-000000000001".parse().unwrap();
    let project_id: ProjectId = "019a0000-0000-7000-8003-000000000002".parse().unwrap();
    let deliverable_id: DeliverableId = "019a0000-0000-7000-8003-000000000003".parse().unwrap();
    let thread_id: ThreadId = "019a0000-0000-7000-8003-000000000004".parse().unwrap();
    let workspace_id: WorkspaceId = "019a0000-0000-7000-8003-000000000005".parse().unwrap();
    let actor_id: ActorIdentityId = "019a0000-0000-7000-8003-000000000006".parse().unwrap();
    let reference_id: ReferenceId = "019a0000-0000-7000-8003-000000000007".parse().unwrap();
    let link_id: LinkId = "019a0000-0000-7000-8003-000000000008".parse().unwrap();
    let addressee = Addressee::Actor {
        actor_identity_id: actor_id.clone(),
    };
    let pos = ChangePosition::try_from(1).unwrap();
    let created = WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Thread(thread_id.clone()),
        position: pos,
    });
    let updated = WorkspaceResult::Done(WorkspaceAnswer::Updated {
        item: ItemRef::Thread(thread_id.clone()),
        position: pos,
    });
    let removed = WorkspaceResult::Done(WorkspaceAnswer::Removed {
        item: ItemRef::Thread(thread_id.clone()),
        position: pos,
    });
    let marked = WorkspaceResult::Done(WorkspaceAnswer::Marked {
        scope: ReadScope::Inbox,
        through: pos,
    });
    let unchanged = WorkspaceResult::Done(WorkspaceAnswer::Unchanged {
        item: ItemRef::Thread(thread_id.clone()),
    });
    let refused = WorkspaceResult::Refused(RefusalReason::WorkspaceNotAllowed);
    let not_found = WorkspaceResult::NotFound {
        workspace_id,
        item: ItemRef::Thread(thread_id.clone()),
    };

    let name = || ResourceName::try_from("name".to_owned()).unwrap();
    let desc = || Description::try_from("description".to_owned()).unwrap();
    let body = || workspace_model::PostText::try_from("hello".to_owned()).unwrap();
    let actor_ref = || ActorRef::Actor(actor_id.clone());

    let positive_cases = [
        (
            Op::CreateThread {
                area_id: area_id.clone(),
                title: name(),
                body: body(),
                addressees: vec![],
            },
            &created,
            vec![Boards],
        ),
        (
            Op::CreateThread {
                area_id: area_id.clone(),
                title: name(),
                body: body(),
                addressees: vec![addressee.clone()],
            },
            &created,
            vec![Boards, Inbox],
        ),
        (
            Op::ThreadPost {
                thread_id: thread_id.clone(),
                body: body(),
                addressees: vec![],
            },
            &created,
            vec![Boards],
        ),
        (
            Op::ThreadPost {
                thread_id: thread_id.clone(),
                body: body(),
                addressees: vec![addressee],
            },
            &created,
            vec![Boards, Inbox],
        ),
        (
            Op::ResolveThread {
                thread_id: thread_id.clone(),
                closing_post: None,
            },
            &updated,
            vec![Boards],
        ),
        (
            Op::JoinThread {
                thread_id: thread_id.clone(),
                role: MemberRole::Participant,
            },
            &updated,
            vec![Boards],
        ),
        (
            Op::AddThreadMember {
                thread_id: thread_id.clone(),
                actor: actor_id.clone(),
                role: MemberRole::Observer,
            },
            &updated,
            vec![Boards],
        ),
        (
            Op::LeaveThread {
                thread_id: thread_id.clone(),
            },
            &removed,
            vec![Boards],
        ),
        (
            Op::CreateProject {
                area_id: area_id.clone(),
                title: name(),
                description: desc(),
                lead: Some(actor_ref()),
            },
            &created,
            vec![Inbox],
        ),
        (
            Op::GrantProjectRole {
                project_id: project_id.clone(),
                role: ProjectRole::Lead,
                holder: actor_ref(),
            },
            &updated,
            vec![Inbox],
        ),
        (
            Op::ReleaseProjectRole {
                project_id: project_id.clone(),
                role: ProjectRole::Lead,
            },
            &removed,
            vec![Inbox],
        ),
        (
            Op::GrantDeliverableRole {
                deliverable_id: deliverable_id.clone(),
                role: DeliverableRole::Implementer,
                holder: actor_ref(),
            },
            &updated,
            vec![Inbox],
        ),
        (
            Op::ReleaseDeliverableRole {
                deliverable_id: deliverable_id.clone(),
                role: DeliverableRole::Implementer,
            },
            &removed,
            vec![Inbox],
        ),
        (
            Op::MarkRead {
                scope: ReadScope::Inbox,
                through: pos,
            },
            &marked,
            vec![Inbox],
        ),
    ];

    for (op, answer, expected) in &positive_cases {
        assert_eq!(
            committed_workspace_live_topics(op, answer, true).topics(),
            *expected,
            "op={op:?}"
        );
        // No-op rule plans (empty statements before request-log retention) never emit notices.
        assert!(
            committed_workspace_live_topics(op, answer, false).is_empty(),
            "no-op plan marked topic: op={op:?} answer={answer:?}"
        );
        // Unchanged, Refused, and NotFound answers never emit live notices.
        for non_mutating in [&unchanged, &refused, &not_found] {
            assert!(
                committed_workspace_live_topics(op, non_mutating, true).is_empty(),
                "op={op:?} answer={non_mutating:?}"
            );
        }
    }

    let silent_ops = [
        Op::SetNotifications {
            thread_id: thread_id.clone(),
            setting: NotificationSetting::Off,
        },
        Op::CreateArea {
            name: name(),
            description: desc(),
        },
        Op::CreateProject {
            area_id,
            title: name(),
            description: desc(),
            lead: None,
        },
        Op::CreateIssue {
            deliverable_id,
            title: IssueTitle::try_from("issue".to_owned()).unwrap(),
        },
        Op::WorkLogAdd {
            project_id: project_id.clone(),
            body: TrailText::try_from("trail".to_owned()).unwrap(),
            tags: vec![],
            category: WorkLogCategory::Log,
            supersedes: None,
            deliverable_id: None,
        },
        Op::AddReference {
            source: ReferenceSource::Thread(thread_id.clone()),
            target: ReferenceTarget::try_from(ItemRef::Project(project_id)).unwrap(),
            details: None,
        },
        Op::RemoveReference { reference_id },
        Op::AddLink {
            source: ReferenceSource::Thread(thread_id.clone()),
            url: "https://example.test".to_owned(),
            title: "Example".to_owned(),
            details: None,
        },
        Op::RemoveLink { link_id },
        Op::Show {
            item: ItemRef::Thread(thread_id),
        },
        Op::List {
            query: ListQuery::Areas {
                include_archived: false,
            },
            cursor: ListCursor::start(ListOrder::NewestFirst),
            limit: PageLimit::try_from(10).unwrap(),
        },
        Op::Inbox {
            after: None,
            limit: PageLimit::try_from(10).unwrap(),
            thread_id: None,
        },
    ];

    for op in &silent_ops {
        for answer in [&created, &updated, &removed, &marked, &unchanged] {
            assert!(
                committed_workspace_live_topics(op, answer, true).is_empty(),
                "silent op marked topic: op={op:?} answer={answer:?}"
            );
        }
    }
}
