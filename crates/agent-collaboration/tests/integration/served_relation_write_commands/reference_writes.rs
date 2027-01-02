use collaboration_client::central_tool_port::{ItemRef, WorkspaceOperation};
use collaboration_client::switchboard_workspace_ports::backlog_write_tools::ReferenceTarget;
use collaboration_client::switchboard_workspace_ports::reference_write_tools::ReferenceSource;
use serde_json::{Value, json};

use super::{
    ITEM, OTHER, REMOVED_FLAGS, REQUEST, WORKSPACE, assert_command_contract, done,
    run_isolated_validation, write,
};

#[tokio::test]
async fn cli_reference_add_sends_source_target_and_details() {
    let (answer, text) = done("created", "reference", ITEM, 17);
    let source_json = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let target_json = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    let target = ReferenceTarget::try_from(ItemRef::Project(OTHER.parse().unwrap())).unwrap();
    assert_command_contract(
        &[
            "reference",
            "add",
            "--workspace-id",
            WORKSPACE,
            "--source",
            &source_json,
            "--target",
            &target_json,
            "--details",
            r#"{"relation":"implements"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddReference {
            source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
            target,
            details: Some(json!({"relation":"implements"})),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_remove_sends_reference_id() {
    let (answer, text) = done("removed", "reference", ITEM, 18);
    assert_command_contract(
        &[
            "reference",
            "remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveReference {
            reference_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_link_add_sends_source_url_title_and_details() {
    let (answer, text) = done("created", "link", ITEM, 19);
    let source_json = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    assert_command_contract(
        &[
            "reference",
            "link-add",
            "--workspace-id",
            WORKSPACE,
            "--source",
            &source_json,
            "--url",
            "https://example.invalid/spec",
            "--title",
            "Spec",
            "--details",
            r#"{"section":"3"}"#,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::AddLink {
            source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
            url: "https://example.invalid/spec".to_owned(),
            title: "Spec".to_owned(),
            details: Some(json!({"section":"3"})),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_link_remove_sends_link_id() {
    let (answer, text) = done("removed", "link", ITEM, 20);
    assert_command_contract(
        &[
            "reference",
            "link-remove",
            "--workspace-id",
            WORKSPACE,
            ITEM,
            "--request-id",
            REQUEST,
        ],
        &answer,
        &text,
        write(WorkspaceOperation::RemoveLink {
            link_id: ITEM.parse().unwrap(),
        }),
        REMOVED_FLAGS,
    )
    .await;
}

#[tokio::test]
async fn cli_reference_add_forwards_negative_numeric_details_and_refuses_missing_details_value() {
    let source = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let target = format!(r#"{{"kind":"project","id":"{OTHER}"}}"#);
    let (answer, text) = done("created", "reference", ITEM, 22);
    for (raw_details, expected_details) in [
        ("-1", json!(-1)),
        ("-0.25", json!(-0.25)),
        ("-1e-3", json!(-1e-3)),
        ("-1E+3", json!(-1E+3)),
    ] {
        assert_command_contract(
            &[
                "reference",
                "add",
                "--workspace-id",
                WORKSPACE,
                "--source",
                &source,
                "--target",
                &target,
                "--details",
                raw_details,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(WorkspaceOperation::AddReference {
                source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
                target: ReferenceTarget::try_from(ItemRef::Project(OTHER.parse().unwrap()))
                    .unwrap(),
                details: Some(expected_details),
            }),
            REMOVED_FLAGS,
        )
        .await;
    }

    let flag_as_details = run_isolated_validation(&[
        "reference",
        "add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--target",
        &target,
        "--details",
        "--request-id",
        REQUEST,
        "--json",
    ]);
    assert_eq!(flag_as_details.status.code(), Some(2));
    let flag_answer: Value = serde_json::from_slice(&flag_as_details.stdout).unwrap();
    assert_eq!(flag_answer["error"]["stage"], "validation", "{flag_answer}");

    let trailing_details = run_isolated_validation(&[
        "reference",
        "add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--target",
        &target,
        "--json",
        "--details",
    ]);
    assert_eq!(trailing_details.status.code(), Some(2));
    let trailing_answer: Value = serde_json::from_slice(&trailing_details.stdout).unwrap();
    assert_eq!(
        trailing_answer["error"]["stage"], "validation",
        "{trailing_answer}"
    );
    assert!(
        trailing_answer["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("a value is required"),
        "{trailing_answer}"
    );
}

#[tokio::test]
async fn cli_reference_link_add_forwards_negative_numeric_details_and_refuses_missing_details_value()
 {
    let source = format!(r#"{{"kind":"deliverable","id":"{ITEM}"}}"#);
    let (answer, text) = done("created", "link", ITEM, 23);
    for (raw_details, expected_details) in [
        ("-1", json!(-1)),
        ("-0.25", json!(-0.25)),
        ("-1e-3", json!(-1e-3)),
        ("-1E+3", json!(-1E+3)),
    ] {
        assert_command_contract(
            &[
                "reference",
                "link-add",
                "--workspace-id",
                WORKSPACE,
                "--source",
                &source,
                "--url",
                "https://example.invalid/spec",
                "--title",
                "Spec",
                "--details",
                raw_details,
                "--request-id",
                REQUEST,
            ],
            &answer,
            &text,
            write(WorkspaceOperation::AddLink {
                source: ReferenceSource::Deliverable(ITEM.parse().unwrap()),
                url: "https://example.invalid/spec".to_owned(),
                title: "Spec".to_owned(),
                details: Some(expected_details),
            }),
            REMOVED_FLAGS,
        )
        .await;
    }

    let flag_as_details = run_isolated_validation(&[
        "reference",
        "link-add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--url",
        "https://example.invalid/spec",
        "--title",
        "Spec",
        "--details",
        "--request-id",
        REQUEST,
        "--json",
    ]);
    assert_eq!(flag_as_details.status.code(), Some(2));
    let flag_answer: Value = serde_json::from_slice(&flag_as_details.stdout).unwrap();
    assert_eq!(flag_answer["error"]["stage"], "validation", "{flag_answer}");

    let trailing_details = run_isolated_validation(&[
        "reference",
        "link-add",
        "--workspace-id",
        WORKSPACE,
        "--source",
        &source,
        "--url",
        "https://example.invalid/spec",
        "--title",
        "Spec",
        "--json",
        "--details",
    ]);
    assert_eq!(trailing_details.status.code(), Some(2));
    let trailing_answer: Value = serde_json::from_slice(&trailing_details.stdout).unwrap();
    assert_eq!(
        trailing_answer["error"]["stage"], "validation",
        "{trailing_answer}"
    );
    assert!(
        trailing_answer["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("a value is required"),
        "{trailing_answer}"
    );
}
