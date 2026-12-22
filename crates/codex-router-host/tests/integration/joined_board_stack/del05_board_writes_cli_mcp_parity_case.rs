//! DEL-05 V5.1. Each sibling goes through a different client on the same workspace.
use collaboration_client::{
    central_tool_port::{
        AreaState, ItemRef, ItemView, RefusalReason, RemovedField, WorkspaceAnswer, WorkspaceResult,
    },
    switchboard_workspace_ports::link_tool_result::LinkToolOutput,
};
use serde_json::{Value, json};
use sqlx::Row as _;

use super::cli_parity_support::{
    assert_mirrored_write_parity, assert_read_parity, assert_refusal_parity, decode,
    mcp_workspace_call, run_board_cli, workspace_result,
};
use super::stack_fixture::{AUTHOR, JoinedBoardStack, request};

const CASE: u8 = 0x2c;

pub(super) struct Writes<'a> {
    pub(super) stack: &'a JoinedBoardStack,
    pub(super) case: u8,
    pub(super) caller: &'a str,
}

impl Writes<'_> {
    pub(super) async fn mirrored(
        &self,
        index: u8,
        args: &[&str],
        tool: &str,
        mut params: Value,
        expected: (&str, &str),
    ) -> [String; 2] {
        let id = request(self.case, index);
        let cli = run_board_cli(
            self.stack,
            self.caller,
            &[args, &["--request-id", id.as_str()]].concat(),
            0,
        )
        .await;
        let fields = params.as_object_mut().unwrap();
        fields.insert("requestId".into(), json!(request(self.case, index + 1)));
        let mcp = mcp_workspace_call(self.stack, self.caller, tool, params, false).await;
        assert_mirrored_write_parity(self.stack, [cli, mcp], expected).await
    }

    pub(super) async fn refused(
        &self,
        index: u8,
        args: &[&str],
        tool: &str,
        mut params: Value,
    ) -> WorkspaceResult {
        let id = request(self.case, index);
        let fields = params.as_object_mut().unwrap();
        fields.insert("requestId".into(), json!(request(self.case, index + 1)));
        let mcp = mcp_workspace_call(self.stack, self.caller, tool, params, true).await;
        assert_refusal_parity(
            self.stack,
            self.caller,
            &[args, &["--request-id", id.as_str()]].concat(),
            &mcp,
        )
        .await;
        workspace_result(mcp)
    }
}

// Read the projected columns together so a partial update cannot pass on matching counts.
pub(super) async fn rows(stack: &JoinedBoardStack, sql: &'static str) -> Vec<Value> {
    stack
        .read_workspace_rows(sql)
        .await
        .into_iter()
        .map(|row| serde_json::from_str(row.get::<&str, _>(0)).unwrap())
        .collect()
}

pub(super) async fn seeded_area(stack: &JoinedBoardStack) -> String {
    let areas = stack
        .read_workspace_rows("SELECT area_id FROM workspace_areas WHERE name='Releases'")
        .await;
    let [area] = areas.as_slice() else {
        panic!("expected the seeded Releases area")
    };
    area.get(0)
}

const PROJECTS: &str = "SELECT json_array(project_id,area_id,title,description,status) FROM workspace_projects ORDER BY created_position";
const DELIVERABLES: &str = "SELECT json_array(deliverable_id,project_id,title) FROM workspace_deliverables ORDER BY created_position";
const ISSUES: &str = "SELECT json_array(issue_id,deliverable_id,title,status) FROM workspace_issues ORDER BY created_position";
const AREAS: &str = "SELECT json_array(area_id,name,description,state) FROM workspace_areas ORDER BY created_position";

