use super::super::reporting::{operation_result_exit, report_after_create_to};
use super::*;
use serde_json::{Value, json};

#[test]
fn aborted_codex_turn_exits_130_for_aggregate_and_streaming_prompts() {
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"codex-local"},
        "sessionId":"aborted-thread"
    }))
    .expect("target");
    let receipt = json!({"stopReason":"cancelled","_meta":{"codexRouter":{
        "reasonCode":"interaction_refused","reason":"Requested action unavailable"
    }}});
    let outcome: ConversationOperationResult = serde_json::from_value(json!({
        "kind":"completed","target":target,"settlement":{
            "target":target,"stopReason":"cancelled","detail":{
                "kind":"codexPrompt","output":{"kind":"available","text":null},
                "permissionRequired":false,"result":receipt
            }
        }
    }))
    .expect("settled Codex prompt");
    let end = ConversationEnd::Cancelled;
    let event = collaboration_client::ConversationEvent::PromptResult {
        target,
        end,
        result: receipt,
    };

    assert_eq!(operation_result_exit(&outcome), 130);
    emit_record(event, true).expect("stream cancellation without success settings");
    assert_eq!(conversation_end_exit(end), 130);
}

#[test]
fn pending_fork_names_the_unsent_prompt_and_operation_on_the_right_stream() {
    let id = OperationId::generate();
    for json in [true, false] {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(
            write_fork_create_pending(&mut stdout, &mut stderr, &id, json),
            5
        );
        if json {
            assert!(stderr.is_empty());
            let record: Value = serde_json::from_slice(&stdout).expect("JSON");
            assert_eq!(record["kind"], "error");
            assert_eq!(record["error"]["kind"], "forkCreatePending");
            assert_eq!(record["error"]["promptSent"], false);
            assert_eq!(record["error"]["operationId"], json!(id));
        } else {
            assert!(stdout.is_empty());
            let text = String::from_utf8(stderr).expect("text");
            assert!(text.contains(&String::from(id.clone())));
            assert!(text.contains("prompt was not sent"));
        }
    }
}

#[test]
fn created_fork_remains_recoverable_on_preflight_overload_or_broken_pipe() {
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"codex-local"},
        "sessionId":"created-thread"
    }))
    .expect("target");
    let id = OperationId::generate();
    for (error, expected_exit) in [
        (
            collaboration_client::OperationError::before_dispatch(
                "connect",
                Some(target.clone()),
                ClientError::Protocol("endpoint changed"),
            )
            .into(),
            None,
        ),
        (
            ClientError::Overloaded {
                message: "busy".into(),
            }
            .into(),
            Some(5),
        ),
        (
            ClientError::from(io::Error::from(io::ErrorKind::BrokenPipe)).into(),
            Some(5),
        ),
    ] {
        let ConversationClientError::AfterCreate {
            create_operation_id,
            target: created,
            source,
        } = wrap_after_create(id.clone(), target.clone(), error)
        else {
            panic!("lost create")
        };
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let exit = report_after_create_to(
            &mut stdout,
            &mut stderr,
            create_operation_id,
            created,
            *source,
            true,
        );
        assert_ne!(exit, 0);
        if let Some(code) = expected_exit {
            assert_eq!(exit, code);
        }
        assert!(stderr.is_empty());
        let record: Value = serde_json::from_slice(&stdout).expect("JSON");
        assert_eq!(record["kind"], "error");
        assert_eq!(record["error"]["kind"], "afterCreate");
        assert_eq!(record["error"]["effect"], "unknown");
        assert_eq!(record["error"]["target"], json!(target));
        assert_eq!(record["error"]["createOperationId"], json!(id));
    }
}
