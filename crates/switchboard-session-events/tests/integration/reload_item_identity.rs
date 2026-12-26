//! V15: item ids across a close and a load of the session (R25).
//!
//! The owner's batches are fed in the order the session owner commits them: a load's
//! activation (replay boundary, replayed typed items, idle), a close, and a second load
//! replaying the same history. Ids read back through the saved path are V21's (DEL-13).

use session_event_model::{DraftItemBody, ItemFamily, SessionEvent, SessionState, TypedItemFact};
use switchboard_session_events::{TypedItemChange, owner_inbox::HubPublicationFact};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, ItemBody, ToolAction, ToolCall, ToolKind, ToolState,
};

use crate::hub_stand::{HubStand, drafted, handle, named};

fn approval_tool() -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            source_name: Some(BoundedText::whole("Bash")),
            kind: ToolKind::Execute,
            title: Some(BoundedText::whole("Run tests")),
            action: ToolAction::Shell {
                command: BoundedText::whole("cargo test"),
                folder: None,
            },
            state: ToolState::Pending,
            locations: Vec::new(),
            omitted_locations: None,
        }),
    })
}

fn text(body: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(body),
    })
}

fn thinking() -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Thinking {
        text: BoundedText::whole("considering"),
    })
}

/// The replayed history a load activation publishes: the same agent string names both a
/// message and a tool call; the thinking block has no agent id.
fn load_activation() -> Vec<HubPublicationFact> {
    vec![
        HubPublicationFact::ReplayBoundary,
        drafted(
            named(ItemFamily::AgentMessage, "call-7"),
            text("I'll run the tests"),
        ),
        drafted(handle(ItemFamily::AgentThought, 0), thinking()),
        drafted(named(ItemFamily::ToolCall, "call-7"), approval_tool()),
        HubPublicationFact::Event(SessionEvent::StateChanged {
            state: SessionState::Idle,
        }),
    ]
}

#[tokio::test]
async fn a_reload_keeps_agent_named_ids_and_renames_the_rest() {
    // Arrange: the first load.
    let mut stand = HubStand::start().await;
    stand.commit(load_activation()).await;
    let before = stand.typed().await;

    // Act: release the run, then load the same history again.
    stand
        .commit(vec![HubPublicationFact::Event(
            SessionEvent::StateChanged {
                state: SessionState::Unloaded,
            },
        )])
        .await;
    stand.commit(load_activation()).await;
    let after = stand.typed().await;

    // Assert: three items each time, in the replayed order.
    let ids = |snapshot: &switchboard_session_events::TypedItemsSnapshot| {
        snapshot
            .items
            .iter()
            .map(|item| item.id.clone())
            .collect::<Vec<_>>()
    };
    let (before_ids, after_ids) = (ids(&before), ids(&after));
    assert_eq!((before_ids.len(), after_ids.len()), (3, 3));
    // A message and a tool call sharing the agent's string are two items.
    assert_ne!(before_ids[0], before_ids[2]);
    // The agent-named message and tool call keep their ids across the load.
    assert_eq!(after_ids[0], before_ids[0]);
    assert_eq!(after_ids[2], before_ids[2]);
    // The unnamed thinking block gets a new id, and the history's number changes.
    assert_ne!(after_ids[1], before_ids[1]);
    assert_ne!(after.replay_epoch, before.replay_epoch);
    // The agent's tool-call id is kept beside the Router's id for the approval.
    let kept = stand
        .hub
        .typed_item_correlation_live(&stand.session, &after_ids[2])
        .await
        .expect("correlation");
    assert_eq!(kept, Some(named(ItemFamily::ToolCall, "call-7")));
    assert!(matches!(
        &after.items[2].body,
        ItemBody::Assistant { body: AssistantBody::ToolCall { call }, .. }
            if call.source_name.as_ref().map(BoundedText::text) == Some("Bash")
    ));
}

#[tokio::test]
async fn completion_reaches_only_its_own_family() {
    // Arrange
    let mut stand = HubStand::start().await;
    stand.commit(load_activation()).await;
    let attachment = stand
        .hub
        .subscribe_typed_items_live(&stand.session)
        .await
        .expect("subscribe");
    let tool_id = attachment.snapshot.items[2].id.clone();
    let mut changes = attachment.receiver;

    // Act: the agent finishes its tool call "call-7".
    stand
        .commit(vec![HubPublicationFact::Item(TypedItemFact::Completed {
            correlation: named(ItemFamily::ToolCall, "call-7"),
        })])
        .await;

    // Assert: the tool call is finished; the message named "call-7" is not.
    assert_eq!(
        changes.recv().await.expect("completion"),
        TypedItemChange::Completed(tool_id)
    );
    assert!(changes.try_recv().is_err(), "no other item was finished");
}
