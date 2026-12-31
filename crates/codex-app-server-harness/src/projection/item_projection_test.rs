use super::*;

#[test]
fn review_compaction_and_hook_items_use_readable_notices() {
    for (kind, expected) in [
        ("enteredReviewMode", "Entered review mode"),
        ("exitedReviewMode", "Exited review mode"),
        ("contextCompaction", "Compacted conversation context"),
        ("hookPrompt", "Applied hook prompt"),
    ] {
        for done in [false, true] {
            let projected = project(&json!({"id":"note","type":kind}), done);
            assert!(matches!(projected.first(), Some(TypedItemFact::Drafted {
                body: DraftItemBody::Session(SessionBody::Notice {text}), ..
            }) if text == expected));
            assert_eq!(projected.len(), if done { 2 } else { 1 });
        }
    }
}

#[test]
fn image_only_messages_show_a_count_without_exposing_local_paths_or_data() {
    let image = json!({"type":"image","url":"data:image/png;base64,AA=="});
    let local = json!({"type":"localImage","path":"/private/photo.png"});
    for (content, expected) in [
        (json!([image]), "[Image]"),
        (json!([local, {"type":"text","text":"  "}]), "[Image]"),
        (json!([image, local]), "[2 images]"),
        (json!([image, {"type":"text","text":"Caption"}]), "Caption"),
    ] {
        let projected = project(
            &json!({"id":"question","type":"userMessage","content":content}),
            true,
        );
        assert!(matches!(projected.first(), Some(TypedItemFact::Drafted {
            body: DraftItemBody::User(UserBody::Message {text, ..}), ..
        }) if text.text() == expected));
    }
}

#[test]
fn snapshot_and_live_completion_have_one_identity() {
    let mut items = ItemStream::default();
    let command =
        json!({"id":"same","type":"commandExecution","command":"pwd","status":"inProgress"});
    let start = items.update(&command, false);
    assert_eq!(start.len(), 1);
    assert!(items.update(&command, false).is_empty());
    let done = json!({"id":"same","type":"commandExecution","command":"pwd","status":"completed","exitCode":0,"aggregatedOutput":"/fixture"});
    let final_items = items.update(&done, true);
    assert_eq!(final_items.len(), 2);
    assert!(
        final_items
            .iter()
            .all(|fact| fact.correlation() == start[0].correlation())
    );
    assert!(items.update(&done, true).is_empty());
    assert!(
        matches!(&final_items[0],TypedItemFact::Drafted{body:DraftItemBody::Assistant(AssistantBody::ToolCall{call}),..} if matches!(&call.state,ToolState::Completed{output:Some(output),exit_code:Some(0)} if output.text()=="/fixture"))
    );
}
#[test]
fn a_future_item_keeps_its_native_kind_visible() {
    let result = project(&json!({"id":"next","type":"futureKind"}), true);
    assert!(
        matches!(result.first(),Some(TypedItemFact::Drafted{body:DraftItemBody::Assistant(AssistantBody::Other{source_kind,..}),..}) if source_kind=="futureKind")
    );
}

#[test]
fn live_pieces_and_every_item_family_keep_their_identity() {
    for (kind, method, family) in [
        (
            "agentMessage",
            "item/agentMessage/delta",
            ItemFamily::AgentMessage,
        ),
        (
            "reasoning",
            "item/reasoning/textDelta",
            ItemFamily::AgentThought,
        ),
        (
            "reasoning",
            "item/reasoning/summaryTextDelta",
            ItemFamily::AgentThought,
        ),
        ("plan", "item/plan/delta", ItemFamily::Plan),
        (
            "fileChange",
            "item/fileChange/outputDelta",
            ItemFamily::ToolCall,
        ),
        (
            "commandExecution",
            "item/commandExecution/outputDelta",
            ItemFamily::ToolCall,
        ),
    ] {
        let mut stream = ItemStream::default();
        stream.update(&json!({"id":"i","type":kind}), false);
        let update = stream.observe(method, &json!({"itemId":"i","delta":"fragment"}));
        assert_eq!(update[0].correlation().family, family);
        assert!(format!("{update:?}").contains("fragment"));
    }
    for kind in [
        "userMessage",
        "hookPrompt",
        "agentMessage",
        "functionCallOutput",
        "plan",
        "reasoning",
        "commandExecution",
        "fileChange",
        "mcpToolCall",
        "dynamicToolCall",
        "collabAgentToolCall",
        "subAgentActivity",
        "webSearch",
        "imageView",
        "sleep",
        "imageGeneration",
        "enteredReviewMode",
        "exitedReviewMode",
        "contextCompaction",
        "future",
    ] {
        let result = project(&json!({"type":kind,"id":"item"}), true);
        let TypedItemFact::Drafted { correlation, body } = &result[0] else {
            panic!("no draft")
        };
        assert_eq!(result[1].correlation(), correlation);
        assert_eq!(
            matches!(body, DraftItemBody::Session(_)),
            correlation.family == ItemFamily::SessionNote
        );
        assert_eq!(
            matches!(body, DraftItemBody::User(_)),
            correlation.family == ItemFamily::UserMessage
        );
        assert_eq!(
            matches!(body, DraftItemBody::Assistant(AssistantBody::Other { .. })),
            kind == "future"
        );
    }
}
#[test]
fn latest_usage_is_finished_once_and_ended_items_are_released() {
    let mut stream = ItemStream::default();
    for n in [11, 18, 18] {
        assert!(stream.observe("thread/tokenUsage/updated",&json!({"turnId":"t","tokenUsage":{"last":{"totalTokens":n},"total":{"totalTokens":350},"modelContextWindow":1024}})).is_empty());
    }
    stream.update(&json!({"id":"i","type":"agentMessage"}), false);
    let facts = stream.finish_turn("t");
    assert!(
        matches!(&facts[..],[TypedItemFact::Drafted{body:DraftItemBody::Session(SessionBody::Usage{reading:UsageReading{scope:UsageScope::Turn,amount:UsageAmount::Count{value,capacity:Some(capacity)},..}}),..},TypedItemFact::Completed{..}] if *value==18u64.into()&&*capacity==1024u64.into())
    );
    assert!(
        stream.finish_turn("t").is_empty() && stream.open.is_empty() && stream.completed.is_empty()
    );
}
#[test]
fn long_command_retains_a_bounded_tail_after_many_deltas() {
    let mut stream = ItemStream::default();
    stream.update(&json!({"type":"commandExecution","id":"i"}), false);
    let piece = "é".repeat(8192);
    for n in 0..128 {
        let update = stream.observe(
            "item/commandExecution/outputDelta",
            &json!({"itemId":"i","delta":format!("{piece}-{n}")}),
        );
        let TypedItemFact::Drafted {
            body: DraftItemBody::Assistant(AssistantBody::ToolCall { call }),
            ..
        } = &update[0]
        else {
            panic!("no command")
        };
        assert!(
            matches!(&call.state,ToolState::Running{output_so_far:Some(out)} if out.text().len()<=16384 && out.text().ends_with(&n.to_string())&&out.is_cut())
        );
    }
}
