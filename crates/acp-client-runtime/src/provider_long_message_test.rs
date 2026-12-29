use super::{
    Arc, AssistantBody, DraftItemBody, ItemFamily, RecordingSink, SessionEvent, SessionEventSink,
    SourceItemKey, TypedItemFact, json,
};
/// A load whose named message grows past the typed text cap across an interruption still
/// loads: each flat segment is accepted as before, and the typed message is cut to D47's
/// first 256 KiB and last 64 KiB of the whole text, marked with its full size. A typed
/// view that refused the message would fail the whole load as history unavailable.
#[test]
fn a_named_message_past_the_cap_across_a_tool_update_still_loads_cut_with_its_size() {
    // Arrange: two 600 KiB chunks of message `m`, a tool update between them.
    const KIB: usize = 1024;
    let first = format!("FIRST{}", "a".repeat(600 * KIB));
    let second = format!("{}LAST", "b".repeat(600 * KIB));
    let chunk = |text: &str| {
        json!({"sessionUpdate": "agent_message_chunk", "messageId": "m",
               "content": {"type": "text", "text": text}})
    };
    let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel();
    for update in [
        chunk(&first),
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": "in_progress"}),
        chunk(&second),
    ] {
        sender
            .send(agent_client_protocol::Dispatch::Notification(
                agent_client_protocol::UntypedMessage::new(
                    "session/update",
                    json!({"sessionId": "session", "update": update}),
                )
                .expect("ACP notification"),
            ))
            .expect("queued");
    }
    drop(sender);
    let sink = Arc::new(RecordingSink::default());

    // Act: the production load replay.
    let replayed = crate::owner_session_replay::replay_queued_session_updates(
        "session".to_owned(),
        &mut updates,
        Arc::clone(&sink) as Arc<dyn SessionEventSink>,
        Arc::new(crate::test_behavior::TestProviderBehavior),
        &mut provider_session_machines::ProviderSettingsCatalog::default(),
    );

    // Assert: the load succeeds.
    assert!(replayed.is_ok(), "the history loads");
    // Assert: the flat events are each segment, accepted on its own as before.
    let flat = sink
        .flat
        .lock()
        .expect("flat")
        .iter()
        .map(|event| match event {
            SessionEvent::ItemStarted { item } => format!(
                "started {} {} bytes",
                item.item_id,
                item.text.as_ref().map_or(0, String::len)
            ),
            SessionEvent::ItemCompleted { item_id } => format!("completed {item_id}"),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        flat,
        [
            format!("started m {} bytes", first.len()),
            "completed m".to_owned(),
            "started t 0 bytes".to_owned(),
            format!("started m {} bytes", second.len()),
            "completed m".to_owned(),
            "completed t".to_owned(),
        ]
    );
    // Assert: the typed message is the D47 cut of the whole text, with its full size.
    let message = session_event_model::ItemCorrelation {
        family: ItemFamily::AgentMessage,
        source_key: SourceItemKey::AgentNamed("m".to_owned()),
    };
    let typed = sink.typed.lock().expect("typed").clone();
    let last_text = typed
        .iter()
        .rev()
        .find_map(|fact| match fact {
            TypedItemFact::Drafted {
                correlation,
                body: DraftItemBody::Assistant(AssistantBody::Message { text }),
            } if *correlation == message => Some(text.clone()),
            _ => None,
        })
        .expect("the message is drafted");
    let whole = format!("{first}{second}");
    assert_eq!(
        last_text,
        crate::item_size_bounds::bounded_head_and_tail(
            &whole,
            crate::item_size_bounds::MESSAGE_TEXT_HEAD,
            crate::item_size_bounds::MESSAGE_TEXT_TAIL,
        )
    );
    assert!(last_text.is_cut() && last_text.text().starts_with("FIRST"));
    assert!(last_text.text().ends_with("LAST"));
    assert_eq!(
        last_text.full_bytes().map(|bytes| bytes.get()),
        Some(whole.len() as u64)
    );
    assert_eq!(
        typed
            .iter()
            .filter(|fact| *fact.correlation() == message
                && matches!(fact, TypedItemFact::Completed { .. }))
            .count(),
        1
    );
}
