use super::CanonicalIntent;
use serde_json::json;
use workspace_model::mcp_control_plane::McpBackendKind;

/// The frozen intent of `canonical-intent-digest.unit.test.ts` and the TS
/// algorithm's own bytes and digest (computed with node:crypto over the same
/// text). A Rust/TS disagreement makes Vault refuse every armed dispatch.
const TS_FROZEN_TEXT: &str = concat!(
    r#"{"accountGeneration":4,"accountId":"01900000-0000-7000-8000-000000000acc","#,
    r#""attachmentId":"01900000-0000-7000-8000-0000000000a7","backendKind":"remote_mcp","#,
    r#""canonicalArguments":{"labels":["p1","雪"],"meta":{"a":1.5,"z":null},"title":"Bug"},"#,
    r#""connectorUrl":"https://mcp.linear.example/mcp","toolName":"create_issue","#,
    r#""workspaceId":"01900000-0000-7000-8000-00000000005a"}"#
);
const TS_FROZEN_DIGEST: &str = "4f408448d9acd524f2ad0d1d6fa7bd8eecdf400dc67f66fab11d3e996ed9f9a8f318ab03f224789c49a455b280510dcceab46f4d237bda3cdb83d3804a8b1580";

/// Key order by UTF-16 code unit (the emoji's high surrogate sorts before
/// U+FF5E, the reverse of code-point order), `JSON.stringify` numbers (`1e+21`,
/// `1.0` as `1`, `1e-7`) and control-character escapes, as node produced them.
const TS_EDGE_TEXT: &str = concat!(
    r#"{"accountGeneration":0,"accountId":null,"attachmentId":"01900000-0000-7000-8000-0000000000a7","#,
    r#""backendKind":"saas_api","canonicalArguments":{"ab":[1,-0.5,1e-7,100],"tab":"a\tb\u0001","#,
    r#""é":1e+21,"😀":"x","～":"y"},"connectorUrl":"https://mcp.example/mcp","toolName":"send_email","#,
    r#""workspaceId":"01900000-0000-7000-8000-00000000005a"}"#
);
const TS_EDGE_DIGEST: &str = "fba8accc2a494dc564838f3aca60bf8418c499edd455c6b40ba4bfb5cb1c6d40e059af3bf7bffc6f1ee064cec672d4d9b37df283b72292179a5f117c169256e1";

struct Fields {
    workspace: workspace_ids::WorkspaceId,
    attachment: workspace_model::mcp_control_plane::McpAttachmentId,
    account: Option<workspace_model::mcp_control_plane::McpAccountId>,
    url: workspace_model::mcp_control_plane::ConnectorUrl,
    tool: workspace_model::mcp_control_plane::McpToolName,
}

fn fields(account: Option<&str>, url: &str, tool: &str) -> Fields {
    Fields {
        workspace: "01900000-0000-7000-8000-00000000005a".parse().unwrap(),
        attachment: "01900000-0000-7000-8000-0000000000a7".parse().unwrap(),
        account: account.map(|id| id.parse().unwrap()),
        url: url.try_into().unwrap(),
        tool: tool.try_into().unwrap(),
    }
}

fn intent<'a>(
    fields: &'a Fields,
    generation: i64,
    arguments: &'a serde_json::Value,
    backend: McpBackendKind,
) -> CanonicalIntent<'a> {
    CanonicalIntent {
        workspace_id: &fields.workspace,
        attachment_id: &fields.attachment,
        account_id: fields.account.as_ref(),
        account_generation: generation,
        connector_url: &fields.url,
        tool_name: &fields.tool,
        canonical_arguments: arguments,
        backend_kind: backend,
    }
}

#[test]
fn rust_and_ts_produce_byte_identical_canonical_text_and_digest() {
    let frozen = fields(
        Some("01900000-0000-7000-8000-000000000acc"),
        "https://mcp.linear.example/mcp",
        "create_issue",
    );
    let arguments = json!({"title": "Bug", "labels": ["p1", "雪"], "meta": {"z": null, "a": 1.5}});
    let frozen_intent = intent(&frozen, 4, &arguments, McpBackendKind::RemoteMcp);
    assert_eq!(
        String::from_utf8(frozen_intent.canonical_bytes().unwrap()).unwrap(),
        TS_FROZEN_TEXT
    );
    assert_eq!(
        frozen_intent.digest().unwrap().to_string(),
        TS_FROZEN_DIGEST
    );

    let edge = fields(None, "https://mcp.example/mcp", "send_email");
    let edge_arguments = json!({
        "é": 1e21,
        "ab": [1.0, -0.5, 1e-7, 100],
        "\u{1F600}": "x",
        "～": "y",
        "tab": "a\tb\u{1}",
    });
    let edge_intent = intent(&edge, 0, &edge_arguments, McpBackendKind::SaasApi);
    assert_eq!(
        String::from_utf8(edge_intent.canonical_bytes().unwrap()).unwrap(),
        TS_EDGE_TEXT
    );
    assert_eq!(edge_intent.digest().unwrap().to_string(), TS_EDGE_DIGEST);
}

/// R5 / V3: a one-byte change to arguments, tool, account, generation or host
/// changes the digest, so a reused operation key with any of them is a conflict.
#[test]
fn any_committed_field_change_changes_the_digest() {
    let base = fields(
        Some("01900000-0000-7000-8000-000000000acc"),
        "https://mcp.linear.example/mcp",
        "create_issue",
    );
    let arguments = json!({"title": "Bug"});
    let digest = intent(&base, 4, &arguments, McpBackendKind::RemoteMcp)
        .digest()
        .unwrap();
    let one_byte = json!({"title": "Bum"});
    assert_ne!(
        intent(&base, 4, &one_byte, McpBackendKind::RemoteMcp)
            .digest()
            .unwrap(),
        digest
    );
    assert_ne!(
        intent(&base, 5, &arguments, McpBackendKind::RemoteMcp)
            .digest()
            .unwrap(),
        digest
    );
    for changed in [
        fields(
            Some("01900000-0000-7000-8000-000000000acd"),
            "https://mcp.linear.example/mcp",
            "create_issue",
        ),
        fields(None, "https://mcp.linear.example/mcp", "create_issue"),
        fields(
            Some("01900000-0000-7000-8000-000000000acc"),
            "https://mcp.linear.example.attacker/mcp",
            "create_issue",
        ),
        fields(
            Some("01900000-0000-7000-8000-000000000acc"),
            "https://mcp.linear.example/mcp",
            "delete_issue",
        ),
    ] {
        assert_ne!(
            intent(&changed, 4, &arguments, McpBackendKind::RemoteMcp)
                .digest()
                .unwrap(),
            digest
        );
    }
    // Argument key order never matters.
    let reordered = json!({"meta": {"a": 1.5, "z": null}, "labels": ["p1"], "title": "Bug"});
    let ordered = json!({"title": "Bug", "labels": ["p1"], "meta": {"z": null, "a": 1.5}});
    assert_eq!(
        intent(&base, 4, &reordered, McpBackendKind::RemoteMcp)
            .digest()
            .unwrap(),
        intent(&base, 4, &ordered, McpBackendKind::RemoteMcp)
            .digest()
            .unwrap()
    );
}
