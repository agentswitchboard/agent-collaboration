//! Verifies `codex-router central approvals read` displays a full
//! `ProviderToolRequest` (tool name, long command, unlisted arguments, diff,
//! locations, attachments, and options) both as plain text and `--json`.

use central_link_protocol::{
    DataFrame, LinkFrame, MacCallKind,
    approval_rpc::{ApprovalHolderTarget, RegisterRunReply},
};
use central_person_link_client::approvals::{ApprovalReadReply, ApprovalRequestId};
use collaboration_central_conformance::{
    approval_link_scenarios::{
        ROUTER_RUN, announce_mac_calls, raise, receive_frame, register_run, require_receipt,
    },
    approval_provider_scenarios::create_bound,
};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use serde_json::json;

use super::{ApprovalExit, Fixture, capture};

#[tokio::test]
async fn central_approvals_read_prints_full_tool_request_without_clipping() {
    let fixture = Fixture::start().await;
    let target = ApprovalHolderTarget {
        organization_id: fixture.central.organization_id.clone(),
        machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
        enrollment_id: fixture.central.enrollment_id.clone(),
        router_run: ROUTER_RUN.parse().unwrap(),
    };
    let mut holder = fixture.central.connect().await.unwrap();
    assert!(matches!(
        receive_frame(&mut holder).await.unwrap(),
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    announce_mac_calls(&mut holder, vec![MacCallKind::DeliverEnding])
        .await
        .unwrap();
    assert_eq!(
        register_run(&mut holder, &target.organization_id, &target.router_run)
            .await
            .unwrap(),
        RegisterRunReply::Registered {}
    );
    let (session, _) = create_bound(&mut holder, &target.organization_id, 1, None)
        .await
        .unwrap();

    let long_cmd = format!("echo {}", "y".repeat(4_995));
    let request_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000c101".parse().unwrap();
    let offer_json = json!({
        "title": long_cmd,
        "tool": "run_command",
        "kind": "execute",
        "input": {
            "kind": "reported",
            "json": serde_json::to_string(&json!({
                "CommandLine": long_cmd,
                "IsDaemon": false,
                "scale": 0.5
            })).unwrap()
        },
        "changes": [{
            "path": "/tmp/a.txt",
            "oldText": "before",
            "newText": "after"
        }],
        "texts": ["Check the command"],
        "locations": [{"path": "/tmp/a.txt", "line": 12}],
        "attachments": [{"kind": "resource", "name": "spec.md", "size": 64}],
        "options": [
            {"id": 1, "label": "Allow once", "effect": "allow", "lasts": {"kind": "thisRequest"}},
            {"id": 2, "label": "Decline", "effect": "decline", "lasts": {"kind": "thisRequest"}}
        ]
    });
    let req = serde_json::from_value(json!({
        "kind": "providerToolRequest",
        "requestId": request_id,
        "holder": {
            "sessionId": session,
            "routerRun": target.router_run
        },
        "offer": offer_json
    }))
    .unwrap();
    require_receipt(
        raise(&mut holder, &target.organization_id, req)
            .await
            .unwrap(),
    )
    .unwrap();

    let mut client = fixture.signin.client();
    let read_text = capture(&fixture, &mut client, &["read", request_id.as_str()]).await;
    assert_eq!(read_text.status, ApprovalExit::Success);
    let out = read_text.text();
    assert!(out.contains("Tool run_command (execute)"), "out: {out}");
    assert!(
        out.contains(&long_cmd),
        "5,000-char command must not be clipped"
    );
    assert!(out.contains("\"IsDaemon\":false"), "unlisted arg missing");
    assert!(out.contains("Change /tmp/a.txt"), "diff missing");
    assert!(out.contains("Location /tmp/a.txt:12"), "location missing");
    assert!(
        out.contains("Attachment resource spec.md (64 bytes)"),
        "attachment missing"
    );

    let read_json = capture(
        &fixture,
        &mut client,
        &["read", request_id.as_str(), "--json"],
    )
    .await;
    assert_eq!(read_json.status, ApprovalExit::Success);
    let ApprovalReadReply::Request { view } = read_json.json() else {
        panic!("expected Request reply");
    };
    let expected_offer = serde_json::from_value(offer_json).unwrap();
    assert_eq!(view.provider_tool_request_offer(), Some(&expected_offer));

    // Control (U+009B), bidi override (U+202E), Hangul filler (U+3164), accents,
    // quotes, and backslashes in Reported input all follow `str::escape_debug()`
    // between JSON delimiters `"`, `'`, and `\`.
    let tricky_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000c102".parse().unwrap();
    let tricky_input = serde_json::to_string(&json!({
        "cmd": "café 's' \u{202E}txt.hs\u{009B}31m\u{3164} path\\file"
    }))
    .unwrap();
    let tricky_offer = json!({
        "title": "Check escaping",
        "tool": "run_command",
        "kind": "execute",
        "input": {"kind": "reported", "json": tricky_input},
        "changes": [],
        "texts": [],
        "locations": [],
        "attachments": [],
        "options": [
            {"id": 1, "label": "Allow", "effect": "allow", "lasts": {"kind": "thisRequest"}}
        ]
    });
    let tricky_req = serde_json::from_value(json!({
        "kind": "providerToolRequest",
        "requestId": tricky_id,
        "holder": {"sessionId": session, "routerRun": target.router_run},
        "offer": tricky_offer
    }))
    .unwrap();
    require_receipt(
        raise(&mut holder, &target.organization_id, tricky_req)
            .await
            .unwrap(),
    )
    .unwrap();
    let escaped_text = capture(&fixture, &mut client, &["read", tricky_id.as_str()]).await;
    assert_eq!(escaped_text.status, ApprovalExit::Success);
    let escaped_out = escaped_text.text();
    assert!(
        !escaped_out.contains('\u{202E}')
            && !escaped_out.contains('\u{009B}')
            && !escaped_out.contains('\u{3164}'),
        "raw bidi/C1/filler characters must never reach terminal output: {escaped_out:?}"
    );
    let expected_input_line =
        r#"Input {"cmd":"café 's' \u{202e}txt.hs\u{9b}31m\u{3164} path\\file"}"#;
    assert!(
        escaped_out.contains(expected_input_line),
        "expected {expected_input_line:?} in {escaped_out:?}"
    );

    drop(client);
    fixture.close().await;
}

#[test]
fn escape_terminal_json_applies_escape_debug_between_json_delimiters() {
    let raw = "{\"k\":\"café 'a' \\\"b\\\" c\\\\d \u{202E}\u{009B}\u{3164}\"}";
    let escaped = super::escape_terminal_json(raw);
    assert_eq!(
        escaped,
        r#"{"k":"café 'a' \"b\" c\\d \u{202e}\u{9b}\u{3164}"}"#
    );
}
