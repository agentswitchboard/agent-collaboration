/// Oracle: R24 presents the same ordered text Items to every subscriber;
/// streaming chunks update one Item before a different kind starts.
#[tokio::test]
async fn text_and_thought_chunks_publish_ordered_items() {
    let root = tempfile::tempdir().expect("fixture root");
    let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
    let client = AgentSessionClient::initialize(
        ExternalProviderLaunch {
            env_policy: Default::default(),
            executable: PathBuf::from("node"),
            arguments: vec![STREAMED_ITEMS_FIXTURE.to_owned()],
            environment: Vec::new(),
            persistence_target: ProviderPersistenceTarget::Unspecified,
        },
        Arc::new(NoopInteractionPort),
        Arc::new(CaptureEventSink(sender)),
        std::sync::Arc::new(acp_client_runtime::test_behavior::TestProviderBehavior),
    )
    .await
    .expect("fixture initializes");
    let session_id = client
        .create_session(root.path().to_path_buf())
        .await
        .expect("session opens");
    let outcome = client
        .submit_with_approval_dispatch_for_input(
            session_id,
            session_event_model::InputId::generate(),
            acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("Begin".to_owned())
                        .expect("text prompt"),
                ]),
            ),
            (),
            None,
        )
        .await
        .expect("prompt ends");
    assert_eq!(outcome.output, "Hello world");
    client.shutdown().await;
    let mut observed = Vec::new();
    while let Ok(event) = events.try_recv() {
        observed.push(event);
    }
    let mut items = observed.iter().filter(|event| {
        matches!(
            event,
            SessionEvent::ItemStarted { .. }
                | SessionEvent::ItemUpdated { .. }
                | SessionEvent::ItemCompleted { .. }
        )
    });
    let Some(SessionEvent::ItemStarted { item: submitted }) = items.next() else {
        panic!("submitted user message not started: {observed:?}")
    };
    assert_eq!(
        submitted.kind,
        session_event_model::SessionItemKind::UserMessage
    );
    assert_eq!(submitted.text.as_deref(), Some("Begin"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: submitted.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: message }) = items.next() else {
        panic!("agent message not started: {observed:?}")
    };
    assert_eq!(
        message.kind,
        session_event_model::SessionItemKind::AgentMessage
    );
    assert_eq!(message.text.as_deref(), Some("Hello"));
    let Some(SessionEvent::ItemUpdated { item: updated }) = items.next() else {
        panic!("agent message not updated: {observed:?}")
    };
    assert_eq!(updated.item_id, message.item_id);
    assert_eq!(updated.text.as_deref(), Some("Hello world"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: message.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: thought }) = items.next() else {
        panic!("thought not started: {observed:?}")
    };
    assert_eq!(
        thought.kind,
        session_event_model::SessionItemKind::AgentThought
    );
    assert_eq!(thought.text.as_deref(), Some("Thinking"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: thought.item_id.clone()
        })
    );
    let Some(SessionEvent::ItemStarted { item: tool }) = items.next() else {
        panic!("tool not started: {observed:?}")
    };
    assert_eq!(tool.item_id, "tool-one");
    assert!(matches!(
        &tool.kind,
        session_event_model::SessionItemKind::ToolCall {
            status: session_event_model::ToolCallStatus::Pending,
            ..
        }
    ));
    let Some(SessionEvent::ItemUpdated { item: updated_tool }) = items.next() else {
        panic!("tool not updated: {observed:?}")
    };
    assert_eq!(updated_tool.item_id, tool.item_id);
    assert!(matches!(
        &updated_tool.kind,
        session_event_model::SessionItemKind::ToolCall {
            status: session_event_model::ToolCallStatus::Completed,
            ..
        }
    ));
    let Some(SessionEvent::ItemStarted { item: plan }) = items.next() else {
        panic!("plan not started: {observed:?}")
    };
    assert_eq!(plan.kind, session_event_model::SessionItemKind::Plan);
    assert!(
        plan.text
            .as_deref()
            .is_some_and(|text| text.contains("Build client"))
    );
    let Some(SessionEvent::ItemStarted { item: unknown }) = items.next() else {
        panic!("unknown update not recorded: {observed:?}")
    };
    assert_eq!(
        unknown.kind,
        session_event_model::SessionItemKind::Unknown {
            source_kind: "future_kind".to_owned()
        }
    );
    assert_eq!(unknown.text.as_deref(), Some("Future detail"));
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: unknown.item_id.clone()
        })
    );
    for expected_kind in [
        session_event_model::SessionItemKind::ModeChange,
        session_event_model::SessionItemKind::ConfigChange,
        session_event_model::SessionItemKind::SessionInfo,
        session_event_model::SessionItemKind::Usage,
        session_event_model::SessionItemKind::Notice,
    ] {
        let Some(SessionEvent::ItemStarted { item }) = items.next() else {
            panic!("metadata Item absent: {observed:?}")
        };
        assert_eq!(item.kind, expected_kind);
        assert_eq!(
            items.next(),
            Some(&SessionEvent::ItemCompleted {
                item_id: item.item_id.clone()
            })
        );
    }
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: tool.item_id.clone()
        })
    );
    assert_eq!(
        items.next(),
        Some(&SessionEvent::ItemCompleted {
            item_id: plan.item_id.clone()
        })
    );
    assert!(matches!(
        observed.iter().rev().nth(1),
        Some(SessionEvent::TurnEnded { .. })
    ));
    assert!(matches!(
        observed.last(),
        Some(SessionEvent::StateChanged {
            state: session_event_model::SessionState::Unloaded
        })
    ));
}
