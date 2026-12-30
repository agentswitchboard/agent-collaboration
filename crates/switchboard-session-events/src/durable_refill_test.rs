use super::{
    DurablePublicationOutcome, DurablePublisher, HubPublicationBaseline,
    HubPublicationFact as Fact, HubPublicationStamp,
};
use crate::{
    ProviderSessionEventHub, SessionLogWriter, owner_inbox::HubHistoryAvailability,
    registration_scope_test::StubRegistrationScopeLookup,
};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SessionState, SkillView, SourceItemKey,
    TypedItemFact,
};
use std::{num::NonZeroUsize, sync::Arc};
use switchboard_session_payloads::{AssistantBody, BoundedText};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn partial_load_is_view_only_and_two_complete_loads_save_one_item() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let hub = Arc::new(ProviderSessionEventHub::new(
        clock.clone(),
        Arc::new(StubRegistrationScopeLookup),
    ));
    let writer = SessionLogWriter::open_running_for_test(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        clock,
    )
    .await
    .unwrap();
    let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
    "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
    "sessionId":"019f0000-0000-7000-8000-000000000002"
    }))
    .unwrap();
    let (inbox, task) = hub.owner_inbox(session.clone(), NonZeroUsize::new(8).unwrap());
    let incarnation = "019f0000-0000-7000-8000-000000000003".parse().unwrap();
    inbox.install_incarnation(None, incarnation).unwrap();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(task.unwrap().run(stop.clone()));
    let publisher = DurablePublisher::new(
        inbox,
        Some(writer.clone()),
        super::session_log_input(&session),
        crate::RegistrationLookup::new(Arc::downgrade(&hub), session),
    );
    let stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };
    publisher
        .publish_rebase(
            stamp(1),
            HubPublicationBaseline {
                state: SessionState::Idle,
                turn_running: false,
                active_turn_id: None,
                capabilities: None,
                settings: None,
                skills: SkillView::Unknown,
                history: HubHistoryAvailability::Available,
            },
        )
        .await;
    for (sequence, boundary, count) in [
        (2, Fact::PartialReplayBoundary, 0),
        (3, Fact::ReplayBoundary, 1),
        (4, Fact::ReplayBoundary, 1),
    ] {
        let correlation = ItemCorrelation {
            family: ItemFamily::AgentMessage,
            source_key: SourceItemKey::AgentNamed("reply".to_owned()),
        };
        let facts = vec![
            boundary,
            Fact::ReplayedItem(TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body: DraftItemBody::Assistant(AssistantBody::Message {
                    text: BoundedText::whole("hello"),
                }),
            }),
            Fact::ReplayedItem(TypedItemFact::Completed { correlation }),
        ];
        assert_eq!(
            publisher.publish_commit(stamp(sequence), facts, 0).await,
            DurablePublicationOutcome::Shown
        );
        assert_eq!(
            writer
                .head(publisher.session_key())
                .await
                .unwrap()
                .map_or(0, |head| head.newest_event_number),
            count
        );
    }
    stop.cancel();
    worker.await.unwrap();
}
