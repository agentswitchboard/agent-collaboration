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

use super::to_stored_session;
use session_event_model::{DraftItemBody, ItemCorrelation, SourceItemKey, TypedItemFact};
use std::num::NonZeroUsize;
use switchboard_session_events::{
    ProviderSessionEventHub, TypedItemChange, TypedItemsFollowPort,
    owner_inbox::{
        HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
        HubPublicationStamp, HubSessionInbox,
    },
};
use switchboard_session_payloads::{AssistantBody, BoundedText};
use tokio_util::sync::CancellationToken;

/// Stores `session`'s record, as the Router keeps every session it runs across restarts.
async fn record(store: &tokio::sync::Mutex<ProviderOperationStore>, session: &SessionRef) {
    let owner = ProviderIdentity::try_human("owner".to_owned()).expect("human");
    store
        .lock()
        .await
        .record_session(&ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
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
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .unwrap(),
    ));
    let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(
        store.clone(),
    ));
    let live = Arc::new(ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(super::StoreRegistrationScopeLookup::new(shared.clone())),
    ));
    let hub = super::JoinedSessionEventHub::new(live.clone(), shared);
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
    let mut stand = HubStand::start_on(root, live, session.clone()).await;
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
fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

fn message_body(text: &str) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Message {
        text: BoundedText::whole(text),
    })
}

fn drafted(correlation: ItemCorrelation, body: DraftItemBody) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted { correlation, body })
}

struct HubStand {
    _root: tempfile::TempDir,
    _hub: Arc<ProviderSessionEventHub>,
    inbox: HubSessionInbox,
    incarnation: Uuid,
    next_sequence: u64,
    stop: CancellationToken,
}

fn new_session() -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "claude-local"},
        "sessionId": Uuid::now_v7(),
    }))
    .expect("session")
}

impl HubStand {
    /// The session's owner starts on `hub` and publishes its first baseline.
    async fn start_on(
        root: tempfile::TempDir,
        hub: Arc<ProviderSessionEventHub>,
        session: SessionRef,
    ) -> Self {
        let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
        let incarnation = Uuid::now_v7();
        inbox
            .install_incarnation(None, incarnation)
            .expect("install owner");
        let stop = CancellationToken::new();
        tokio::spawn(worker.expect("first worker").run(stop.clone()));
        let mut stand = Self {
            _root: root,
            _hub: hub,
            inbox,
            incarnation,
            next_sequence: 1,
            stop,
        };
        let stamp = stand.stamp();
        stand
            .offer(HubPublication::Rebase {
                stamp,
                baseline: Box::new(HubPublicationBaseline {
                    state: session_event_model::SessionState::Idle,
                    turn_running: false,
                    active_turn_id: None,
                    capabilities: None,
                    settings: None,
                    skills: session_event_model::SkillView::Unknown,
                    history: HubHistoryAvailability::Available,
                }),
            })
            .await;
        stand
    }

    fn stamp(&mut self) -> HubPublicationStamp {
        let stamp = HubPublicationStamp {
            incarnation: self.incarnation,
            sequence: self.next_sequence,
        };
        self.next_sequence += 1;
        stamp
    }

    async fn offer(&self, publication: HubPublication) {
        self.inbox
            .try_offer(publication)
            .expect("enqueued")
            .await
            .expect("worker settled")
            .expect("applied");
    }

    async fn commit(&mut self, facts: Vec<HubPublicationFact>) {
        let stamp = self.stamp();
        self.offer(HubPublication::Commit {
            stamp,
            facts,
            observed_at_seconds: 0,
        })
        .await;
    }
}

impl Drop for HubStand {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
