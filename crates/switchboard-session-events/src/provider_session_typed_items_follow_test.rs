//! R62: the command owner's agent-output watcher follows a stored session from the start of a
//! Router run, before this run loads it, and learns of the agent output the session gives once
//! it runs. A reader of the typed items still finds no session until it is loaded, and a
//! session that is not stored is never followed.

use std::sync::Arc;

use collaboration_contracts::SessionEventHubError;
use collaboration_protocol::{
    ProviderIdentity, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess,
};
use message_board::SessionRef;
use session_event_model::{InputId, ItemFamily, SessionEvent};
use switchboard_session_payloads::{Item, ItemBody};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::super::super::owner_inbox::HubPublicationFact;
use super::super::super::to_stored_session;
use super::{HubStand, TypedItemChange, drafted, hub_over_store, message_body, named, new_session};

/// Stores `session`'s record, as the Router keeps every session it runs across restarts.
async fn record(store: &tokio::sync::Mutex<ProviderOperationStore>, session: &SessionRef) {
    let owner = ProviderIdentity::try_human("owner".to_owned()).expect("human");
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            antigravity_account_id: None,
            target: to_stored_session(session).expect("stored session"),
            working_directory: ProviderWorkingDirectory::try_from("/tmp/follow".to_owned())
                .expect("working directory"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await
        .expect("session record");
}

/// Every item placed on `changes` so far, and whether the view was reset meanwhile.
fn placed_so_far(changes: &mut broadcast::Receiver<TypedItemChange>) -> (Vec<Item>, bool) {
    let mut placed = Vec::new();
    let mut reset = false;
    while let Ok(change) = changes.try_recv() {
        match change {
            TypedItemChange::Placed(item) => placed.push(item),
            TypedItemChange::Reset { .. } => reset = true,
            TypedItemChange::Updated(_) | TypedItemChange::Completed(_) => {}
        }
    }
    (placed, reset)
}

#[tokio::test]
async fn a_stored_session_is_followed_before_this_run_loads_it_and_its_output_reaches_the_follower()
{
    // Arrange: the session is stored; this run has not loaded it.
    let (root, store, hub) = hub_over_store().await;
    let session = new_session();
    record(&store, &session).await;

    // Act: a reader, and the watcher, before the session's owner runs.
    let read_before_load = hub.subscribe_typed_items(session.clone()).await.err();
    let followed = hub
        .follow_typed_items(session.clone())
        .await
        .expect("a stored session is followed before it is loaded");
    let not_stored = hub.follow_typed_items(new_session()).await.err();
    let empty_at_follow = followed.snapshot.items.is_empty();
    let mut changes = followed.receiver;
    // Act: the owner runs and the agent outputs.
    let mut stand = HubStand::start_on(root, Arc::clone(&hub), session.clone()).await;
    stand
        .commit(vec![
            HubPublicationFact::Event(SessionEvent::TurnStarted {
                turn_id: Uuid::now_v7().to_string(),
                input_id: InputId::generate(),
            }),
            drafted(
                named(ItemFamily::AgentMessage, "answer"),
                message_body("the answer"),
            ),
        ])
        .await;
    // The watcher's way: what the first attachment was told, and after a reset what it sees
    // when it follows again.
    let (mut learned, reset) = placed_so_far(&mut changes);
    if reset {
        learned.extend(
            hub.follow_typed_items(session)
                .await
                .expect("followed again")
                .snapshot
                .items,
        );
    }

    // Assert
    assert!(
        matches!(
            read_before_load,
            Some(SessionEventHubError::SessionNotFound)
        ),
        "a reader finds no session until this run loads it: {read_before_load:?}"
    );
    assert!(empty_at_follow, "nothing has run in this Router run yet");
    assert!(
        matches!(not_stored, Some(SessionEventHubError::SessionNotFound)),
        "a session that is not stored is never followed: {not_stored:?}"
    );
    assert!(
        learned
            .iter()
            .any(|item| matches!(item.body, ItemBody::Assistant { .. })),
        "the follower learned of the agent's output: {learned:?}"
    );
}
