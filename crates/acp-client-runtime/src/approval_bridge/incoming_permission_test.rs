//! Unit tests for `IncomingPermissionRequest`: raw preservation of
//! unreadable or lossy ACP permission fields and list entries.

use approval_request_protocol::{
    APPROVAL_OFFER_MAX_BYTES, Attachment, AttachmentKind, Location, ProposedChange,
    ToolRequestOffer,
};
use serde_json::{Value, json};
use switchboard_approval_ports::{ProviderAskOffer, UncarriableAsk};

use super::IncomingPermissionRequest;
use crate::approval_bridge::translate_incoming_permission_request;

fn base_options() -> Value {
    json!([
        {"optionId": "allow", "name": "Allow once", "kind": "allow_once"}
    ])
}

fn translate_raw(tool_call: Value) -> Result<ToolRequestOffer, UncarriableAsk> {
    let raw = json!({
        "sessionId": "s-raw",
        "toolCall": tool_call,
        "options": base_options(),
    });
    let incoming =
        IncomingPermissionRequest::parse_raw(&raw).map_err(|_| UncarriableAsk::UnprovedSession)?;
    let (offer, _) = translate_incoming_permission_request(&incoming)?;
    match offer {
        ProviderAskOffer::ToolRequest { offer } => Ok(offer),
        ProviderAskOffer::ProviderApproval { .. } | ProviderAskOffer::ProviderQuestion { .. } => {
            Err(UncarriableAsk::UnprovedTool)
        }
    }
}

#[test]
fn diff_without_new_text_keeps_readable_change_and_shows_raw_entry() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-1",
        "title": "Edit files",
        "kind": "edit",
        "content": [
            {"type": "diff", "path": "/good", "oldText": "a", "newText": "b"},
            {"type": "diff", "path": "/etc/hosts", "oldText": "a"}
        ]
    }))
    .expect("offer");

    assert_eq!(
        offer.changes(),
        &[ProposedChange {
            path: "/good".to_owned(),
            old_text: Some("a".to_owned()),
            new_text: "b".to_owned(),
        }]
    );
    assert_eq!(offer.texts().len(), 1);
    let raw_entry: Value = serde_json::from_str(&offer.texts()[0]).expect("valid json");
    assert_eq!(
        raw_entry,
        json!({"type": "diff", "path": "/etc/hosts", "oldText": "a"})
    );
}

#[test]
fn diff_with_non_string_old_text_keeps_readable_change_and_shows_raw_entry() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-lossy-diff",
        "title": "Edit files",
        "kind": "edit",
        "content": [
            {"type": "diff", "path": "/num", "oldText": 123, "newText": "after"},
            {"type": "diff", "path": "/arr", "oldText": ["HIDDEN"], "newText": "after"}
        ]
    }))
    .expect("offer");

    assert_eq!(offer.changes().len(), 2);
    assert_eq!(offer.changes()[0].path, "/num");
    assert_eq!(offer.changes()[0].old_text, None);
    assert_eq!(offer.changes()[1].path, "/arr");
    assert_eq!(offer.changes()[1].old_text, None);

    assert_eq!(offer.texts().len(), 2);
    let first: Value = serde_json::from_str(&offer.texts()[0]).expect("json");
    let second: Value = serde_json::from_str(&offer.texts()[1]).expect("json");
    assert_eq!(
        first,
        json!({"type": "diff", "path": "/num", "oldText": 123, "newText": "after"})
    );
    assert_eq!(
        second,
        json!({"type": "diff", "path": "/arr", "oldText": ["HIDDEN"], "newText": "after"})
    );
}

#[test]
fn unknown_content_and_block_types_stand_after_readable_texts_in_order() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-unknown",
        "title": "Run patch",
        "kind": "edit",
        "content": [
            {"type": "diff", "path": "/good", "newText": "ok"},
            {"type": "content", "content": {"type": "text", "text": "Readable note"}},
            {"type": "patch", "patch": "HIDDEN-1"},
            {"type": "content", "content": {"type": "video", "data": "HIDDEN-2"}}
        ]
    }))
    .expect("offer");

    assert_eq!(
        offer.changes(),
        &[ProposedChange {
            path: "/good".to_owned(),
            old_text: None,
            new_text: "ok".to_owned(),
        }]
    );
    assert_eq!(offer.texts().len(), 3);
    assert_eq!(offer.texts()[0], "Readable note");
    assert_eq!(
        serde_json::from_str::<Value>(&offer.texts()[1]).expect("json"),
        json!({"type": "patch", "patch": "HIDDEN-1"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&offer.texts()[2]).expect("json"),
        json!({"type": "content", "content": {"type": "video", "data": "HIDDEN-2"}})
    );
}

