//! Shared wire scenario for native Tokio and Cloudflare workerd hosts:
//! a person reads the whole stored arguments of an `mcp_tool_call` approval
//! over `/ws/web`, before and after the decision, across multiple UTF-8 parts,
//! after expiry (`NULL`), after mid-read permission loss, and against wrong
//! positions, unknown approvals and unauthorized callers.
use central_link_protocol::mcp_control_plane_rpc::MCP_TOOL_ARGUMENTS_PART_MAX_BYTES;
use central_storage::SqlValue;
use serde_json::{Value, json};

/// Approval id absent from any seeded store.
const UNKNOWN_APPROVAL: &str = "019f0000-0000-7000-8000-00000000c7ff";
/// Operation id for the owner's approve decision in the scenario.
const DECIDE_OPERATION: &str = "019f0000-0000-7000-8000-00000000c7f1";
/// SQL that demotes the owner's seeded workspace membership (`019f...c7a5`)
/// from `workspace_manager` to `workspace_member`, removing `ApproveToolCalls`.
pub const DEMOTE_OWNER_TO_MEMBER: &str = "UPDATE workspace_members SET role='workspace_member' WHERE membership_id='019f0000-0000-7000-8000-00000000c7a5'";

type Rows = Vec<Vec<SqlValue>>;

fn read_args(approval_id: &str, from_byte: u64) -> Value {
    json!({
        "operation": "readMcpToolArguments",
        "approvalId": approval_id,
        "fromByte": from_byte,
    })
}

fn list_approvals(filter: &str, cursor: Option<&str>, limit: u16) -> Value {
    json!({
        "operation": "listMcpToolApprovals",
        "workspaceId": null,
        "filter": filter,
        "cursor": cursor,
        "limit": limit,
    })
}

fn refused(kind: &str) -> Value {
    json!({"result": "refused", "reason": {"kind": kind}})
}

fn required_str<'value>(value: &'value Value, pointer: &str) -> &'value str {
    let found = value.pointer(pointer).and_then(Value::as_str);
    assert!(found.is_some(), "missing string at {pointer} in {value}");
    found.unwrap_or_default()
}

fn required_u64(value: usize) -> u64 {
    let converted = u64::try_from(value);
    assert!(converted.is_ok(), "length {value} out of u64 range");
    converted.unwrap_or_default()
}

