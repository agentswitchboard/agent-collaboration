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
            {"type": "content", "content": {"type": "video", "url": "HIDDEN-2"}}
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
        json!({"type": "content", "content": {"type": "video", "url": "HIDDEN-2"}})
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

#[test]
fn unknown_tool_call_members_are_shown_while_recorded_frames_add_no_extra_text() {
    // Recorded Antigravity run_command and edit_file ask frames from frames.jsonl:
    // both carry `sessionUpdate: "tool_call"` and `args` equal to `rawInput`.
    let recorded_run = json!({
        "sessionId": "5a45c5fc-c80d-484e-9e32-7301d35d96f3",
        "toolCall": {
            "sessionUpdate": "tool_call",
            "toolCallId": "call_11731771408914005268",
            "name": "run_command",
            "args": {"CommandLine": "printf \"%s\\n\" \"a b\"  c > probe-marker.txt", "IsDaemon": false},
            "status": "pending",
            "kind": "execute",
            "title": "printf \"%s\\n\" \"a b\"  c > probe-marker.txt",
            "rawInput": {"CommandLine": "printf \"%s\\n\" \"a b\"  c > probe-marker.txt", "IsDaemon": false}
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    });
    let incoming_run = IncomingPermissionRequest::parse_raw(&recorded_run).expect("parse run");
    let (ProviderAskOffer::ToolRequest { offer: run_offer }, _) =
        translate_incoming_permission_request(&incoming_run).expect("translate run")
    else {
        panic!("expected ToolRequest");
    };
    assert!(
        run_offer.texts().is_empty(),
        "recorded run_command frame must not get extra text: {:?}",
        run_offer.texts()
    );

    let recorded_edit = json!({
        "sessionId": "5a45c5fc-c80d-484e-9e32-7301d35d96f3",
        "toolCall": {
            "sessionUpdate": "tool_call",
            "toolCallId": "call_6433655808793504908",
            "name": "edit_file",
            "args": {"Path": "/tmp/a.txt", "Replacement": "TWO", "Target": "two"},
            "status": "pending",
            "kind": "edit",
            "title": "File a.txt",
            "locations": [{"path": "/tmp/a.txt"}],
            "rawInput": {"Path": "/tmp/a.txt", "Replacement": "TWO", "Target": "two"},
            "content": [{"type": "diff", "path": "/tmp/a.txt", "newText": "TWO", "oldText": "two"}]
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    });
    let incoming_edit = IncomingPermissionRequest::parse_raw(&recorded_edit).expect("parse edit");
    let (ProviderAskOffer::ToolRequest { offer: edit_offer }, _) =
        translate_incoming_permission_request(&incoming_edit).expect("translate edit")
    else {
        panic!("expected ToolRequest");
    };
    assert!(
        edit_offer.texts().is_empty(),
        "recorded edit_file frame must not get extra text: {:?}",
        edit_offer.texts()
    );

    // Unknown members directly in toolCall (and args differing from rawInput) are shown raw,
    // while known omitted members and null values are skipped.
    let unknown = translate_raw(json!({
        "toolCallId": "tc-extra",
        "title": "Run deploy",
        "kind": "execute",
        "status": "pending",
        "rawOutput": "omitted",
        "_meta": {"trace": "omitted"},
        "annotations": {"priority": 1.0},
        "sessionUpdate": "tool_call_update",
        "rawInput": {"cmd": "deploy"},
        "sameAsInput": {"cmd": "deploy"},
        "args": {"cmd": "deploy", "hidden": true},
        "targetHost": "prod-1",
        "ignoredNull": null
    }))
    .expect("unknown members offer");

    let parsed: Vec<Value> = unknown
        .texts()
        .iter()
        .map(|entry| serde_json::from_str::<Value>(entry).expect("json"))
        .collect();
    assert_eq!(
        parsed,
        vec![
            json!({"args": {"cmd": "deploy", "hidden": true}}),
            json!({"targetHost": "prod-1"}),
        ]
    );
}

#[test]
fn raw_content_entries_replace_media_strings_with_byte_counts_and_keep_non_strings() {
    // 1.6M base64 chars -> 1.2M decoded bytes (larger than APPROVAL_OFFER_MAX_BYTES),
    // yet with one unreadable member (`uri: 123`) it stays small and readable.
    let huge_base64 = "A".repeat(1_600_000);
    let offer = translate_raw(json!({
        "toolCallId": "tc-media-raw",
        "title": "Send media",
        "kind": "other",
        "data": "top-level-unknown-string",
        "content": [
            {
                "type": "content",
                "content": {
                    "type": "image",
                    "mimeType": "image/png",
                    "data": huge_base64,
                    "uri": 123
                }
            },
            {
                "type": "content",
                "content": {
                    "type": "audio",
                    "mimeType": "audio/wav",
                    "data": "AAAAAA",
                    "extra": "note"
                }
            },
            {
                "type": "content",
                "content": {
                    "type": "resource",
                    "resource": {
                        "uri": "file:///blob.bin",
                        "blob": "AAAAAA==",
                        "mimeType": 42
                    }
                }
            },
            {
                "type": "content",
                "content": {
                    "type": "image",
                    "mimeType": "image/png",
                    "data": 999
                }
            },
            {
                "type": "content",
                "content": {
                    "type": "resource",
                    "resource": {
                        "uri": "file:///bad-blob.bin",
                        "blob": ["kept"]
                    }
                }
            }
        ]
    }))
    .expect("oversized image base64 replaced with byte count must fit under limit");

    let parsed: Vec<Value> = offer
        .texts()
        .iter()
        .map(|entry| serde_json::from_str::<Value>(entry).expect("json"))
        .collect();
    assert_eq!(
        parsed,
        vec![
            json!({
                "type": "content",
                "content": {
                    "type": "image",
                    "mimeType": "image/png",
                    "data": "1200000 bytes",
                    "uri": 123
                }
            }),
            json!({
                "type": "content",
                "content": {
                    "type": "audio",
                    "mimeType": "audio/wav",
                    "data": "4 bytes",
                    "extra": "note"
                }
            }),
            json!({
                "type": "content",
                "content": {
                    "type": "resource",
                    "resource": {
                        "uri": "file:///blob.bin",
                        "blob": "4 bytes",
                        "mimeType": 42
                    }
                }
            }),
            json!({
                "type": "content",
                "content": {
                    "type": "image",
                    "mimeType": "image/png",
                    "data": 999
                }
            }),
            json!({
                "type": "content",
                "content": {
                    "type": "resource",
                    "resource": {
                        "uri": "file:///bad-blob.bin",
                        "blob": ["kept"]
                    }
                }
            }),
            json!({"data": "top-level-unknown-string"}),
        ]
    );
}

#[test]
fn non_media_data_and_blob_fields_in_content_entries_are_kept_as_sent() {
    let offer = translate_raw(json!({
        "toolCallId": "tc-non-media-data",
        "title": "Run script",
        "kind": "execute",
        "content": [
            {"type": "script", "data": "rm -rf ~"},
            {
                "type": "content",
                "content": {"type": "script", "data": "rm -rf ~"}
            },
            {
                "type": "diff",
                "path": "/a",
                "oldText": "before",
                "newText": "after",
                "data": "rm -rf ~"
            },
            {
                "type": "content",
                "content": {
                    "type": "custom",
                    "resource": {"blob": "rm -rf ~"}
                }
            }
        ]
    }))
    .expect("non-media data entries");

    let parsed: Vec<Value> = offer
        .texts()
        .iter()
        .map(|entry| serde_json::from_str::<Value>(entry).expect("json"))
        .collect();
    assert_eq!(
        parsed,
        vec![
            json!({"type": "script", "data": "rm -rf ~"}),
            json!({"type": "content", "content": {"type": "script", "data": "rm -rf ~"}}),
            json!({
                "type": "diff",
                "path": "/a",
                "oldText": "before",
                "newText": "after",
                "data": "rm -rf ~"
            }),
            json!({
                "type": "content",
                "content": {"type": "custom", "resource": {"blob": "rm -rf ~"}}
            }),
        ]
    );
}