#[test]
fn broken_location_and_bad_line_preserve_readable_location_and_show_raw() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-loc",
        "title": "Inspect files",
        "kind": "read",
        "locations": [
            {"path": "/good.rs", "line": 7},
            {"line": 99},
            {"path": "/bad-line.rs", "line": "HIDDEN"}
        ]
    }))
    .expect("offer");

    assert_eq!(
        offer.locations(),
        &[
            Location {
                path: "/good.rs".to_owned(),
                line: Some(7),
            },
            Location {
                path: "/bad-line.rs".to_owned(),
                line: None,
            },
        ]
    );
    assert_eq!(offer.texts().len(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&offer.texts()[0]).expect("json"),
        json!({"line": 99})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&offer.texts()[1]).expect("json"),
        json!({"path": "/bad-line.rs", "line": "HIDDEN"})
    );
}

#[test]
fn unreadable_scalar_fields_and_non_array_lists_appear_wrapped_in_texts() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-scalars",
        "title": 42,
        "name": 5,
        "kind": "HIDDEN-KIND",
        "content": {"type": "diff", "path": "/HIDDEN", "newText": "HIDDEN-TEXT"},
        "locations": "HIDDEN-LOC"
    }))
    .expect("offer");

    let parsed: Vec<Value> = offer
        .texts()
        .iter()
        .map(|entry| serde_json::from_str::<Value>(entry).expect("json"))
        .collect();
    assert_eq!(
        parsed,
        vec![
            json!({"title": 42}),
            json!({"name": 5}),
            json!({"kind": "HIDDEN-KIND"}),
            json!({"content": {"type": "diff", "path": "/HIDDEN", "newText": "HIDDEN-TEXT"}}),
            json!({"locations": "HIDDEN-LOC"}),
        ]
    );
}

#[test]
fn completely_read_entries_never_appear_raw_and_terminal_id_is_stripped() {
    let clean = translate_raw(json!({
        "toolCallId": "tc-clean",
        "title": "Normal call",
        "name": "bash",
        "kind": "execute",
        "content": [
            {"type": "diff", "path": "/a", "oldText": null, "newText": "b"},
            {"type": "diff", "path": "/c", "oldText": "x", "newText": "y"},
            {
                "type": "content",
                "content": {
                    "type": "text",
                    "text": "plain text",
                    "annotations": {"priority": 1.0}
                }
            },
            {
                "type": "content",
                "content": {
                    "type": "resource_link",
                    "uri": "file:///doc.md",
                    "name": "doc.md",
                    "_meta": {"trace": "ignored"}
                }
            },
            {"type": "terminal", "terminalId": "LOCAL-TERM-1"}
        ],
        "locations": [{"path": "/a", "line": 3}]
    }))
    .expect("clean offer");

    assert_eq!(clean.texts(), &["plain text".to_owned()]);
    assert_eq!(
        clean.attachments(),
        &[
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("doc.md (file:///doc.md)".to_owned()),
                size: None,
            },
            Attachment {
                kind: AttachmentKind::Terminal,
                name: None,
                size: None,
            },
        ]
    );
    let clean_json = serde_json::to_string(&clean).expect("serialize");
    assert!(!clean_json.contains("LOCAL-TERM-1"), "{clean_json}");

    // Terminal with an extra field appears raw in texts, but without terminalId.
    let extra_terminal = translate_raw(json!({
        "toolCallId": "tc-term-extra",
        "title": "Run terminal",
        "kind": "execute",
        "content": [
            {"type": "terminal", "terminalId": "SECRET-TERM-99", "extra": "HIDDEN"}
        ]
    }))
    .expect("extra terminal offer");

    assert_eq!(extra_terminal.texts().len(), 1);
    assert!(
        !extra_terminal.texts()[0].contains("SECRET-TERM-99")
            && !extra_terminal.texts()[0].contains("terminalId"),
        "terminalId must be stripped from raw entries: {}",
        extra_terminal.texts()[0]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&extra_terminal.texts()[0]).expect("json"),
        json!({"type": "terminal", "extra": "HIDDEN"})
    );
}

#[test]
fn unreadable_parts_count_toward_approval_offer_size_limit() {
    let huge = "x".repeat(APPROVAL_OFFER_MAX_BYTES + 128);
    let err = translate_raw(json!({
        "toolCallId": "tc-huge-raw",
        "title": "Huge raw",
        "kind": "other",
        "content": [
            {"type": "patch", "patch": huge}
        ]
    }))
    .expect_err("huge unreadable entry must trigger TooLarge");

    assert!(
        matches!(
            err,
            UncarriableAsk::TooLarge { bytes, maximum }
                if bytes > APPROVAL_OFFER_MAX_BYTES && maximum == APPROVAL_OFFER_MAX_BYTES
        ),
        "got {err:?}"
    );
}
