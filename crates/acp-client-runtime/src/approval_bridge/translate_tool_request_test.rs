//! Whole-request tool approval translation tests: long commands, unlisted
//! arguments, diffs, locations, attachments, size bounds, and provider id
//! containment.

use agent_client_protocol::schema::v1::{
    AudioContent, BlobResourceContents, Content, ContentBlock, CreateElicitationRequest, Diff,
    EmbeddedResource, EmbeddedResourceResource, ImageContent, PermissionOption, PermissionOptionId,
    PermissionOptionKind, RequestPermissionRequest, ResourceLink, SessionId, Terminal, TextContent,
    TextResourceContents, ToolCallContent, ToolCallId, ToolCallLocation, ToolCallUpdate,
    ToolCallUpdateFields, ToolKind,
};
use approval_request_protocol::{
    APPROVAL_OFFER_MAX_BYTES, Attachment, AttachmentKind, Location, ProposedChange,
    QUESTION_OFFER_MAX_BYTES, ToolInput, ToolKind as OfferToolKind, ToolRequestOffer,
};
use serde_json::json;
use switchboard_approval_ports::{ProviderAskOffer, UncarriableAsk};

use crate::approval_bridge::{
    translate_extension_question_request, translate_form_request, translate_permission_request,
};

fn allow_once_option() -> Vec<PermissionOption> {
    vec![PermissionOption::new(
        PermissionOptionId::new("allow"),
        "Allow once",
        PermissionOptionKind::AllowOnce,
    )]
}

fn claude_bash_permission_request(command: &str) -> RequestPermissionRequest {
    RequestPermissionRequest::new(
        SessionId::new("s-bash"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-bash"),
            ToolCallUpdateFields::new()
                .title(command.to_owned())
                .kind(ToolKind::Execute)
                .raw_input(json!({"command": command})),
        ),
        allow_once_option(),
    )
}

fn translated_tool_request_offer(request: &RequestPermissionRequest) -> ToolRequestOffer {
    let (offer, _table) =
        translate_permission_request(request).expect("request within size budget is carriable");
    let ProviderAskOffer::ToolRequest { offer } = offer else {
        panic!("expected ToolRequest");
    };
    offer
}

