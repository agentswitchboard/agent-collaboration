//! DEL-05 V5.2. The same role transitions and dependency edges on two projects.
use super::del05_board_writes_cli_mcp_parity_case::{Writes, rows, seeded_area};
use super::stack_fixture::{AUTHOR, JoinedBoardStack, NEIGHBOUR};
use central_storage::SqlValue;
use collaboration_client::central_tool_port::{RefusalReason, WorkspaceResult};
use serde_json::json;
use workspace_model::Identity;

const CASE: u8 = 0x2d;
const ME: &str = r#"{"kind":"me"}"#;
const PROJECT_ROLES: &str = "SELECT json_array(project_id,role,holder,ended_at IS NULL) FROM workspace_project_roles ORDER BY created_position";
const DELIVERY_ROLES: &str = "SELECT json_array(deliverable_id,role,holder,ended_at IS NULL) FROM workspace_deliverable_roles ORDER BY created_position";
const EDGES: &str = "SELECT json_array(dependency_id,blocking_deliverable_id,blocked_deliverable_id) FROM workspace_deliverable_dependencies ORDER BY blocking_deliverable_id";

async fn actor_id(stack: &JoinedBoardStack, caller: &str) -> String {
    let query = collaboration_central_conformance::canonical_actor_readback!(
        "SELECT actor_identity_id, identity FROM canonical_actors WHERE identity_kind = 'agentSession'"
    );
    let actors = stack.read_central(query).await;
    let mut ids = actors.iter().filter_map(|row| {
        let [SqlValue::Text(id), SqlValue::Text(identity)] = row.as_slice() else {
            panic!("{row:?}")
        };
        let Identity::AgentSession { session } = serde_json::from_str(identity).unwrap() else {
            panic!("{identity}")
        };
        (session.session_id.as_str() == caller
            && session.machine_id == stack.author.address().machine_id)
            .then(|| id.clone())
    });
    let id = ids.next().unwrap();
    assert_eq!(ids.next(), None);
    id
}

async fn deliveries(
    writes: &Writes<'_>,
    index: u8,
    projects: &[String; 2],
    title: &str,
) -> [String; 2] {
    writes
        .mirrored(
            index,
            &[
                "deliverable",
                "create",
                "--project-id",
                &projects[0],
                "--title",
                title,
            ],
            "deliverable_create",
            json!({"projectId":projects[1],"title":title}),
            ("created", "deliverable"),
        )
        .await
}

