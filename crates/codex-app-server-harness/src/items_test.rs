use super::*;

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
