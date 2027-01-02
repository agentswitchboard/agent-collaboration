use super::*;

fn notice(action: Value) -> Value {
    json!({"method":COMPLETED,"params":{"threadId":"a","turnId":"b","reviewId":"r","startedAtMs":12,
        "review":{"status":"denied","rationale":"outside project","extra":true},"extra":1,"action":action}})
}

#[test]
fn denied_action_preserves_identity_reason_and_exact_one_request_choices() {
    let input = notice(
        json!({"type":"command","source":"unifiedExec","command":"pwd","cwd":"/work","extra":false}),
    );
    let denied = parse_denied_review(&input).unwrap();
    let offer = denied.to_approval_offer(&input["params"]).unwrap();
    assert_eq!(offer.kind(), ToolKind::Execute);
    assert!(
        offer
            .texts()
            .iter()
            .any(|text| text == "Reason: outside project")
    );
    assert_eq!(offer.locations()[0].path, "/work");
    let options = offer.options().as_slice();
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].effect, OptionEffect::Allow);
    assert_eq!(options[1].effect, OptionEffect::Decline);
    assert!(
        options
            .iter()
            .all(|option| matches!(option.lasts, OptionLifetime::ThisRequest {}))
    );
    assert_eq!(
        denied.to_assessment_event(),
        json!({"id":"r","turn_id":"b","status":"denied","rationale":"outside project","started_at_ms":12,"completed_at_ms":12,"decision_source":"agent","action":{"type":"command","source":"unified_exec","command":"pwd","cwd":"/work"}})
    );
}

#[test]
fn translates_remaining_action_variants_and_legacy_permission_paths() {
    for (action, expected) in [
        (
            json!({"type":"execve","program":"pwd","source":"shell","argv":[],"cwd":"/"}),
            json!({"type":"execve","program":"pwd","source":"shell","argv":[],"cwd":"/"}),
        ),
        (
            json!({"type":"writeStdin","approvalId":"a","processId":"p","stdin":"s","cwd":"/"}),
            json!({"type":"write_stdin","approval_id":"a","process_id":"p","stdin":"s","cwd":"file:///"}),
        ),
        (
            json!({"type":"applyPatch","files":["a"],"cwd":"/"}),
            json!({"type":"apply_patch","files":["a"],"cwd":"/"}),
        ),
        (
            json!({"type":"networkAccess","target":"a","host":"b","protocol":"socks5Tcp","port":80}),
            json!({"type":"network_access","target":"a","host":"b","protocol":"socks5_tcp","port":80}),
        ),
        (
            json!({"type":"mcpToolCall","server":"s","toolName":"t"}),
            json!({"type":"mcp_tool_call","server":"s","tool_name":"t","connector_id":null,"connector_name":null,"tool_title":null}),
        ),
        (
            json!({"type":"requestPermissions","permissions":{"fileSystem":{"write":["/out"],"read":["/in"],"globScanMaxDepth":2},"extra":1}}),
            json!({"type":"request_permissions","reason":null,"permissions":{"file_system":{"entries":[{"path":{"type":"path","path":"/in"},"access":"read"},{"path":{"type":"path","path":"/out"},"access":"write"}],"glob_scan_max_depth":2}}}),
        ),
    ] {
        assert_eq!(
            parse_denied_review(&notice(action))
                .unwrap()
                .to_assessment_event()["action"],
            expected
        );
    }
}

#[test]
fn write_stdin_encodes_only_the_assessment_working_directory() {
    for (cwd, uri) in [
        ("/tmp/my work/dir", "file:///tmp/my%20work/dir"),
        ("/tmp/#100%", "file:///tmp/%23100%25"),
        (
            "file:///tmp/already%20encoded",
            "file:///tmp/already%20encoded",
        ),
    ] {
        let input = notice(
            json!({"type":"writeStdin","approvalId":"a","processId":"p","stdin":"s","cwd":cwd}),
        );
        let denied = parse_denied_review(&input).unwrap();
        let offer = denied.to_approval_offer(&input["params"]).unwrap();
        assert_eq!(offer.locations()[0].path, cwd);
        assert!(offer.texts().iter().any(|text| text.contains(cwd)));
        assert_eq!(denied.to_assessment_event()["action"]["cwd"], uri);
    }
}

#[test]
fn only_well_formed_denials_can_be_offered() {
    let message = notice(json!({"type":"applyPatch","cwd":"/","files":["a"]}));
    for status in ["timedOut", "aborted", "inProgress", "approved", "future"] {
        let mut other = message.clone();
        other["params"]["review"]["status"] = json!(status);
        assert!(parse_denied_review(&other).is_none());
    }
    for key in ["threadId", "turnId", "action", "reviewId"] {
        let mut other = message.clone();
        other["params"].as_object_mut().unwrap().remove(key);
        assert!(parse_denied_review(&other).is_none());
    }
    for action in [
        json!({"type":"writeStdin","approvalId":"a","processId":"p","stdin":"s","cwd":"relative/dir"}),
        json!({"type":"writeStdin","approvalId":"a","processId":"p","stdin":"s","cwd":""}),
        json!({"type":"future"}),
        json!({"type":"command"}),
        json!({}),
    ] {
        assert!(parse_denied_review(&notice(action)).is_none());
    }
}
