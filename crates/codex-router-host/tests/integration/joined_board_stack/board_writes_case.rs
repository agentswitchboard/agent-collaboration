//! DEL-05 slice 1: the area, project, deliverable and issue writes, through the CLI's client on
//! `/mcp/workspace`, applied and refused by real Central under its own rules, and read back.
use collaboration_client::{
    central_tool_port::{ItemRef, RefusalReason, ReplyPayload, WorkspaceAnswer, WorkspaceResult},
    switchboard_workspace_ports::link_tool_result::{LinkToolOutput, LinkToolResult},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::stack_fixture::{AUTHOR, JoinedBoardStack, done, request};

const CASE: u8 = 0x27;

fn arguments<TArguments: DeserializeOwned>(value: Value) -> TArguments {
    serde_json::from_value(value).unwrap()
}

/// The first line of a tool's text, which names what Central answered.
fn first_line(output: &LinkToolOutput) -> &str {
    output.text.lines().next().unwrap_or_default()
}

/// The ID of the item Central created.
fn created(output: &LinkToolOutput) -> String {
    match done(output) {
        WorkspaceAnswer::Created { item, .. } => item.kind_and_id().1.to_owned(),
        other => panic!("Central did not create an item: {other:?}"),
    }
}

/// The refusal Central answered with.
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

#[tokio::test]
async fn area_project_deliverable_and_issue_writes_are_applied_by_real_central() {
    // Arrange
    let stack = JoinedBoardStack::start(CASE).await;
    let workspace = stack.workspace.to_string();
    let client = &stack.client;
    let first_page = json!({"order":"oldestFirst","position":null});

    // Act and assert: an area, renamed with a new description.
    let area_created = client
        .area_create(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "name":"Platform","description":"Platform engineering","requestId":request(CASE, 9)}),
        ))
        .await
        .unwrap();
    let area = created(&area_created);
    let area_updated = client
        .area_update(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "areaId":area,"name":"Platform tools","description":"Build and release tooling",
            "requestId":request(CASE, 10)}),
        ))
        .await
        .unwrap();
    assert_eq!(first_line(&area_updated), format!("Updated: area {area}"));
    let areas = client
        .area_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "includeArchived":false,"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    assert!(
        areas.text.contains(&format!(
            "Area: Platform tools\nState: open\nArea ID: {area}\nDescription: Build and release tooling"
        )),
        "{}",
        areas.text
    );

    // A project in it, retitled while its description stays as it was.
    let project_created = client
        .project_create(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "areaId":area,"title":"Signing","description":"Sign every release",
            "requestId":request(CASE, 11)}),
        ))
        .await
        .unwrap();
    let project = created(&project_created);
    let project_updated = client
        .project_update(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"title":"Signing and notarization"}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&project_updated),
        format!("Updated: project {project}")
    );
    let shown = client
        .project_show(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project}),
        ))
        .await
        .unwrap();
    assert!(
        shown
            .text
            .starts_with("Project: Signing and notarization\nStatus: backlog\n"),
        "{}",
        shown.text
    );
    assert!(
        shown.text.ends_with("Description: Sign every release"),
        "an omitted description stays as it is: {}",
        shown.text
    );

    // A deliverable and an issue in it, retitled.
    let deliverable_created = client
        .deliverable_create(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"title":"Signed builds","requestId":request(CASE, 12)}),
        ))
        .await
        .unwrap();
    let deliverable = created(&deliverable_created);
    assert_eq!(
        first_line(&deliverable_created),
        format!("Created: deliverable {deliverable}")
    );
    let issue_created = client
        .issue_create(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "deliverableId":deliverable,"title":"Notarize the tarball",
            "requestId":request(CASE, 13)}),
        ))
        .await
        .unwrap();
    let issue = created(&issue_created);
    assert_eq!(
        first_line(&issue_created),
        format!("Created: issue {issue}")
    );
    let issue_updated = client
        .issue_update(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "issueId":issue,"title":"Sign and notarize the tarball"}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&issue_updated),
        format!("Updated: issue {issue}")
    );

    // Central refuses to close the project while its issue is open, naming the blockers.
    let early_close = client
        .project_set_status(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"status":"closed","requestId":request(CASE, 14)}),
        ))
        .await
        .unwrap();
    assert!(!early_close.result.succeeded(), "{early_close:?}");
    let RefusalReason::ChildrenNotClosed { blockers } = refusal(&early_close) else {
        panic!("Central did not name the open children: {early_close:?}");
    };
    assert_eq!(
        blockers
            .iter()
            .map(|blocker| blocker.item.clone())
            .collect::<Vec<_>>(),
        vec![
            ItemRef::Deliverable(deliverable.parse().unwrap()),
            ItemRef::Issue(issue.parse().unwrap()),
        ]
    );

    // The issue closes, a second close changes nothing, and then the project closes.
    let issue_closed = client
        .issue_set_status(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "issueId":issue,"status":"closed","requestId":request(CASE, 15)}),
        ))
        .await
        .unwrap();
    assert_eq!(first_line(&issue_closed), format!("Updated: issue {issue}"));
    let issue_closed_again = client
        .issue_set_status(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "issueId":issue,"status":"closed"}),
        ))
        .await
        .unwrap();
    assert!(
        issue_closed_again.result.succeeded(),
        "{issue_closed_again:?}"
    );
    assert_eq!(
        issue_closed_again.text,
        format!("Unchanged: issue {issue} was already in that state")
    );
    let project_closed = client
        .project_set_status(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"status":"closed","requestId":request(CASE, 16)}),
        ))
        .await
        .unwrap();
    assert_eq!(
        first_line(&project_closed),
        format!("Updated: project {project}")
    );
    let closed_shown = client
        .project_show(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project}),
        ))
        .await
        .unwrap();
    assert!(
        closed_shown
            .text
            .starts_with("Project: Signing and notarization\nStatus: closed\n"),
        "{}",
        closed_shown.text
    );

    // A closed project takes no new deliverable.
    let refused_deliverable = client
        .deliverable_create(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "projectId":project,"title":"Too late","requestId":request(CASE, 17)}),
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            refusal(&refused_deliverable),
            RefusalReason::ParentClosed { .. }
        ),
        "{refused_deliverable:?}"
    );

    // Archiving the area hides it from the open list and keeps it on the archived one.
    let archived = client
        .area_archive(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "areaId":area,"requestId":request(CASE, 18)}),
        ))
        .await
        .unwrap();
    assert_eq!(first_line(&archived), format!("Updated: area {area}"));
    let open_areas = client
        .area_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "includeArchived":false,"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    assert!(
        !open_areas.text.contains(&area),
        "an archived area is not open: {}",
        open_areas.text
    );
    let every_area = client
        .area_list(arguments(
            json!({"callerSessionId":AUTHOR,"workspaceId":workspace,
            "includeArchived":true,"cursor":first_page,"limit":20}),
        ))
        .await
        .unwrap();
    assert!(
        every_area.text.contains(&format!(
            "Area: Platform tools\nState: archived\nArea ID: {area}"
        )),
        "{}",
        every_area.text
    );

    stack.close().await;
}
