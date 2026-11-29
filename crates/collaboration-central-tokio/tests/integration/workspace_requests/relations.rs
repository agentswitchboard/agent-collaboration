use super::*;
#[tokio::test]
async fn reference_link_backlog_and_work_log_rows_are_real_and_removals_refuse_absence() {
    let f = Fixture::new().await;
    let area = f.area(100).await;
    let project = f.project(101, area.clone()).await;
    let thread = f.thread(102, area.clone()).await;
    let post = created(
        f.call(
            103,
            m::WorkspaceOperation::ThreadPost {
                thread_id: thread.clone(),
                body: "100%_ exact".to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await,
    );
    let m::ItemRef::Post(post_id) = post.clone() else {
        panic!("post");
    };
    let entry = created(
        f.call(
            104,
            m::WorkspaceOperation::WorkLogAdd {
                project_id: project.clone(),
                body: "original log".to_owned().try_into().unwrap(),
                tags: vec!["tag".to_owned().try_into().unwrap()],
                category: m::WorkLogCategory::Log,
                supersedes: None,
                deliverable_id: None,
            },
        )
        .await,
    );
    let m::ItemRef::WorkLogEntry(entry_id) = entry.clone() else {
        panic!("entry");
    };
    let source = m::ReferenceSource::Post(post_id);
    let target = m::ReferenceTarget::try_from(m::ItemRef::Project(project)).unwrap();
    let reference = created(
        f.call(
            105,
            m::WorkspaceOperation::AddReference {
                source: source.clone(),
                target,
                details: None,
            },
        )
        .await,
    );
    let m::ItemRef::Reference(reference_id) = reference.clone() else {
        panic!("reference");
    };
    let link = created(
        f.call(
            106,
            m::WorkspaceOperation::AddLink {
                source: source.clone(),
                url: "https://example.test/item".to_owned(),
                title: "External".to_owned(),
                details: None,
            },
        )
        .await,
    );
    let m::ItemRef::Link(link_id) = link.clone() else {
        panic!("link");
    };
    for (request, query, expected) in [
        (
            107,
            m::ListQuery::ReferencesFrom { item: post.clone() },
            reference.clone(),
        ),
        (
            108,
            m::ListQuery::Links { item: post.clone() },
            link.clone(),
        ),
    ] {
        let result = f
            .call(
                request,
                m::WorkspaceOperation::List {
                    query,
                    cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                    limit: 10.try_into().unwrap(),
                },
            )
            .await;
        assert!(
            matches!(&result.result,m::WorkspaceResult::Done(m::WorkspaceAnswer::Page{items,..}) if items.len()==1 && items[0].item_ref()==expected),
            "{result:?}"
        );
    }
    let search = f
        .call(
            0,
            m::WorkspaceOperation::List {
                query: m::ListQuery::SearchPosts {
                    scope: m::PostScope::Thread {
                        thread_id: thread.clone(),
                    },
                    text: "%_".to_owned().try_into().unwrap(),
                },
                cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                limit: 1.try_into().unwrap(),
            },
        )
        .await;
    assert!(
        matches!(&search.result,m::WorkspaceResult::Done(m::WorkspaceAnswer::Page{items,..}) if items.len()==1 && items[0].item_ref()==post),
        "{search:?}"
    );
    let shown = f.call(0, m::WorkspaceOperation::Show { item: entry }).await;
    assert!(
        matches!(
            &shown.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Item {
                item: m::ItemView::WorkLogEntry(stored)
            }) if stored.body.as_str() == "original log"
                && stored.category == m::WorkLogCategory::Log
                && stored.standing == m::WorkLogStanding::Current {}
                && stored.entry_id == entry_id
        ),
        "an entry reads back as written: {shown:?}"
    );
    let backlog = created(
        f.call(
            110,
            m::WorkspaceOperation::AddBacklogItem {
                area_id: area,
                title: name("Backlog"),
                description: "Description".to_owned().try_into().unwrap(),
            },
        )
        .await,
    );
    let m::ItemRef::BacklogItem(item_id) = backlog.clone() else {
        panic!("backlog");
    };
    for (request, operation, item) in [
        (
            111,
            m::WorkspaceOperation::RemoveReference { reference_id },
            reference,
        ),
        (113, m::WorkspaceOperation::RemoveLink { link_id }, link),
        (
            115,
            m::WorkspaceOperation::RemoveBacklogItem { item_id },
            backlog,
        ),
    ] {
        let removed = f.call(request, operation.clone()).await;
        assert!(
            matches!(&removed.result,m::WorkspaceResult::Done(m::WorkspaceAnswer::Removed{item:found,..}) if found==&item),
            "{removed:?}"
        );
        assert_eq!(
            removed,
            f.call(request, operation.clone()).await,
            "same-id remove replays success"
        );
        let absent = f.call(request + 1, operation.clone()).await;
        assert_eq!(
            absent.result,
            m::WorkspaceResult::NotFound {
                workspace_id: f.workspace.clone(),
                item
            }
        );
        assert_eq!(
            absent,
            f.call(request + 1, operation).await,
            "new-id missing removal caches refusal"
        );
    }
    // Each removal leaves its own change; removals are not inbox items.
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let removals = runtime
        .runtime().inspect_workspace(
            &f.workspace,
            Statement {
                sql: "SELECT item_kind FROM workspace_changes WHERE change_kind='removed' ORDER BY position",
                args: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(
        removals.rows,
        vec![
            vec![text("reference")],
            vec![text("link")],
            vec![text("backlogItem")]
        ]
    );
    f.host.close().await;
}
