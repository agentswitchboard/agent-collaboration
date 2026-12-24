//! A real hub, its real store and its owner inbox worker, fed owner batches in order.

#![expect(
    clippy::expect_used,
    reason = "A stand that cannot open its store or apply a batch must fail its test."
)]

use std::{num::NonZeroUsize, sync::Arc};

use message_board::SessionRef;
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionState, SkillView, SourceItemKey,
    TypedItemFact,
};
use switchboard_session_events::{
    ProviderSessionEventHub, TypedItemsSnapshot,
    owner_inbox::{
        HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
        HubPublicationStamp, HubSessionInbox,
    },
};

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) struct HubStand {
    _root: tempfile::TempDir,
    pub(crate) hub: Arc<ProviderSessionEventHub>,
    pub(crate) session: SessionRef,
    inbox: HubSessionInbox,
    incarnation: Uuid,
    next_sequence: u64,
    stop: CancellationToken,
}

impl HubStand {
    pub(crate) async fn start() -> Self {
        let root = tempfile::tempdir().expect("temporary store");

        let hub = Arc::new(ProviderSessionEventHub::new(
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            Arc::new(StubRegistrationScopeLookup),
        ));
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "claude-local"},
            "sessionId": Uuid::now_v7(),
        }))
        .expect("session");
        let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
        let incarnation = Uuid::now_v7();
        inbox
            .install_incarnation(None, incarnation)
            .expect("install owner");
        let stop = CancellationToken::new();
        tokio::spawn(worker.expect("first worker").run(stop.clone()));
        let mut stand = Self {
            _root: root,
            hub,
            session,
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
                    state: SessionState::Unloaded,
                    turn_running: false,
                    active_turn_id: None,
                    capabilities: None,
                    settings: None,
                    skills: SkillView::Unknown,
                    history: HubHistoryAvailability::Unavailable,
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

    /// One committed owner batch, as the host adapts it from the session owner.
    pub(crate) async fn commit(&mut self, facts: Vec<HubPublicationFact>) {
        let stamp = self.stamp();
        self.offer(HubPublication::Commit {
            stamp,
            facts,
            observed_at_seconds: 0,
        })
        .await;
    }

    pub(crate) async fn typed(&self) -> TypedItemsSnapshot {
        self.hub
            .typed_items_snapshot_live(&self.session)
            .await
            .expect("typed snapshot")
    }
}

impl Drop for HubStand {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub(crate) fn named(family: ItemFamily, name: &str) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(name.to_owned()),
    }
}

pub(crate) fn handle(family: ItemFamily, handle: u64) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::LocalHandle(handle),
    }
}

pub(crate) fn drafted(correlation: ItemCorrelation, body: DraftItemBody) -> HubPublicationFact {
    HubPublicationFact::Item(TypedItemFact::Drafted { correlation, body })
}

#[derive(Default)]
struct StubRegistrationScopeLookup;
impl switchboard_session_events::SessionRegistrationScopeLookup for StubRegistrationScopeLookup {
    fn lookup_registered_scope<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Option<(workspace_ids::CentralSessionId, workspace_ids::WorkspaceId)>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async { None })
    }
}