async fn check_dependencies(writes: &Writes<'_>, a: &[String; 2], b: &[String; 2]) {
    let stack = writes.stack;
    let added = writes
        .mirrored(
            40,
            &["dependency", "add", "--blocking", &a[0], "--blocked", &b[0]],
            "dependency_add",
            json!({"blocking":a[1],"blocked":b[1]}),
            ("updated", "deliverable"),
        )
        .await;
    assert_eq!(&added, b);
    let edges = rows(stack, EDGES).await;
    assert_eq!(edges.len(), 2);
    let ids = [(&a[0], &b[0]), (&a[1], &b[1])].map(|(blocking, blocked)| {
        let edge = edges
            .iter()
            .find(|edge| {
                let Some([_, from, to]) = edge.as_array().map(Vec::as_slice) else {
                    panic!("{edge}")
                };
                from == blocking && to == blocked
            })
            .unwrap();
        edge.get(0).unwrap().as_str().unwrap()
    });
    let first: workspace_ids::DeliverableId = a[0].parse().unwrap();
    let second: workspace_ids::DeliverableId = b[0].parse().unwrap();
    for (index, blocking, blocked, reason) in [
        (
            42,
            &a[0],
            &b[0],
            RefusalReason::DuplicateDependency {
                blocking: first.clone(),
                blocked: second.clone(),
            },
        ),
        (
            44,
            &b[0],
            &a[0],
            RefusalReason::WouldCycle {
                path: vec![second.clone(), first.clone(), second],
            },
        ),
        (
            46,
            &a[0],
            &b[1],
            RefusalReason::CrossProject {
                blocking: first,
                blocked: b[1].parse().unwrap(),
            },
        ),
    ] {
        let refused = writes
            .refused(
                index,
                &[
                    "dependency",
                    "add",
                    "--blocking",
                    blocking,
                    "--blocked",
                    blocked,
                ],
                "dependency_add",
                json!({"blocking":blocking,"blocked":blocked}),
            )
            .await;
        assert_eq!(refused, WorkspaceResult::Refused(reason));
        assert_eq!(rows(stack, EDGES).await, edges);
    }
    let removed = writes
        .mirrored(
            48,
            &["dependency", "remove", ids[0]],
            "dependency_remove",
            json!({"dependencyId":ids[1]}),
            ("updated", "deliverable"),
        )
        .await;
    assert_eq!(&removed, b);
    assert!(rows(stack, EDGES).await.is_empty());
    let missing = writes
        .refused(
            50,
            &["dependency", "remove", ids[0]],
            "dependency_remove",
            json!({"dependencyId":ids[0]}),
        )
        .await;
    assert_eq!(
        missing,
        WorkspaceResult::Refused(RefusalReason::DependencyNotFound {
            dependency_id: ids[0].parse().unwrap()
        })
    );
    assert!(rows(stack, EDGES).await.is_empty());
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn del05_role_dependency_compiled_cli_and_mcp_parity_against_real_central() {
    let stack = JoinedBoardStack::start(CASE).await;
    let author = Writes {
        stack: &stack,
        case: CASE,
        caller: AUTHOR,
    };
    let neighbour = Writes {
        caller: NEIGHBOUR,
        ..author
    };
    let area = seeded_area(&stack).await;
    let projects = author
        .mirrored(
            10,
            &[
                "project",
                "create",
                "--area-id",
                &area,
                "--title",
                "Alpha",
                "--description",
                "Tests",
            ],
            "project_create",
            json!({"areaId":area,"title":"Beta","description":"Tests"}),
            ("created", "project"),
        )
        .await;
    let a = deliveries(&author, 12, &projects, "Prepare").await;
    let b = deliveries(&author, 14, &projects, "Release").await;
    let owner = actor_id(&stack, AUTHOR).await;
    let leads = rows(&stack, PROJECT_ROLES).await;
    assert_eq!(
        &leads[1..],
        projects.each_ref().map(|p| json!([p, "lead", owner, 1]))
    );
    let sole = author
        .refused(
            16,
            &[
                "role",
                "project-release",
                "--project-id",
                &projects[0],
                "--role",
                "lead",
            ],
            "role_project_release",
            json!({"projectId":projects[0],"role":"lead"}),
        )
        .await;
    assert!(matches!(
        sole,
        WorkspaceResult::Refused(RefusalReason::LeadRequired { .. })
    ));
    assert_eq!(rows(&stack, PROJECT_ROLES).await, leads);

    let advisor = author
        .mirrored(
            18,
            &[
                "role",
                "project-grant",
                "--project-id",
                &projects[0],
                "--role",
                "advisor",
                "--holder",
                ME,
            ],
            "role_project_grant",
            json!({"projectId":projects[1],"role":"advisor","holder":{"kind":"me"}}),
            ("updated", "project"),
        )
        .await;
    assert_eq!(advisor, projects);
    let advisors = |active: i32| {
        projects
            .each_ref()
            .map(|p| json!([p, "advisor", owner, active]))
    };
    assert_eq!(&rows(&stack, PROJECT_ROLES).await[3..], advisors(1));
    let released = author
        .mirrored(
            20,
            &[
                "role",
                "project-release",
                "--project-id",
                &projects[0],
                "--role",
                "advisor",
            ],
            "role_project_release",
            json!({"projectId":projects[1],"role":"advisor"}),
            ("updated", "project"),
        )
        .await;
    assert_eq!(released, projects);
    assert_eq!(&rows(&stack, PROJECT_ROLES).await[3..], advisors(0));

    let denied = neighbour
        .refused(
            22,
            &[
                "role",
                "deliverable-grant",
                "--deliverable-id",
                &a[0],
                "--role",
                "verifier",
                "--holder",
                ME,
            ],
            "role_deliverable_grant",
            json!({"deliverableId":a[0],"role":"verifier","holder":{"kind":"me"}}),
        )
        .await;
    assert!(
        matches!(denied,WorkspaceResult::Refused(RefusalReason::NotLead{lead,..}) if lead.as_str()==owner)
    );
    assert!(rows(&stack, DELIVERY_ROLES).await.is_empty());

    let mut expected = vec![];
    for (index, role) in [(24, "implementer"), (26, "verifier"), (28, "reviewer")] {
        let granted = author
            .mirrored(
                index,
                &[
                    "role",
                    "deliverable-grant",
                    "--deliverable-id",
                    &a[0],
                    "--role",
                    role,
                    "--holder",
                    ME,
                ],
                "role_deliverable_grant",
                json!({"deliverableId":a[1],"role":role,"holder":{"kind":"me"}}),
                ("updated", "deliverable"),
            )
            .await;
        assert_eq!(granted, a);
        expected.extend(a.each_ref().map(|d| json!([d, role, owner, 1])));
        assert_eq!(rows(&stack, DELIVERY_ROLES).await, expected);
    }
    let released = author
        .mirrored(
            30,
            &[
                "role",
                "deliverable-release",
                "--deliverable-id",
                &a[0],
                "--role",
                "implementer",
            ],
            "role_deliverable_release",
            json!({"deliverableId":a[1],"role":"implementer"}),
            ("updated", "deliverable"),
        )
        .await;
    assert_eq!(released, a);
    for row in &mut expected[..2] {
        *row.get_mut(3).unwrap() = json!(0);
    }
    assert_eq!(rows(&stack, DELIVERY_ROLES).await, expected);

    let transferred = neighbour
        .mirrored(
            32,
            &[
                "role",
                "project-grant",
                "--project-id",
                &projects[0],
                "--role",
                "lead",
                "--holder",
                ME,
            ],
            "role_project_grant",
            json!({"projectId":projects[1],"role":"lead","holder":{"kind":"me"}}),
            ("updated", "project"),
        )
        .await;
    assert_eq!(transferred, projects);
    let new_lead = actor_id(&stack, NEIGHBOUR).await;
    assert_ne!(owner, new_lead);
    let roles = rows(&stack, PROJECT_ROLES).await;
    assert_eq!(
        &roles[1..3],
        projects.each_ref().map(|p| json!([p, "lead", owner, 0]))
    );
    assert_eq!(
        &roles[5..],
        projects.each_ref().map(|p| json!([p, "lead", new_lead, 1]))
    );

    check_dependencies(&author, &a, &b).await;
    stack.close().await;
}
