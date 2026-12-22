//! DEL-05 V5.2. Backlog closure and both kinds of reference, through both clients.
use super::del05_board_writes_cli_mcp_parity_case::{Writes, rows, seeded_area};
use super::stack_fixture::{AUTHOR, JoinedBoardStack};
use collaboration_client::central_tool_port::{ItemRef, RefusalReason, WorkspaceResult};
use serde_json::json;

const CASE: u8 = 0x2e;
const BACKLOG: &str = "SELECT json_array(item_id,area_id,title,description,status,closing_note) FROM workspace_backlog_items ORDER BY created_position";
const CLOSED: &str =
    "SELECT json_array(b.item_id,b.status,b.closing_note,r.source_kind,r.target_kind,r.target_id)
    FROM workspace_backlog_items b LEFT JOIN workspace_item_references r ON b.item_id=r.source_id
    ORDER BY b.created_position";
const REFERENCES: &str =
    "SELECT json_array(reference_id,source_kind,source_id,target_kind,target_id,json(details))
    FROM workspace_item_references ORDER BY created_position";
const LINKS: &str = "SELECT json_array(link_id,source_kind,source_id,url,title,json(details))
    FROM workspace_links ORDER BY created_position";

async fn add_pair(writes: &Writes<'_>, area: &str, index: u8, titles: [&str; 2]) -> [String; 2] {
    writes
        .mirrored(
            index,
            &[
                "backlog",
                "add",
                "--area-id",
                area,
                "--title",
                titles[0],
                "--description",
                "Release",
            ],
            "backlog_add",
            json!({"areaId":area,"title":titles[1],"description":"Release"}),
            ("created", "backlogItem"),
        )
        .await
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn del05_backlog_reference_compiled_cli_and_mcp_parity_against_real_central() {
    let stack = JoinedBoardStack::start(CASE).await;
    let writes = Writes {
        stack: &stack,
        case: CASE,
        caller: AUTHOR,
    };
    let area = seeded_area(&stack).await;
    let items = add_pair(&writes, &area, 10, ["Build A", "Build B"]).await;
    assert_eq!(
        rows(&stack, BACKLOG).await,
        [
            json!([items[0], area, "Build A", "Release", "open", null]),
            json!([items[1], area, "Build B", "Release", "open", null])
        ]
    );
    let updated = writes
        .mirrored(
            12,
            &[
                "backlog",
                "update",
                &items[0],
                "--title",
                "Audit A",
                "--description",
                "Review",
            ],
            "backlog_update",
            json!({"itemId":items[1],"title":"Audit B","description":"Review"}),
            ("updated", "backlogItem"),
        )
        .await;
    assert_eq!(updated, items);
    assert_eq!(
        rows(&stack, BACKLOG).await,
        [
            json!([items[0], area, "Audit A", "Review", "open", null]),
            json!([items[1], area, "Audit B", "Review", "open", null])
        ]
    );

    // Use the two open items as distinct sources. Removing these references must
    // leave the sources intact for the closing references below.
    let sources = items
        .each_ref()
        .map(|item| json!({"kind":"backlogItem","id":item}));
    let target = json!({"kind":"project","id":stack.project});
    let details = json!({"relation":"informs","sections":[1,2]});
    let references = writes
        .mirrored(
            14,
            &[
                "reference",
                "add",
                "--source",
                &sources[0].to_string(),
                "--target",
                &target.to_string(),
                "--details",
                &details.to_string(),
            ],
            "reference_add",
            json!({"source":sources[1],"target":target,"details":details}),
            ("created", "reference"),
        )
        .await;
    assert_eq!(
        rows(&stack, REFERENCES).await,
        [0, 1].map(|i| json!([
            references[i],
            "backlogItem",
            items[i],
            "project",
            stack.project,
            details
        ]))
    );
    let removed = writes
        .mirrored(
            16,
            &["reference", "remove", &references[0]],
            "reference_remove",
            json!({"referenceId":references[1]}),
            ("removed", "reference"),
        )
        .await;
    assert_eq!(removed, references);
    assert!(rows(&stack, REFERENCES).await.is_empty());
    let missing = writes
        .refused(
            18,
            &["reference", "remove", &references[0]],
            "reference_remove",
            json!({"referenceId":references[0]}),
        )
        .await;
    assert_eq!(
        missing,
        WorkspaceResult::NotFound {
            workspace_id: stack.workspace.clone(),
            item: ItemRef::Reference(references[0].parse().unwrap())
        }
    );
    assert!(rows(&stack, REFERENCES).await.is_empty());

    let url = "https://example.invalid/release";
    let links = writes
        .mirrored(
            20,
            &[
                "reference",
                "link-add",
                "--source",
                &sources[0].to_string(),
                "--url",
                url,
                "--title",
                "Design",
                "--details",
                &details.to_string(),
            ],
            "reference_link_add",
            json!({"source":sources[1],"url":url,"title":"Design","details":details}),
            ("created", "link"),
        )
        .await;
    assert_eq!(
        rows(&stack, LINKS).await,
        [0, 1].map(|i| json!([links[i], "backlogItem", items[i], url, "Design", details]))
    );
    let removed = writes
        .mirrored(
            22,
            &["reference", "link-remove", &links[0]],
            "reference_link_remove",
            json!({"linkId":links[1]}),
            ("removed", "link"),
        )
        .await;
    assert_eq!(removed, links);
    assert!(rows(&stack, LINKS).await.is_empty());
    let missing = writes
        .refused(
            24,
            &["reference", "link-remove", &links[0]],
            "reference_link_remove",
            json!({"linkId":links[0]}),
        )
        .await;
    assert_eq!(
        missing,
        WorkspaceResult::NotFound {
            workspace_id: stack.workspace.clone(),
            item: ItemRef::Link(links[0].parse().unwrap())
        }
    );
    assert!(rows(&stack, LINKS).await.is_empty());

    let closed = writes
        .mirrored(
            26,
            &[
                "backlog",
                "close",
                &items[0],
                "--note",
                "Tracked",
                "--link",
                &target.to_string(),
            ],
            "backlog_close",
            json!({"itemId":items[1],"note":"Tracked","link":target}),
            ("updated", "backlogItem"),
        )
        .await;
    assert_eq!(closed, items);
    let closure = items.each_ref().map(|item| {
        json!([
            item,
            "closed",
            "Tracked",
            "backlogItem",
            "project",
            stack.project
        ])
    });
    assert_eq!(rows(&stack, CLOSED).await, closure);
    let expected = [
        json!([items[0], area, "Audit A", "Review", "closed", "Tracked"]),
        json!([items[1], area, "Audit B", "Review", "closed", "Tracked"]),
    ];
    assert_eq!(rows(&stack, BACKLOG).await, expected);
    let refused = writes
        .refused(
            28,
            &[
                "backlog",
                "update",
                &items[0],
                "--title",
                "Late",
                "--description",
                "Changed",
            ],
            "backlog_update",
            json!({"itemId":items[0],"title":"Late","description":"Changed"}),
        )
        .await;
    assert!(matches!(
        refused,
        WorkspaceResult::Refused(RefusalReason::BacklogItemClosed { .. })
    ));
    assert_eq!(rows(&stack, BACKLOG).await, expected);
    assert_eq!(rows(&stack, CLOSED).await, closure);

    let extras = add_pair(&writes, &area, 30, ["Draft A", "Draft B"]).await;
    let removed = writes
        .mirrored(
            32,
            &["backlog", "remove", &extras[0]],
            "backlog_remove",
            json!({"itemId":extras[1]}),
            ("removed", "backlogItem"),
        )
        .await;
    assert_eq!(removed, extras);
    assert_eq!(rows(&stack, BACKLOG).await, expected);
    assert_eq!(rows(&stack, CLOSED).await, closure);
    stack.close().await;
}
