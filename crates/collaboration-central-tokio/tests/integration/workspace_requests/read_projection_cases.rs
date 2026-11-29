use super::*;
#[tokio::test]
async fn list_deliverables_computes_empty_on_hold_and_closed_and_pages_by_position() {
    let f = Fixture::new().await;
    let area = f.area(850).await;
    let project = f.project(851, area).await;
    let empty = f.deliverable(852, project.clone()).await;
    let on_hold = f.deliverable(853, project.clone()).await;
    let closed = f.deliverable(854, project.clone()).await;
    for (request, deliverable, status) in [
        (855, on_hold.clone(), m::WorkStatus::OnHold),
        (857, closed.clone(), m::WorkStatus::Closed),
    ] {
        let m::ItemRef::Issue(issue) = created(
            f.call(
                request,
                m::WorkspaceOperation::CreateIssue {
                    deliverable_id: deliverable,
                    title: "Issue".to_owned().try_into().unwrap(),
                },
            )
            .await,
        ) else {
            panic!("issue");
        };
        f.call(
            request + 1,
            m::WorkspaceOperation::SetIssueStatus {
                issue_id: issue,
                status,
            },
        )
        .await;
    }
    let first = f
        .call(
            0,
            m::WorkspaceOperation::List {
                query: m::ListQuery::Deliverables {
                    project_id: project.clone(),
                },
                cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                limit: 2.try_into().unwrap(),
            },
        )
        .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page {
        items,
        next_cursor: Some(cursor),
    }) = first.result
    else {
        panic!("first page");
    };
    assert!(
        matches!(&items[..],[m::ItemView::Deliverable{view:first,..},m::ItemView::Deliverable{view:second,..}] if first.deliverable.deliverable_id==empty && first.status==m::DeliverableStatus::Open&&second.deliverable.deliverable_id==on_hold&&second.status==m::DeliverableStatus::Open)
    );
    let second = f
        .call(
            0,
            m::WorkspaceOperation::List {
                query: m::ListQuery::Deliverables {
                    project_id: project.clone(),
                },
                cursor,
                limit: 2.try_into().unwrap(),
            },
        )
        .await;
    assert!(
        matches!(second.result,m::WorkspaceResult::Done(m::WorkspaceAnswer::Page{items,next_cursor:None}) if matches!(&items[..],[m::ItemView::Deliverable{view,..}] if view.deliverable.deliverable_id==closed&&view.status==m::DeliverableStatus::Closed))
    );
    let refused = f
        .call(
            859,
            m::WorkspaceOperation::SetProjectStatus {
                project_id: project,
                status: m::WorkStatus::Closed,
            },
        )
        .await;
    assert!(
        matches!(refused.result,m::WorkspaceResult::Refused(m::RefusalReason::ChildrenNotClosed{blockers}) if blockers.iter().any(|row|row.item==m::ItemRef::Deliverable(empty.clone())))
    );
    f.host.close().await;
}
#[tokio::test]
async fn work_log_supersede_is_stored_atomically_and_reads_back_after_reopen() {
    let mut f = Fixture::new().await;
    let area = f.area(870).await;
    let project = f.project(871, area).await;
    let add_as =
        |request: u32, category: m::WorkLogCategory, supersedes: Option<m::WorkLogEntryId>| {
            m::WorkspaceOperation::WorkLogAdd {
                project_id: project.clone(),
                body: format!("Entry {request}").try_into().unwrap(),
                tags: vec![],
                category,
                supersedes,
                deliverable_id: None,
            }
        };
    let add = |request: u32, supersedes: Option<m::WorkLogEntryId>| {
        add_as(request, m::WorkLogCategory::DecisionAgent, supersedes)
    };
    let mut entries = vec![];
    for request in [872, 873] {
        entries.push(created(f.call(request, add(request, None)).await));
    }
    let m::ItemRef::WorkLogEntry(first) = entries[0].clone() else {
        panic!("entry");
    };
    entries.push(created(f.call(874, add(874, Some(first.clone()))).await));
    let m::ItemRef::WorkLogEntry(third) = entries[2].clone() else {
        panic!("entry");
    };
    let again = f.call(875, add(875, Some(first.clone()))).await;
    assert_eq!(
        again.result,
        m::WorkspaceResult::Refused(m::RefusalReason::WorkLogEntryAlreadySuperseded {
            entry_id: first.clone()
        }),
        "an entry is superseded once"
    );
    let owner = f
        .call(876, add_as(876, m::WorkLogCategory::DecisionOwner, None))
        .await;
    assert_eq!(
        owner.result,
        m::WorkspaceResult::Refused(m::RefusalReason::OwnerDecisionNeedsPerson),
        "an agent session cannot record an owner decision"
    );
    f.reopen().await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let stored = runtime
        .runtime()
        .inspect_workspace(
            &f.workspace,
            Statement {
                sql: "SELECT status,superseded_by_entry_id,category FROM workspace_work_log_entries WHERE entry_id=?",
                args: vec![text(&first)],
            },
        )
        .await
        .unwrap();
    assert_eq!(
        stored.rows[0],
        vec![
            SqlValue::Text("superseded".to_owned()),
            SqlValue::Text(third.to_string()),
            SqlValue::Text("decisionAgent".to_owned()),
        ]
    );
    let listed = f
        .call(
            0,
            m::WorkspaceOperation::List {
                query: m::ListQuery::WorkLog {
                    project_id: project.clone(),
                    tags: vec![],
                },
                cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                limit: 10.try_into().unwrap(),
            },
        )
        .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, .. }) = listed.result else {
        panic!("list");
    };
    assert_eq!(
        items.iter().map(m::ItemView::item_ref).collect::<Vec<_>>(),
        entries,
        "the refused writes added nothing"
    );
    let standing = |item: &m::ItemView| match item {
        m::ItemView::WorkLogEntry(entry) => entry.standing.clone(),
        other => panic!("not an entry: {other:?}"),
    };
    assert_eq!(
        standing(&items[0]),
        m::WorkLogStanding::Superseded { by: third }
    );
    assert_eq!(standing(&items[1]), m::WorkLogStanding::Current {});
    assert_eq!(standing(&items[2]), m::WorkLogStanding::Current {});
    f.host.close().await;
}
