//! DEL-05 slice 2: the role, dependency, backlog and reference writes, through the CLI's client
//! on `/mcp/workspace`, applied and refused by real Central under its own rules, and verified in
//! Central's own store.
use collaboration_client::{
    central_tool_port::{
        ItemRef, ItemView, ListCursor, ListQuery, RefusalReason, ReplyPayload, WorkspaceAnswer,
        WorkspaceOperation, WorkspaceResult,
    },
    switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::Row as _;
use workspace_model::{ListOrder, PageLimit};

use super::stack_fixture::{AUTHOR, JoinedBoardStack, NEIGHBOUR, done, request};

const CASE: u8 = 0x28;

fn arguments<TArguments: DeserializeOwned>(value: Value) -> TArguments {
    serde_json::from_value(value).unwrap()
}

fn first_line(output: &LinkToolOutput) -> &str {
    output.text.lines().next().unwrap_or_default()
}

fn created(output: &LinkToolOutput) -> String {
    match done(output) {
        WorkspaceAnswer::Created { item, .. } => item.kind_and_id().1.to_owned(),
        other => panic!("Central did not create an item: {other:?}"),
    }
}

fn refusal(output: &LinkToolOutput) -> &RefusalReason {
    let LinkToolResult::Answered {
        reply: ReplyPayload::Workspace(reply),
    } = &output.result
    else {
        panic!("Central did not answer: {output:?}");
    };
    let WorkspaceResult::Refused(reason) = &reply.result else {
        panic!("Central did not refuse: {output:?}");
    };
    reason
}

fn assert_not_found(output: &LinkToolOutput, expected: ItemRef) {
    assert!(!output.result.succeeded(), "{output:?}");
    let LinkToolResult::Answered {
        reply: ReplyPayload::Workspace(reply),
    } = &output.result
    else {
        panic!("Central did not answer: {output:?}");
    };
    assert!(
        matches!(&reply.result, WorkspaceResult::NotFound { item, .. } if *item == expected),
        "expected WorkspaceResult::NotFound for {expected:?}, got {output:?}"
    );
}

#[tokio::test]
async fn role_dependency_backlog_and_reference_writes_are_applied_by_real_central() {
    // Arrange
    let stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let client = &stack.client;

    // Seed an area, two projects, and deliverables A, B, C in project 1 plus D in project 2.
    let area = created(
        &client
            .area_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "name":"Relations","description":"Role, dependency, backlog and reference tests",
                "requestId":request(CASE, 9)}),
            ))
            .await
            .unwrap(),
    );
    let project_one = created(
        &client
            .project_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "areaId":area,"title":"Core Engine","description":"Primary project",
                "requestId":request(CASE, 10)}),
            ))
            .await
            .unwrap(),
    );
    let project_two = created(
        &client
            .project_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "areaId":area,"title":"Sidecar","description":"Secondary project",
                "requestId":request(CASE, 11)}),
            ))
            .await
            .unwrap(),
    );
    let del_a = created(
        &client
            .deliverable_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "projectId":project_one,"title":"DEL-A","requestId":request(CASE, 12)}),
            ))
            .await
            .unwrap(),
    );
    let del_b = created(
        &client
            .deliverable_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "projectId":project_one,"title":"DEL-B","requestId":request(CASE, 13)}),
            ))
            .await
            .unwrap(),
    );
    let del_c = created(
        &client
            .deliverable_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "projectId":project_one,"title":"DEL-C","requestId":request(CASE, 14)}),
            ))
            .await
            .unwrap(),
    );
    let del_other_project = created(
        &client
            .deliverable_create(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "projectId":project_two,"title":"DEL-OTHER","requestId":request(CASE, 15)}),
            ))
            .await
            .unwrap(),
    );

    // 1. Role tools: advisor grant/repeat/release/repeat, LeadRequired, deliverable grant/release,
    //    lead transfer to NEIGHBOUR, and NotLead refusal when AUTHOR loses lead.
    let advisor_granted = client
        .role_project_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"advisor","holder":{"kind":"me"},
            "requestId":request(CASE, 16)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&advisor_granted),
        format!("Updated: project {project_one}")
    );
    let advisor_repeat = client
        .role_project_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"advisor","holder":{"kind":"me"},
            "requestId":request(CASE, 17)}),
        ))
        .await
        .unwrap();
    assert!(advisor_repeat.result.succeeded(), "{advisor_repeat:?}");
    assert_eq!(
        advisor_repeat.text,
        format!("Unchanged: project {project_one} was already in that state")
    );

    let release_lead_refused = client
        .role_project_release(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"lead","requestId":request(CASE, 18)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&release_lead_refused),
            RefusalReason::LeadRequired { .. }
        ),
        "{release_lead_refused:?}"
    );

    let advisor_released = client
        .role_project_release(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"advisor","requestId":request(CASE, 19)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&advisor_released),
        format!("Updated: project {project_one}")
    );
    let advisor_released_again = client
        .role_project_release(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"advisor","requestId":request(CASE, 20)}),
        ))
        .await
        .unwrap();
    assert!(
        advisor_released_again.result.succeeded(),
        "{advisor_released_again:?}"
    );
    assert_eq!(
        advisor_released_again.text,
        format!("Unchanged: project {project_one} was already in that state")
    );

    let del_granted = client
        .role_deliverable_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":del_a,"role":"implementer","holder":{"kind":"me"},
            "requestId":request(CASE, 21)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&del_granted),
        format!("Updated: deliverable {del_a}")
    );
    let del_grant_repeat = client
        .role_deliverable_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":del_a,"role":"implementer","holder":{"kind":"me"},
            "requestId":request(CASE, 22)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        del_grant_repeat.text,
        format!("Unchanged: deliverable {del_a} was already in that state")
    );
    let del_released = client
        .role_deliverable_release(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":del_a,"role":"implementer","requestId":request(CASE, 23)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&del_released),
        format!("Updated: deliverable {del_a}")
    );
    let del_release_repeat = client
        .role_deliverable_release(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":del_a,"role":"implementer","requestId":request(CASE, 24)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        del_release_repeat.text,
        format!("Unchanged: deliverable {del_a} was already in that state")
    );

    // Lead transfer: NEIGHBOUR takes lead, then AUTHOR is refused with NotLead on advisor & deliverable roles.
    let lead_taken = client
        .role_project_grant(arguments(
            json!({"callerSessionId":NEIGHBOUR,"workspaceId":workspace,
            "projectId":project_one,"role":"lead","holder":{"kind":"me"},
            "requestId":request(CASE, 25)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&lead_taken),
        format!("Updated: project {project_one}")
    );
    let non_lead_advisor = client
        .role_project_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project_one,"role":"advisor","holder":{"kind":"me"},
            "requestId":request(CASE, 26)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(refusal(&non_lead_advisor), RefusalReason::NotLead { .. }),
        "{non_lead_advisor:?}"
    );
    let non_lead_deliverable = client
        .role_deliverable_grant(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":del_a,"role":"verifier","holder":{"kind":"me"},
            "requestId":request(CASE, 27)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&non_lead_deliverable),
            RefusalReason::NotLead { .. }
        ),
        "{non_lead_deliverable:?}"
    );

    // 2. Dependency tools: A->B, B->C, WouldCycle C->A, DuplicateDependency A->B, CrossProject,
    //    remove by real Central dependency_id, repeat DependencyNotFound.
    let dep_ab = client
        .dependency_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "blocking":del_a,"blocked":del_b,"requestId":request(CASE, 28)}),
        ))
        .await
        .unwrap();
    assert_eq!(first_line(&dep_ab), format!("Updated: deliverable {del_b}"));
    let dep_bc = client
        .dependency_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "blocking":del_b,"blocked":del_c,"requestId":request(CASE, 29)}),
        ))
        .await
        .unwrap();
    assert_eq!(first_line(&dep_bc), format!("Updated: deliverable {del_c}"));

    let cycle_refused = client
        .dependency_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "blocking":del_c,"blocked":del_a,"requestId":request(CASE, 30)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(refusal(&cycle_refused), RefusalReason::WouldCycle { .. }),
        "{cycle_refused:?}"
    );
    let dup_refused = client
        .dependency_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "blocking":del_a,"blocked":del_b,"requestId":request(CASE, 31)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&dup_refused),
            RefusalReason::DuplicateDependency { .. }
        ),
        "{dup_refused:?}"
    );
    let cross_project_refused = client
        .dependency_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "blocking":del_a,"blocked":del_other_project,"requestId":request(CASE, 32)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&cross_project_refused),
            RefusalReason::CrossProject { .. }
        ),
        "{cross_project_refused:?}"
    );

    let dep_rows = stack
        .read_workspace_rows(
            "SELECT dependency_id, blocking_deliverable_id, blocked_deliverable_id FROM workspace_deliverable_dependencies",
        )
        .await;
    let dep_ab_id = dep_rows
        .iter()
        .find(|row| row.get::<String, _>(1) == del_a && row.get::<String, _>(2) == del_b)
        .map(|row| row.get::<String, _>(0))
        .expect("A->B dependency stored in Central");
    let dep_removed = client
        .dependency_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "dependencyId":dep_ab_id,"requestId":request(CASE, 33)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&dep_removed),
        format!("Updated: deliverable {del_b}")
    );
    let dep_remove_again = client
        .dependency_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "dependencyId":dep_ab_id,"requestId":request(CASE, 34)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&dep_remove_again),
            RefusalReason::DependencyNotFound { .. }
        ),
        "{dep_remove_again:?}"
    );

    // 3. Backlog tools: add two items, update first, close first with closing reference link,
    //    verify closing reference in Central, verify BacklogItemClosed on update, remove second.
    let backlog_one = created(
        &client
            .backlog_add(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "areaId":area,"title":"Audit log","description":"Add structured audit entries",
                "requestId":request(CASE, 35)}),
            ))
            .await
            .unwrap(),
    );
    let backlog_two = created(
        &client
            .backlog_add(arguments(
                json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
                "areaId":area,"title":"Discard me","description":"Temporary idea",
                "requestId":request(CASE, 36)}),
            ))
            .await
            .unwrap(),
    );
    let backlog_updated = client
        .backlog_update(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "itemId":backlog_one,"title":"Audit log v2",
            "description":"Structured audit entries with actor correlation",
            "requestId":request(CASE, 37)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&backlog_updated),
        format!("Updated: backlogItem {backlog_one}")
    );
    let backlog_closed = client
        .backlog_close(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "itemId":backlog_one,"note":"Tracked by Core Engine",
            "link":{"kind":"project","id":project_one},
            "requestId":request(CASE, 38)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&backlog_closed),
        format!("Updated: backlogItem {backlog_one}")
    );
    let WorkspaceAnswer::Page {
        items: closing_refs,
        ..
    } = stack
        .read_in_workspace(WorkspaceOperation::List {
            query: ListQuery::ReferencesFrom {
                item: ItemRef::BacklogItem(backlog_one.parse().unwrap()),
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: PageLimit::try_from(20).unwrap(),
        })
        .await
    else {
        panic!("ReferencesFrom did not return a page");
    };
    assert!(
        closing_refs.iter().any(|item| matches!(
            item,
            ItemView::Reference(reference)
                if reference.target.as_item_ref()
                    == &ItemRef::Project(project_one.parse().unwrap())
        )),
        "backlog_close with link must create a closing reference in Central: {closing_refs:?}"
    );

    let closed_update_refused = client
        .backlog_update(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "itemId":backlog_one,"title":"Too late","description":"Cannot update closed",
            "requestId":request(CASE, 39)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&closed_update_refused),
            RefusalReason::BacklogItemClosed { .. }
        ),
        "{closed_update_refused:?}"
    );

    let backlog_removed = client
        .backlog_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "itemId":backlog_two,"requestId":request(CASE, 40)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&backlog_removed),
        format!("Removed: backlogItem {backlog_two}")
    );

    // 4. Reference & external link tools: add with details JSON, verify stored, remove, repeat NotFound.
    let ref_created = client
        .reference_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "source":{"kind":"deliverable","id":del_a},
            "target":{"kind":"project","id":project_two},
            "details":{"relation":"informs"},
            "requestId":request(CASE, 41)}),
        ))
        .await
        .unwrap();
    let ref_id = created(&ref_created);
    assert_eq!(
        first_line(&ref_created),
        format!("Created: reference {ref_id}")
    );
    let WorkspaceAnswer::Page {
        items: del_refs, ..
    } = stack
        .read_in_workspace(WorkspaceOperation::List {
            query: ListQuery::ReferencesFrom {
                item: ItemRef::Deliverable(del_a.parse().unwrap()),
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: PageLimit::try_from(20).unwrap(),
        })
        .await
    else {
        panic!("ReferencesFrom did not return a page");
    };
    assert!(
        del_refs.iter().any(|item| matches!(
            item,
            ItemView::Reference(reference)
                if reference.reference_id.as_str() == ref_id
                    && reference.details == Some(json!({"relation":"informs"}))
        )),
        "reference details must persist in Central: {del_refs:?}"
    );
    let ref_removed = client
        .reference_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "referenceId":ref_id,"requestId":request(CASE, 42)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&ref_removed),
        format!("Removed: reference {ref_id}")
    );
    let ref_remove_again = client
        .reference_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "referenceId":ref_id,"requestId":request(CASE, 43)}),
        ))
        .await
        .unwrap();
    assert_not_found(
        &ref_remove_again,
        ItemRef::Reference(ref_id.parse().unwrap()),
    );

    let link_created = client
        .reference_link_add(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "source":{"kind":"deliverable","id":del_a},
            "url":"https://example.invalid/design-doc",
            "title":"Design Doc",
            "details":{"section":"2.1"},
            "requestId":request(CASE, 44)}),
        ))
        .await
        .unwrap();
    let link_id = created(&link_created);
    assert_eq!(
        first_line(&link_created),
        format!("Created: link {link_id}")
    );
    let WorkspaceAnswer::Page {
        items: del_links, ..
    } = stack
        .read_in_workspace(WorkspaceOperation::List {
            query: ListQuery::Links {
                item: ItemRef::Deliverable(del_a.parse().unwrap()),
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: PageLimit::try_from(20).unwrap(),
        })
        .await
    else {
        panic!("Links did not return a page");
    };
    assert!(
        del_links.iter().any(|item| matches!(
            item,
            ItemView::Link(link)
                if link.link_id.as_str() == link_id
                    && link.url == "https://example.invalid/design-doc"
                    && link.title == "Design Doc"
                    && link.details == Some(json!({"section":"2.1"}))
        )),
        "link and details must persist in Central: {del_links:?}"
    );
    let link_removed = client
        .reference_link_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "linkId":link_id,"requestId":request(CASE, 45)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&link_removed),
        format!("Removed: link {link_id}")
    );
    let link_remove_again = client
        .reference_link_remove(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "linkId":link_id,"requestId":request(CASE, 46)}),
        ))
        .await
        .unwrap();
    assert_not_found(&link_remove_again, ItemRef::Link(link_id.parse().unwrap()));

    stack.close().await;
}