async fn check_archived_lists(stack: &JoinedBoardStack, archived: &[String; 2]) {
    let seed = seeded_area(stack).await;
    for include in [false, true] {
        let mut args = vec!["area", "list", "--order", "oldest-first", "--limit", "20"];
        if include {
            args.push("--include-archived");
        }
        let params = json!({"cursor":{"order":"oldestFirst"},"limit":20,"includeArchived":include});
        let mcp = mcp_workspace_call(stack, AUTHOR, "area_list", params, false).await;
        assert_read_parity(stack, AUTHOR, &args, &mcp).await;
        let output = decode(mcp);
        let WorkspaceAnswer::Page {
            items,
            next_cursor: None,
        } = super::stack_fixture::done(&output)
        else {
            panic!("{output:?}")
        };
        let actual = items
            .iter()
            .map(|item| {
                let ItemView::Area(area) = item else {
                    panic!("{item:?}")
                };
                (area.area_id.as_str(), area.state)
            })
            .collect::<Vec<_>>();
        let mut expected = vec![(seed.as_str(), AreaState::Open)];
        for (id, name) in archived.iter().zip(["Tools A", "Tools B"]) {
            if include {
                expected.push((id.as_str(), AreaState::Archived));
                let entry = format!("Area: {name}\nState: archived\nArea ID: {id}");
                assert!(output.text.contains(&entry), "{}", output.text);
            } else {
                assert!(!output.text.contains(id), "{}", output.text);
            }
        }
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn del05_board_writes_compiled_cli_and_mcp_parity_against_real_central() {
    let stack = JoinedBoardStack::start(CASE).await;
    let writes = Writes {
        stack: &stack,
        case: CASE,
        caller: AUTHOR,
    };

    let removed = mcp_workspace_call(
        &stack,
        AUTHOR,
        "area_list",
        json!({"protocolVersion":1,"cursor":{"order":"oldestFirst"},"limit":20}),
        true,
    )
    .await;
    assert_refusal_parity(
        &stack,
        AUTHOR,
        &["area", "list", "--protocol-version", "1", "--limit", "20"],
        &removed,
    )
    .await;
    assert_eq!(
        decode(removed),
        LinkToolOutput::removed_input(RemovedField::ProtocolVersion)
    );

    let areas = writes
        .mirrored(
            10,
            &[
                "area",
                "create",
                "--name",
                "Platform A",
                "--description",
                "Engineering",
            ],
            "area_create",
            json!({"name":"Platform B","description":"Engineering"}),
            ("created", "area"),
        )
        .await;
    assert_eq!(
        &rows(&stack, AREAS).await[1..],
        [
            json!([areas[0], "Platform A", "Engineering", "open"]),
            json!([areas[1], "Platform B", "Engineering", "open"])
        ]
    );
    let updated = writes
        .mirrored(
            12,
            &[
                "area",
                "update",
                &areas[0],
                "--name",
                "Tools A",
                "--description",
                "Build",
            ],
            "area_update",
            json!({"areaId":areas[1],"name":"Tools B","description":"Build"}),
            ("updated", "area"),
        )
        .await;
    assert_eq!(updated, areas);
    assert_eq!(
        &rows(&stack, AREAS).await[1..],
        [
            json!([areas[0], "Tools A", "Build", "open"]),
            json!([areas[1], "Tools B", "Build", "open"])
        ]
    );

    let projects = writes
        .mirrored(
            14,
            &[
                "project",
                "create",
                "--area-id",
                &areas[0],
                "--title",
                "Signing",
                "--description",
                "Release",
            ],
            "project_create",
            json!({"areaId":areas[1],"title":"Signing","description":"Release"}),
            ("created", "project"),
        )
        .await;
    let project_rows = |title: &str, status: &str| {
        [0, 1].map(|i| json!([projects[i], areas[i], title, "Release", status]))
    };
    assert_eq!(
        &rows(&stack, PROJECTS).await[1..],
        project_rows("Signing", "backlog")
    );
    let updated = writes
        .mirrored(
            16,
            &["project", "update", &projects[0], "--title", "Distribution"],
            "project_update",
            json!({"projectId":projects[1],"title":"Distribution"}),
            ("updated", "project"),
        )
        .await;
    assert_eq!(updated, projects);
    assert_eq!(
        &rows(&stack, PROJECTS).await[1..],
        project_rows("Distribution", "backlog")
    );

    let deliveries = writes
        .mirrored(
            18,
            &[
                "deliverable",
                "create",
                "--project-id",
                &projects[0],
                "--title",
                "Builds",
            ],
            "deliverable_create",
            json!({"projectId":projects[1],"title":"Builds"}),
            ("created", "deliverable"),
        )
        .await;
    let expected = [0, 1].map(|i| json!([deliveries[i], projects[i], "Builds"]));
    assert_eq!(rows(&stack, DELIVERABLES).await, expected);

    let issues = writes
        .mirrored(
            20,
            &[
                "issue",
                "create",
                "--deliverable-id",
                &deliveries[0],
                "--title",
                "Sign",
            ],
            "issue_create",
            json!({"deliverableId":deliveries[1],"title":"Sign"}),
            ("created", "issue"),
        )
        .await;
    let issue_rows = |title: &str, status: &str| {
        [0, 1].map(|i| json!([issues[i], deliveries[i], title, status]))
    };
    assert_eq!(rows(&stack, ISSUES).await, issue_rows("Sign", "backlog"));
    let updated = writes
        .mirrored(
            22,
            &["issue", "update", &issues[0], "--title", "Notarize"],
            "issue_update",
            json!({"issueId":issues[1],"title":"Notarize"}),
            ("updated", "issue"),
        )
        .await;
    assert_eq!(updated, issues);
    assert_eq!(
        rows(&stack, ISSUES).await,
        issue_rows("Notarize", "backlog")
    );

    let early = writes
        .refused(
            24,
            &["project", "set-status", &projects[0], "--status", "closed"],
            "project_set_status",
            json!({"projectId":projects[0],"status":"closed"}),
        )
        .await;
    let WorkspaceResult::Refused(RefusalReason::ChildrenNotClosed { blockers }) = early else {
        panic!("{early:?}")
    };
    assert_eq!(
        blockers.into_iter().map(|b| b.item).collect::<Vec<_>>(),
        [
            ItemRef::Deliverable(deliveries[0].parse().unwrap()),
            ItemRef::Issue(issues[0].parse().unwrap())
        ]
    );
    assert_eq!(
        &rows(&stack, PROJECTS).await[1..],
        project_rows("Distribution", "backlog")
    );

    for (index, verb) in [(26, "updated"), (28, "unchanged")] {
        let closed = writes
            .mirrored(
                index,
                &["issue", "set-status", &issues[0], "--status", "closed"],
                "issue_set_status",
                json!({"issueId":issues[1],"status":"closed"}),
                (verb, "issue"),
            )
            .await;
        assert_eq!(closed, issues);
        assert_eq!(rows(&stack, ISSUES).await, issue_rows("Notarize", "closed"));
    }
    let closed = writes
        .mirrored(
            30,
            &["project", "set-status", &projects[0], "--status", "closed"],
            "project_set_status",
            json!({"projectId":projects[1],"status":"closed"}),
            ("updated", "project"),
        )
        .await;
    assert_eq!(closed, projects);
    assert_eq!(
        &rows(&stack, PROJECTS).await[1..],
        project_rows("Distribution", "closed")
    );
    let late = writes
        .refused(
            32,
            &[
                "deliverable",
                "create",
                "--project-id",
                &projects[0],
                "--title",
                "Late",
            ],
            "deliverable_create",
            json!({"projectId":projects[0],"title":"Late"}),
        )
        .await;
    assert!(
        matches!(late,WorkspaceResult::Refused(RefusalReason::ParentClosed{parent}) if parent.item == ItemRef::Project(projects[0].parse().unwrap()))
    );
    assert_eq!(rows(&stack, DELIVERABLES).await, expected);

    // Each fresh archive request records an update, even for an archived area.
    for index in [34, 36] {
        let archived = writes
            .mirrored(
                index,
                &["area", "archive", &areas[0]],
                "area_archive",
                json!({"areaId":areas[1]}),
                ("updated", "area"),
            )
            .await;
        assert_eq!(archived, areas);
        assert_eq!(
            &rows(&stack, AREAS).await[1..],
            [
                json!([areas[0], "Tools A", "Build", "archived"]),
                json!([areas[1], "Tools B", "Build", "archived"])
            ]
        );
    }
    check_archived_lists(&stack, &areas).await;
    stack.close().await;
}