#[test]
fn long_commands_diffs_unlisted_args_and_recorded_agy_frames_are_carried_whole() {
    // 1. 5,000-character command: carried character for character with zero clipping.
    let command = format!("echo {}", "y".repeat(4995));
    assert_eq!(command.chars().count(), 5_000);
    let offer = translated_tool_request_offer(&claude_bash_permission_request(&command));
    assert_eq!(offer.title(), command);
    assert_eq!(
        offer.input(),
        &ToolInput::Reported {
            json: serde_json::to_string(&json!({"command": command})).unwrap(),
        }
    );

    // 2. Recorded Antigravity run_command frame (unlisted CommandLine, IsDaemon, WaitMsBeforeAsync).
    let agy_cmd: RequestPermissionRequest = serde_json::from_value(json!({
        "sessionId": "5a45c5fc-c80d-484e-9e32-7301d35d96f3",
        "toolCall": {
            "toolCallId": "call_11731771408914005268",
            "name": "run_command",
            "status": "pending",
            "kind": "execute",
            "title": format!("printf \"%s\\n\" \"a b\"  c > probe-marker.txt && echo {}", "x".repeat(260)),
            "rawInput": {
                "CommandLine": format!("printf \"%s\\n\" \"a b\"  c > probe-marker.txt && echo {}", "x".repeat(260)),
                "IsDaemon": false,
                "NotificationTimeoutSeconds": 20,
                "WaitMsBeforeAsync": 500,
                "toolSummary": "Probe marker shell command"
            }
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    }))
    .expect("agy run_command frame");
    let agy_cmd_offer = translated_tool_request_offer(&agy_cmd);
    assert_eq!(agy_cmd_offer.tool(), Some("run_command"));
    assert_eq!(agy_cmd_offer.kind(), OfferToolKind::Execute);
    let ToolInput::Reported { json: raw_json } = agy_cmd_offer.input() else {
        panic!("expected reported input");
    };
    let parsed_input: serde_json::Value = serde_json::from_str(raw_json).unwrap();
    assert_eq!(
        parsed_input["CommandLine"].as_str().unwrap(),
        format!(
            "printf \"%s\\n\" \"a b\"  c > probe-marker.txt && echo {}",
            "x".repeat(260)
        )
    );
    assert_eq!(parsed_input["IsDaemon"], json!(false));
    assert_eq!(parsed_input["WaitMsBeforeAsync"], json!(500));

    // 3. Recorded Antigravity edit_file frame + 100 KiB diff, locations, list/object/0.5 args.
    let big_old = "old-line\n".repeat(6_000);
    let big_new = "new-line\n".repeat(6_000);
    assert!(big_old.len() + big_new.len() > 100 * 1024);
    let edit_req = RequestPermissionRequest::new(
        SessionId::new("s-edit"),
        ToolCallUpdate::new(
            ToolCallId::new("call_6433655808793504908"),
            ToolCallUpdateFields::new()
                .name("edit_file")
                .title("File a.txt")
                .kind(ToolKind::Edit)
                .locations(vec![ToolCallLocation::new("/tmp/a.txt").line(2)])
                .raw_input(json!({
                    "Path": "/tmp/a.txt",
                    "argv": ["rm", "-rf", "a b"],
                    "nested": {"flag": true, "scale": 0.5}
                }))
                .content(vec![
                    ToolCallContent::Diff(
                        Diff::new("/tmp/a.txt", big_new.clone()).old_text(big_old.clone()),
                    ),
                    ToolCallContent::Content(Content::new(ContentBlock::Image(
                        ImageContent::new("AAAA", "image/png").uri("file:///tmp/screen.png"),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::Audio(AudioContent::new(
                        "AAAA",
                        "audio/wav",
                    )))),
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("spec.md", "file:///tmp/spec.md").size(42),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::Resource(
                        EmbeddedResource::new(EmbeddedResourceResource::TextResourceContents(
                            TextResourceContents::new("hello", "file:///tmp/hello.txt"),
                        )),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::Resource(
                        EmbeddedResource::new(EmbeddedResourceResource::BlobResourceContents(
                            BlobResourceContents::new("AAAA", "file:///tmp/blob.bin"),
                        )),
                    ))),
                ]),
        ),
        allow_once_option(),
    );
    let edit_offer = translated_tool_request_offer(&edit_req);
    assert_eq!(edit_offer.tool(), Some("edit_file"));
    assert_eq!(
        edit_offer.changes(),
        &[ProposedChange {
            path: "/tmp/a.txt".to_owned(),
            old_text: Some(big_old),
            new_text: big_new,
        }]
    );
    assert_eq!(
        edit_offer.locations(),
        &[Location {
            path: "/tmp/a.txt".to_owned(),
            line: Some(2),
        }]
    );
    let ToolInput::Reported { json: edit_input } = edit_offer.input() else {
        panic!("expected reported input");
    };
    let edit_input_val: serde_json::Value = serde_json::from_str(edit_input).unwrap();
    assert_eq!(edit_input_val["argv"], json!(["rm", "-rf", "a b"]));
    assert_eq!(edit_input_val["nested"]["scale"], json!(0.5));
    assert_eq!(edit_offer.texts(), &["hello".to_owned()]);
    assert_eq!(
        edit_offer.attachments(),
        &[
            Attachment {
                kind: AttachmentKind::Image,
                name: Some("file:///tmp/screen.png".to_owned()),
                size: Some(3),
            },
            Attachment {
                kind: AttachmentKind::Audio,
                name: Some("audio/wav".to_owned()),
                size: Some(3),
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("spec.md (file:///tmp/spec.md)".to_owned()),
                size: Some(42),
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("file:///tmp/hello.txt".to_owned()),
                size: Some(5),
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("file:///tmp/blob.bin".to_owned()),
                size: Some(3),
            },
        ]
    );

    // 4. Missing raw_input becomes ToolInput::NotReported.
    let no_input_req = RequestPermissionRequest::new(
        SessionId::new("s-cursor"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-no-input"),
            ToolCallUpdateFields::new().title("Unknown tool"),
        ),
        allow_once_option(),
    );
    assert_eq!(
        translated_tool_request_offer(&no_input_req).input(),
        &ToolInput::NotReported {}
    );
}

#[test]
fn oversized_permission_and_question_return_too_large_instead_of_clipping() {
    let huge = "z".repeat(APPROVAL_OFFER_MAX_BYTES + 100);
    let err = translate_permission_request(&claude_bash_permission_request(&huge))
        .expect_err("over APPROVAL_OFFER_MAX_BYTES must return TooLarge");
    assert!(
        matches!(
            err,
            UncarriableAsk::TooLarge { bytes, maximum }
                if bytes > APPROVAL_OFFER_MAX_BYTES && maximum == APPROVAL_OFFER_MAX_BYTES
        ),
        "got {err:?}"
    );

    // Questions with labels > 200 and prompts > 2,000 fit within QUESTION_OFFER_MAX_BYTES.
    let long_label_wire = crate::test_behavior::decode_test_question(json!({
        "toolCallId": "tool-q-long",
        "title": "p".repeat(2_500),
        "questions": [{
            "id": "q1",
            "prompt": "l".repeat(300),
            "options": [{"id": "o1", "label": "o".repeat(250)}],
            "allowMultiple": false
        }]
    }))
    .expect("wire");
    let (q_offer, _) = translate_extension_question_request(&long_label_wire).expect("fits");
    let ProviderAskOffer::ProviderQuestion { offer: q_offer } = q_offer else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(q_offer.prompt().as_str().len(), 2_500);

    // Over QUESTION_OFFER_MAX_BYTES returns TooLarge.
    let huge_question_wire = crate::test_behavior::decode_test_question(json!({
        "toolCallId": "tool-q-huge",
        "title": "q".repeat(QUESTION_OFFER_MAX_BYTES + 100),
        "questions": [{
            "id": "q1",
            "prompt": "Pick one",
            "options": [{"id": "o1", "label": "Yes"}],
            "allowMultiple": false
        }]
    }))
    .expect("wire");
    let q_err = translate_extension_question_request(&huge_question_wire)
        .err()
        .expect("over QUESTION_OFFER_MAX_BYTES must return TooLarge");
    assert!(
        matches!(
            q_err,
            UncarriableAsk::TooLarge { bytes, maximum }
                if bytes > QUESTION_OFFER_MAX_BYTES && maximum == QUESTION_OFFER_MAX_BYTES
        ),
        "got {q_err:?}"
    );

    let huge_form: CreateElicitationRequest = serde_json::from_value(json!({
        "mode": "form",
        "sessionId": "sess-form",
        "message": "m".repeat(QUESTION_OFFER_MAX_BYTES + 100),
        "requestedSchema": {
            "type": "object",
            "properties": {"note": {"type": "string"}}
        }
    }))
    .expect("valid huge form");
    let form_err = translate_form_request(&huge_form)
        .expect_err("over QUESTION_OFFER_MAX_BYTES form must return TooLarge");
    assert!(
        matches!(
            form_err,
            UncarriableAsk::TooLarge { bytes, maximum }
                if bytes > QUESTION_OFFER_MAX_BYTES && maximum == QUESTION_OFFER_MAX_BYTES
        ),
        "got {form_err:?}"
    );
}

#[test]
fn permission_translation_never_carries_provider_tool_call_id_or_terminal_id() {
    let id_req = RequestPermissionRequest::new(
        SessionId::new("s-subj"),
        ToolCallUpdate::new(
            ToolCallId::new("provider-call-secret-999"),
            ToolCallUpdateFields::new()
                .title("Run ls")
                .kind(ToolKind::Execute)
                .raw_input(json!({"command": "ls"}))
                .content(vec![
                    ToolCallContent::Content(Content::new(ContentBlock::Text(TextContent::new(
                        "List directory",
                    )))),
                    ToolCallContent::Terminal(Terminal::new("secret-terminal-id-777")),
                ]),
        ),
        allow_once_option(),
    );
    let offer = translated_tool_request_offer(&id_req);
    assert_eq!(
        offer.attachments(),
        &[Attachment {
            kind: AttachmentKind::Terminal,
            name: None,
            size: None,
        }]
    );
    let encoded = serde_json::to_string(&offer).expect("serialize tool request");
    assert!(
        !encoded.contains("provider-call-secret-999"),
        "tool_call_id leaked: {encoded}"
    );
    assert!(
        !encoded.contains("secret-terminal-id-777"),
        "terminal_id leaked: {encoded}"
    );
}

#[test]
fn before_and_after_on_5000_char_command_unlisted_args_diff_and_long_question_label() {
    use crate::approval_presentation::reviewed_approval_fields;

    // 1. 5,000-char command: 0.1.257 `reviewed_approval_fields` silently clips title at 200
    //    chars and the `command` argument value at 512 chars.
    let command = format!("echo {}", "y".repeat(4_995));
    let long_req = claude_bash_permission_request(&command);
    let legacy_long = reviewed_approval_fields(&long_req.tool_call);
    assert_eq!(legacy_long.title.chars().count(), 200);
    assert_eq!(
        legacy_long.description.as_deref().unwrap().chars().count(),
        "command: ".len() + 512
    );
    let new_long = translated_tool_request_offer(&long_req);
    assert_eq!(new_long.title(), command);
    let ToolInput::Reported {
        json: long_input_json,
    } = new_long.input()
    else {
        panic!("expected reported input");
    };
    assert!(long_input_json.contains(&command));

    // 2. Unlisted arguments (`CommandLine`, `IsDaemon`, `WaitMsBeforeAsync` from recorded agy frame):
    //    0.1.257 drops all of them (`description == None`); new translation preserves every key and value.
    let agy_cmd: RequestPermissionRequest = serde_json::from_value(json!({
        "sessionId": "5a45c5fc-c80d-484e-9e32-7301d35d96f3",
        "toolCall": {
            "toolCallId": "call_11731771408914005268",
            "name": "run_command",
            "status": "pending",
            "kind": "execute",
            "title": "printf \"%s\\n\" \"a b\"  c > probe-marker.txt",
            "rawInput": {
                "CommandLine": "printf \"%s\\n\" \"a b\"  c > probe-marker.txt",
                "IsDaemon": false,
                "NotificationTimeoutSeconds": 20,
                "WaitMsBeforeAsync": 500,
                "toolSummary": "Probe marker shell command"
            }
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    }))
    .unwrap();
    let legacy_unlisted = reviewed_approval_fields(&agy_cmd.tool_call);
    assert_eq!(legacy_unlisted.description, None);
    let new_unlisted = translated_tool_request_offer(&agy_cmd);
    let ToolInput::Reported { json: input_json } = new_unlisted.input() else {
        panic!("expected reported input");
    };
    assert!(input_json.contains("\"CommandLine\""));
    assert!(input_json.contains("\"IsDaemon\":false"));
    assert!(input_json.contains("\"WaitMsBeforeAsync\":500"));

    // 3. Diff (recorded agy edit_file frame): 0.1.257 ignores `content` diffs and drops
    //    `Target`/`Replacement` (keeping only `Path`); new translation carries `ProposedChange`
    //    and the full `rawInput` whole.
    let agy_edit: RequestPermissionRequest = serde_json::from_value(json!({
        "sessionId": "5a45c5fc-c80d-484e-9e32-7301d35d96f3",
        "toolCall": {
            "toolCallId": "call_6433655808793504908",
            "name": "edit_file",
            "status": "pending",
            "kind": "edit",
            "title": "File a.txt",
            "locations": [{"path": "/work/a.txt"}],
            "rawInput": {"Path": "/work/a.txt", "Replacement": "TWO", "Target": "two"},
            "content": [{"type": "diff", "path": "/work/a.txt", "newText": "TWO", "oldText": "two"}]
        },
        "options": [
            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
        ]
    }))
    .unwrap();
    let legacy_edit = reviewed_approval_fields(&agy_edit.tool_call);
    assert_eq!(
        legacy_edit.description.as_deref(),
        Some("Path: /work/a.txt")
    );
    let new_edit = translated_tool_request_offer(&agy_edit);
    assert_eq!(
        new_edit.changes(),
        &[ProposedChange {
            path: "/work/a.txt".to_owned(),
            old_text: Some("two".to_owned()),
            new_text: "TWO".to_owned(),
        }]
    );

    // 4. Question with > 200-char label: rejected by 0.1.257's 200-char cap, carried whole now.
    let long_label = "l".repeat(250);
    assert!(long_label.chars().count() > approval_request_protocol::OLDER_MAC_LABEL_MAX_CHARACTERS);
    let q_wire = crate::test_behavior::decode_test_question(json!({
        "toolCallId": "tool-q-250",
        "title": "Pick one",
        "questions": [{
            "id": "q1",
            "prompt": long_label,
            "options": [{"id": "o1", "label": "Yes"}],
            "allowMultiple": false
        }]
    }))
    .unwrap();
    let (ProviderAskOffer::ProviderQuestion { offer: q_offer }, _) =
        translate_extension_question_request(&q_wire)
            .expect("question with 250-char label now fits")
    else {
        panic!("expected ProviderQuestion");
    };
    assert_eq!(q_offer.fields().as_slice()[0].label().as_str(), long_label);
}

#[test]
fn embedded_text_resource_links_and_unpadded_base64_attachments_are_preserved() {
    let request = RequestPermissionRequest::new(
        SessionId::new("s-attach"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-attach"),
            ToolCallUpdateFields::new()
                .name("inspect")
                .title("Inspect attachments")
                .kind(ToolKind::Read)
                .content(vec![
                    ToolCallContent::Content(Content::new(ContentBlock::Resource(
                        EmbeddedResource::new(EmbeddedResourceResource::TextResourceContents(
                            TextResourceContents::new(
                                "secret line 1\nsecret line 2",
                                "file:///work/note.txt",
                            ),
                        )),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("friendly-name", "https://example.invalid/doc.md")
                            .size(128),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("file:///work/same.md", "file:///work/same.md"),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("", "file:///work/only-uri.md"),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::Image(
                        // 6 unpadded base64 characters decode to 4 bytes.
                        ImageContent::new("AAAAAA", "image/png"),
                    ))),
                ]),
        ),
        allow_once_option(),
    );

    let offer = translated_tool_request_offer(&request);
    assert_eq!(
        offer.texts(),
        &["secret line 1\nsecret line 2".to_owned()],
        "embedded text resource contents must also be shown in texts"
    );
    assert_eq!(
        offer.attachments(),
        &[
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("file:///work/note.txt".to_owned()),
                size: Some("secret line 1\nsecret line 2".len() as u64),
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("friendly-name (https://example.invalid/doc.md)".to_owned()),
                size: Some(128),
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("file:///work/same.md".to_owned()),
                size: None,
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("file:///work/only-uri.md".to_owned()),
                size: None,
            },
            Attachment {
                kind: AttachmentKind::Image,
                name: Some("image/png".to_owned()),
                size: Some(4),
            },
        ]
    );
}

#[test]
fn resource_link_preserves_title_and_description_without_duplicating_same_name() {
    let request = RequestPermissionRequest::new(
        SessionId::new("s-link"),
        ToolCallUpdate::new(
            ToolCallId::new("tc-link"),
            ToolCallUpdateFields::new()
                .title("Read links")
                .kind(ToolKind::Read)
                .content(vec![
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("spec.md", "file:///tmp/spec.md")
                            .title("Design Spec")
                            .description("Covers approval limits"),
                    ))),
                    ToolCallContent::Content(Content::new(ContentBlock::ResourceLink(
                        ResourceLink::new("same.md", "file:///tmp/same.md").title("same.md"),
                    ))),
                ]),
        ),
        allow_once_option(),
    );

    let offer = translated_tool_request_offer(&request);
    assert_eq!(offer.texts(), &["Covers approval limits".to_owned()]);
    assert_eq!(
        offer.attachments(),
        &[
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("Design Spec \u{2013} spec.md (file:///tmp/spec.md)".to_owned()),
                size: None,
            },
            Attachment {
                kind: AttachmentKind::Resource,
                name: Some("same.md (file:///tmp/same.md)".to_owned()),
                size: None,
            },
        ]
    );
}
