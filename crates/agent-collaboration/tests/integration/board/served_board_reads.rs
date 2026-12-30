//! Board read arguments from the compiled command through the workspace endpoint.
use super::{
    EMPTY_PAGE_TEXT, ITEM, OTHER, WORKSPACE, assert_command_contract, empty_page, list, show,
};
use collaboration_client::central_tool_port::{ItemRef, ListQuery, RemovedField};
use collaboration_client::switchboard_workspace_ports::workspace_list_tools::{
    ListOrder, SearchQuery,
};
use serde_json::json;

#[tokio::test]
async fn cli_board_reads_preserve_query_scope_and_page() {
    let project = || ITEM.parse().unwrap();
    let deliverable = || OTHER.parse().unwrap();
    let item = || ItemRef::Deliverable(deliverable());
    let item_json = json!(item()).to_string();
    let cases: &[(&[&str], ListQuery)] = &[
        (
            &["project", "list", "--area-id", OTHER],
            ListQuery::Projects {
                area_id: OTHER.parse().unwrap(),
            },
        ),
        (
            &["backlog", "list", "--area-id", OTHER],
            ListQuery::Backlog {
                area_id: OTHER.parse().unwrap(),
            },
        ),
        (
            &["deliverable", "list", "--project-id", ITEM],
            ListQuery::Deliverables {
                project_id: project(),
            },
        ),
        (
            &[
                "thread",
                "members-list",
                "--thread-id",
                ITEM,
                "--include-left",
            ],
            ListQuery::ThreadMembers {
                thread_id: ITEM.parse().unwrap(),
                include_left: true,
            },
        ),
        (
            &["issue", "list", "--project-id", ITEM],
            ListQuery::ProjectIssues {
                project_id: project(),
            },
        ),
        (
            &["issue", "list", "--deliverable-id", OTHER],
            ListQuery::Issues {
                deliverable_id: deliverable(),
            },
        ),
        (
            &["role", "list", "--project-id", ITEM, "--include-ended"],
            ListQuery::ProjectRoles {
                project_id: project(),
                include_ended: true,
            },
        ),
        (
            &["role", "list", "--deliverable-id", OTHER],
            ListQuery::DeliverableRoles {
                deliverable_id: deliverable(),
                include_ended: false,
            },
        ),
        (
            &[
                "reference",
                "list",
                "--item",
                &item_json,
                "--direction",
                "to",
            ],
            ListQuery::ReferencesTo { item: item() },
        ),
        (
            &[
                "reference",
                "list",
                "--item",
                &item_json,
                "--direction",
                "from",
            ],
            ListQuery::ReferencesFrom { item: item() },
        ),
        (
            &[
                "reference",
                "list",
                "--item",
                &item_json,
                "--direction",
                "links",
            ],
            ListQuery::Links { item: item() },
        ),
        (
            &[
                "board",
                "search",
                "--text",
                "release",
                "--item-kind",
                "area",
                "--include-archived",
            ],
            ListQuery::SearchItems {
                text: SearchQuery::try_from("release".to_owned()).unwrap(),
                item_kind: serde_json::from_value(json!("area")).unwrap(),
                include_archived: true,
            },
        ),
        (&["initiative", "list"], ListQuery::Initiatives),
    ];
    for (head, query) in cases {
        let command = [
            *head,
            &[
                "--workspace-id",
                WORKSPACE,
                "--limit",
                "7",
                "--order",
                "oldest-first",
            ],
        ]
        .concat();
        assert_command_contract(
            &command,
            &empty_page(),
            EMPTY_PAGE_TEXT,
            list(query.clone(), ListOrder::OldestFirst, 7),
            &[("--range-top", RemovedField::RangeTop)],
        )
        .await;
    }
}

#[tokio::test]
async fn cli_initiative_show_preserves_project_order() {
    let done = json!({"kind":"done","answer":{"kind":"item","item":{"kind":"initiative","item":{"initiativeId":ITEM,"name":"Rollout","description":"Sequencing","status":"open","projectIds":[OTHER,ITEM]}}}});
    let text = format!(
        "Initiative: Rollout\nStatus: open\nInitiative ID: {ITEM}\nProjects in order: {OTHER}, {ITEM}\nDescription: Sequencing"
    );
    assert_command_contract(
        &["initiative", "show", "--workspace-id", WORKSPACE, ITEM],
        &done,
        &text,
        show(ItemRef::Initiative(ITEM.parse().unwrap())),
        &[("--protocol-version", RemovedField::ProtocolVersion)],
    )
    .await;
}

#[tokio::test]
async fn cli_board_reads_reject_missing_or_ambiguous_scope_before_service_discovery() {
    let directory = tempfile::tempdir().unwrap();
    for group in ["role", "issue"] {
        for scope in [
            &[][..],
            &["--project-id", ITEM, "--deliverable-id", OTHER][..],
        ] {
            let command = [
                &[
                    group,
                    "list",
                    "--workspace-id",
                    WORKSPACE,
                    "--limit",
                    "7",
                    "--json",
                ][..],
                scope,
            ]
            .concat();
            let (code, stdout) = super::run_cli(directory.path(), super::READER, &command).await;
            assert_eq!(code, Some(2), "{command:?}");
            let refusal: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
            assert_eq!(refusal["error"]["kind"], "invalidField", "{command:?}");
        }
    }
}
