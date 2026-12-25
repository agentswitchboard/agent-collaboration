use super::*;
use provider_session_machines::session_owner::OwnerIncarnation;
use router_clock::ManualClock;
use uuid::Uuid;

struct NoCentralRegistration;

impl switchboard_session_events::SessionRegistrationScopeLookup for NoCentralRegistration {
    fn lookup_registered_scope<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> futures_util::future::BoxFuture<
        'a,
        Option<(workspace_ids::CentralSessionId, workspace_ids::WorkspaceId)>,
    > {
        Box::pin(async { None })
    }
}

fn batch(sequence: u64) -> BatchId {
    BatchId {
        incarnation: OwnerIncarnation(Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0001)),
        sequence,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_observer_leaves_the_save_owned_until_the_writer_ends() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = switchboard_session_store::store_fixture::StoreFixture::new(clock.clone()).await;
    let target = fixture.record_session("cancelled-publication").await;
    let board = collaboration_protocol::ProviderIdentity::session_to_board(&target).unwrap();
    let (log, writer) = switchboard_session_events::SessionLogWriter::open(
        &fixture
            .path
            .with_file_name(switchboard_session_events::SESSION_LOG_FILE_NAME),
        clock.clone(),
        Default::default(),
    )
    .await
    .unwrap();
    let hub = Arc::new(
        switchboard_session_events::ProviderSessionEventHub::new(
            clock.clone(),
            Arc::new(NoCentralRegistration),
        )
        .with_session_log(log),
    );
    let (inbox, _worker) = hub.owner_inbox(board.clone(), std::num::NonZeroUsize::MIN);
    inbox
        .install_incarnation(None, batch(1).incarnation.0)
        .unwrap();
    let publisher = DurablePublisher::for_hub_session(&hub, &board, inbox);
    let commit = publisher.publish_commit(
        stamp(batch(1)),
        vec![HubPublicationFact::Event(SessionEvent::TurnStarted {
            turn_id: "turn-1".into(),
            input_id: session_event_model::InputId::new("input").unwrap(),
        })],
        0,
    );
    let saves = publisher.saves();
    drop(commit);
    assert_eq!(saves.status().unsaved, 1);
    assert_eq!(saves.status().lost, 0);
    drop(writer);
    saves.settled().await;
    assert_eq!(saves.status().unsaved, 0);
    assert_eq!(saves.status().lost, 1);
}
