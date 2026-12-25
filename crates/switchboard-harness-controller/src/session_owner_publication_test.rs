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
async fn a_publication_task_cancelled_before_its_first_poll_wakes_the_stop_once() {
    let pending = Arc::new(PendingPublications::default());
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let fixture = switchboard_session_store::store_fixture::StoreFixture::new(clock.clone()).await;
    let target = fixture.record_session("cancelled-publication").await;
    let board = collaboration_protocol::ProviderIdentity::session_to_board(&target).unwrap();
    let (log, _writer) = switchboard_session_events::SessionLogWriter::open(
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
    let (save, commit) = publisher.publish_tracked_commit(
        stamp(batch(1)),
        vec![HubPublicationFact::Event(SessionEvent::TurnStarted {
            turn_id: "turn-1".into(),
            input_id: session_event_model::InputId::new("input").unwrap(),
        })],
        0,
    );
    let guard = pending.track(batch(1), ClockInstant::ZERO, save);
    pending.begin_stop();
    assert_eq!(pending.at_stop(clock.as_ref()).waiting_publications, 1);
    let settled = pending.settled.notified();
    tokio::pin!(settled);
    assert!(futures_util::poll!(&mut settled).is_pending());
    let publication = tokio::spawn(async move { guard.settle(commit.await) });
    publication.abort();
    assert!(publication.await.unwrap_err().is_cancelled());
    assert!(futures_util::poll!(&mut settled).is_ready());
    assert!(pending.is_empty());
    assert_eq!(pending.at_stop(clock.as_ref()).refused_publications, 1);
}

#[test]
fn reader_refusal_and_missing_log_records_have_distinct_shutdown_counts() {
    let pending = Arc::new(PendingPublications::default());
    let clock = ManualClock::new(chrono::DateTime::UNIX_EPOCH);
    pending.begin_stop();
    let reader = pending.track(batch(1), ClockInstant::ZERO, PublicationSave::default());
    assert_eq!(pending.at_stop(&clock).waiting_publications, 0);
    assert_eq!(
        reader.settle(DurablePublicationOutcome::Refused),
        PublicationResult::Refused(batch(1))
    );
    assert_eq!(pending.at_stop(&clock).refused_publications, 0);
    drop(pending.track(batch(3), ClockInstant::ZERO, PublicationSave::default()));
    assert_eq!(
        pending.at_stop(&clock).refused_publications,
        0,
        "a dropped reader has no outstanding save"
    );
    let failed = pending.track(batch(2), ClockInstant::ZERO, PublicationSave::default());
    assert_eq!(
        failed.settle(DurablePublicationOutcome::NotSaved),
        PublicationResult::Refused(batch(2))
    );
    assert_eq!(pending.at_stop(&clock).refused_publications, 1);
    assert!(pending.is_empty());
}