async fn stored_arguments(
    read: &impl AsyncFn(&'static str) -> Rows,
    operation_id: &str,
) -> Option<String> {
    let rows = read(
        "SELECT operation_id, canonical_invocation_json FROM mcp_operations ORDER BY operation_id",
    )
    .await;
    let mut matched = None;
    for row in rows {
        if let [SqlValue::Text(id), value] = row.as_slice()
            && id == operation_id
        {
            match value {
                SqlValue::Text(text) => matched = Some(Some(text.clone())),
                SqlValue::Null => matched = Some(None),
                other => assert_eq!(
                    format!("{other:?}"),
                    "Text or Null",
                    "unexpected canonical_invocation_json cell"
                ),
            }
        }
    }
    assert!(
        matched.is_some(),
        "missing mcp_operations row for {operation_id}"
    );
    matched.flatten()
}

/// Drive the full `readMcpToolArguments` contract over one host's real portal
/// HTTP route, real `/ws/web` sockets, and real SQLite store.
pub async fn check_tool_arguments(
    mut evaluate_write: impl AsyncFnMut(Value) -> Value,
    mut owner_call: impl AsyncFnMut(Value) -> Value,
    mut outsider_call: impl AsyncFnMut(Value) -> Value,
    read: impl AsyncFn(&'static str) -> Rows,
    expire_operation: impl AsyncFn(String),
    revoke_owner: impl AsyncFn(),
) {
    // 1. Call with quotes, nested object, list, 0.5, emoji, and integer > 2^53.
    let rich_arguments = json!({
        "quote": "say \"hello\" \\ world",
        "nested": {"flag": true, "empty": null},
        "list": [1, "two", {"three": 3}],
        "half": 0.5,
        "emoji": "🚀🎉",
        "bigInt": 9_007_199_254_740_993_i64,
    });
    let pending = evaluate_write(rich_arguments).await;
    assert_eq!(pending.get("result"), Some(&json!("pending")), "{pending}");
    let approval_id = required_str(&pending, "/approvalId").to_owned();
    let operation_id = required_str(&pending, "/operationId").to_owned();
    let stored_opt = stored_arguments(&read, &operation_id).await;
    assert!(
        stored_opt.is_some(),
        "missing stored canonical_invocation_json"
    );
    let stored = stored_opt.unwrap_or_default();
    assert!(stored.contains("9007199254740993"), "{stored}");
    assert!(stored.contains("🚀🎉"), "{stored}");
    let total = required_u64(stored.len());
    let emoji_pos = stored.find('🚀');
    assert!(emoji_pos.is_some(), "emoji missing in {stored}");
    let emoji_offset = required_u64(emoji_pos.unwrap_or_default());

    // Exact character-for-character read before decision.
    assert_eq!(
        owner_call(read_args(&approval_id, 0)).await,
        json!({
            "result": "toolArguments",
            "arguments": {
                "kind": "part",
                "text": stored,
                "fromByte": 0,
                "nextByte": null,
                "totalBytes": total,
            }
        })
    );

    // `listMcpToolApprovals` with `waiting` shows the pending approval.
    let waiting_before = owner_call(list_approvals("waiting", None, 50)).await;
    assert_eq!(
        waiting_before.get("result"),
        Some(&json!("approvals")),
        "{waiting_before}"
    );
    assert_eq!(
        waiting_before.pointer("/approvals/0/approvalId"),
        Some(&json!(approval_id)),
        "{waiting_before}"
    );
    assert_eq!(waiting_before.get("next"), Some(&Value::Null));

    // Wrong positions (exact end, past end, inside 4-byte emoji) are refused
    // without revealing anything about the stored text.
    for bad_offset in [total, total + 1, emoji_offset + 1, emoji_offset + 2] {
        let reply = owner_call(read_args(&approval_id, bad_offset)).await;
        assert_eq!(reply, refused("invalidPosition"), "offset {bad_offset}");
    }

    // Unknown approval -> notFound.
    assert_eq!(
        owner_call(read_args(UNKNOWN_APPROVAL, 0)).await,
        refused("notFound")
    );

    // Another person (not permitted in this workspace) gets notPermitted even
    // when passing an out-of-range or mid-character position.
    for offset in [0, total, emoji_offset + 1] {
        assert_eq!(
            outsider_call(read_args(&approval_id, offset)).await,
            refused("notPermitted"),
            "outsider offset {offset}"
        );
    }

    // Approve the call, then confirm arguments are still read back identically.
    let decided = owner_call(json!({
        "operation": "decideMcpToolApproval",
        "operationId": DECIDE_OPERATION,
        "approvalId": approval_id,
        "decision": "approve",
    }))
    .await;
    assert_eq!(decided.get("result"), Some(&json!("approval")), "{decided}");
    assert_eq!(
        decided.pointer("/approval/state"),
        Some(&json!("approved")),
        "{decided}"
    );
    // After decision: gone from `waiting`, still present in `all`.
    let waiting_after = owner_call(list_approvals("waiting", None, 50)).await;
    assert_eq!(
        waiting_after,
        json!({"result": "approvals", "approvals": [], "next": null})
    );
    let all_after = owner_call(list_approvals("all", None, 50)).await;
    assert_eq!(
        all_after.get("result"),
        Some(&json!("approvals")),
        "{all_after}"
    );
    assert_eq!(
        all_after.pointer("/approvals/0/approvalId"),
        Some(&json!(approval_id)),
        "{all_after}"
    );
    assert_eq!(
        all_after.pointer("/approvals/0/state"),
        Some(&json!("approved")),
        "{all_after}"
    );
    assert_eq!(all_after.get("next"), Some(&Value::Null));
    assert_eq!(
        owner_call(read_args(&approval_id, 0)).await,
        json!({
            "result": "toolArguments",
            "arguments": {
                "kind": "part",
                "text": stored,
                "fromByte": 0,
                "nextByte": null,
                "totalBytes": total,
            }
        })
    );

    // NULL canonical_invocation_json gives `expired` (even for non-zero offset).
    expire_operation(operation_id).await;
    for offset in [0, 10] {
        assert_eq!(
            owner_call(read_args(&approval_id, offset)).await,
            json!({"result": "toolArguments", "arguments": {"kind": "expired"}}),
            "expired offset {offset}"
        );
    }

    // 2. Multi-part call (> 128 KiB, with 4-byte emoji straddling the boundary).
    let prefix = "a".repeat(MCP_TOOL_ARGUMENTS_PART_MAX_BYTES - 10);
    let large_payload = format!("{prefix}🚀🎉🚀🎉{}", "z".repeat(4096));
    let pending_large = evaluate_write(json!({"payload": large_payload})).await;
    assert_eq!(
        pending_large.get("result"),
        Some(&json!("pending")),
        "{pending_large}"
    );
    let large_approval = required_str(&pending_large, "/approvalId").to_owned();
    let large_operation = required_str(&pending_large, "/operationId").to_owned();
    let large_stored_opt = stored_arguments(&read, &large_operation).await;
    assert!(
        large_stored_opt.is_some(),
        "missing large canonical_invocation_json"
    );
    let large_stored = large_stored_opt.unwrap_or_default();
    let large_total = required_u64(large_stored.len());
    assert!(large_stored.len() > MCP_TOOL_ARGUMENTS_PART_MAX_BYTES);

    let mut cursor = 0_u64;
    let mut joined = String::with_capacity(large_stored.len());
    let mut part_count = 0_usize;
    let mut second_offset = None;
    loop {
        let reply = owner_call(read_args(&large_approval, cursor)).await;
        assert_eq!(
            reply.get("result"),
            Some(&json!("toolArguments")),
            "{reply}"
        );
        assert_eq!(
            reply.pointer("/arguments/kind"),
            Some(&json!("part")),
            "{reply}"
        );
        assert_eq!(
            reply.pointer("/arguments/fromByte").and_then(Value::as_u64),
            Some(cursor),
            "{reply}"
        );
        assert_eq!(
            reply
                .pointer("/arguments/totalBytes")
                .and_then(Value::as_u64),
            Some(large_total),
            "{reply}"
        );
        let text = required_str(&reply, "/arguments/text");
        assert!(!text.is_empty());
        assert!(text.len() <= MCP_TOOL_ARGUMENTS_PART_MAX_BYTES);
        joined.push_str(text);
        part_count += 1;
        match reply.pointer("/arguments/nextByte").and_then(Value::as_u64) {
            Some(next) => {
                assert!(next > cursor && next < large_total, "{reply}");
                if second_offset.is_none() {
                    second_offset = Some(next);
                }
                cursor = next;
            }
            None => {
                assert_eq!(reply.pointer("/arguments/nextByte"), Some(&Value::Null));
                break;
            }
        }
    }
    assert!(
        part_count >= 2,
        "expected multi-part read, got {part_count}"
    );
    assert_eq!(joined, large_stored);

    // Newest-first paging with `all` (limit 1) and `waiting` showing only the
    // second pending approval.
    let all_page_1 = owner_call(list_approvals("all", None, 1)).await;
    assert_eq!(
        all_page_1.pointer("/approvals/0/approvalId"),
        Some(&json!(large_approval)),
        "{all_page_1}"
    );
    assert_eq!(all_page_1.get("next"), Some(&json!(large_approval)));
    let all_page_2 = owner_call(list_approvals("all", Some(&large_approval), 1)).await;
    assert_eq!(
        all_page_2.pointer("/approvals/0/approvalId"),
        Some(&json!(approval_id)),
        "{all_page_2}"
    );
    assert_eq!(all_page_2.get("next"), Some(&Value::Null));
    let waiting_only_second = owner_call(list_approvals("waiting", None, 50)).await;
    assert_eq!(
        waiting_only_second.pointer("/approvals/0/approvalId"),
        Some(&json!(large_approval)),
        "{waiting_only_second}"
    );
    assert_eq!(
        waiting_only_second
            .get("approvals")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "{waiting_only_second}"
    );
    assert_eq!(waiting_only_second.get("next"), Some(&Value::Null));

    // 3. Person loses permission between part 1 and part 2 -> refused at part 2.
    let part1 = owner_call(read_args(&large_approval, 0)).await;
    let next_opt = part1.pointer("/arguments/nextByte").and_then(Value::as_u64);
    assert!(next_opt.is_some(), "missing nextByte after part 1: {part1}");
    let next_after_part1 = next_opt.unwrap_or_default();
    assert_eq!(Some(next_after_part1), second_offset);
    revoke_owner().await;
    assert_eq!(
        owner_call(read_args(&large_approval, next_after_part1)).await,
        refused("notPermitted")
    );
}
