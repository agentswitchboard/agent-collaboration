//! After Central ends an open session, a restart can find only the saved generation.
use super::{
    DriverScenario, ExternalProviderSupervisor, NoPeer, run_driver, unbound_close::conversations,
};
use crate::{
    provider_schedule_delivery::managed_schedule_runner,
    recipient_session_inventory::ManagedProviderSessionInventory,
};
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationFailureKind as Kind, ConversationPromptRequest,
    MessageContent, MessageDelivery, OperationId, ProviderOperationEffect, SessionRef,
};
use collaboration_runtime::scheduled_prompt_runner::ScheduledPromptOutcomes;
use collaboration_service::collaboration_application::ConversationFailure;
use std::sync::{Arc, Mutex};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunOutcome, StartFailureReason};
use switchboard_message_custody::recipient_sessions::{
    CombinedRecipientSessionDirectory, DeliveryKind, RecipientSessionAnswer,
    RecipientSessionDirectory, RecipientSessionSources, SavedDelivery, SessionInventory,
    UnavailableSessionInventory,
};
use switchboard_session_store_contracts::SavedSessionCommand;

#[tokio::test]
async fn an_interrupted_archive_blocks_work_offline_until_catch_up_confirms_the_ending() {
    Box::pin(run_driver(DriverScenario::InterruptedOpenArchive)).await;
}

#[derive(Default)]
struct ScheduleAnswers(Mutex<Vec<ScheduleRunOutcome>>);
impl ScheduledPromptOutcomes for ScheduleAnswers {
    fn mark_submission_started(&self) {
        panic!("scheduled prompt reached submission");
    }
    fn report(&self, outcome: ScheduleRunOutcome) -> futures_util::future::BoxFuture<'_, ()> {
        self.0.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

pub(super) async fn assert_blocked(
    supervisor: &Arc<ExternalProviderSupervisor>,
    target: &SessionRef,
    archived: bool,
) {
    let store = supervisor.services.fixture_store.clone();
    let record = store
        .lock()
        .await
        .session_record(target)
        .await
        .unwrap()
        .expect("still visible");
    let id = String::from(target.session_id.clone());
    let expected = if archived {
        Kind::SessionArchived
    } else {
        Kind::Unavailable
    };
    let conversations = conversations(supervisor, target);
    let load = ConversationLoadRequest {
        operation_id: OperationId::generate(),
        target: target.clone(),
        generation: None,
        working_directory: record.working_directory,
        requested_policy: record.requested_policy,
        requested_by: record.created_by.clone(),
        approver: record.approver.clone(),
    };
    let prompt = ConversationPromptRequest {
        delivery: MessageDelivery::Auto,
        operation_id: OperationId::generate(),
        input_id: None,
        target: target.clone(),
        generation: None,
        requested_by: record.created_by,
        approver: record.approver,
        prompt: MessageContent::HumanUser {
            text: "must not start".to_owned().try_into().unwrap(),
        },
    };
    for answer in [
        conversations.conversation_load(load).await,
        conversations.conversation_prompt(prompt).await,
    ] {
        let Err(ConversationFailure::Operation(failure)) = answer else {
            panic!("expected saved-state refusal: {answer:?}")
        };
        assert_eq!(failure.kind, expected);
        assert_eq!(failure.effect, ProviderOperationEffect::None);
    }
    for command in [SavedSessionCommand::Load, SavedSessionCommand::Prompt] {
        let failure = supervisor
            .authorize_provider_work(target, command)
            .await
            .unwrap_err();
        assert_eq!(failure.kind, expected);
        assert_eq!(failure.effect, ProviderOperationEffect::None);
    }
    let inventory = ManagedProviderSessionInventory::new(
        target.endpoint.service_id.clone(),
        Some(store.clone()),
        Some(supervisor.clone()),
    )
    .unwrap();
    for kind in [DeliveryKind::Message, DeliveryKind::Wake] {
        assert_eq!(
            inventory.saved_delivery(&id.parse().unwrap(), kind).await,
            if archived {
                SavedDelivery::Closed
            } else {
                SavedDelivery::Unavailable
            }
        );
    }
    let directory = Arc::new(CombinedRecipientSessionDirectory::new(
        RecipientSessionSources {
            codex: Arc::new(UnavailableSessionInventory),
            managed_providers: Arc::new(inventory),
            claude_terminal: Arc::new(UnavailableSessionInventory),
            antigravity_cli: Arc::new(UnavailableSessionInventory),
        },
    ));
    assert_eq!(
        directory
            .query_recipient_session(&id.parse().unwrap())
            .await,
        if archived {
            RecipientSessionAnswer::SessionClosed
        } else {
            RecipientSessionAnswer::CouldNotTell
        }
    );
    crate::composite_wake_delivery::tests::assert_saved_wake(directory, &id, archived).await;
    let hub = Arc::new(collaboration_service::JoinedSessionEventHub::new(
        supervisor.services.owner_hub.clone(),
        Arc::new(switchboard_session_store::SharedSessionStore::new(store)),
    ));
    let answers = ScheduleAnswers::default();
    managed_schedule_runner(
        supervisor.clone(),
        Arc::new(NoPeer),
        hub,
        supervisor.services.fixture_store.clone(),
    )
    .execute(&id, "must not start", &answers)
    .await;
    let reason = if archived {
        StartFailureReason::SessionBlocked
    } else {
        StartFailureReason::InternalFault
    };
    assert_eq!(
        *answers.0.lock().unwrap(),
        [ScheduleRunOutcome::StartFailed { reason }]
    );
    assert!(supervisor.owner_session_snapshot(target).is_none());
}
