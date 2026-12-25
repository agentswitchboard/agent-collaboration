#![cfg(test)]
//! Production session owners driven without any provider adapter.
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState, SessionId,
    SessionRef,
};
use provider_session_machines::{
    harness_lifecycle::{
        ActivationSetup, CreateAttempt, OpenSetup, SessionLifecycleFact, TransportRun,
    },
    session_lifecycle_machine::{CloseAttempt, RestoreVia, SessionLifecycle},
    session_owner::{
        CloseOutcome, DeliveryInput, OwnerInput, OwnerInputEvidence, PromptAdmission, RemoteEffect,
        RestoreDisposition, RunAttempt, SessionOwnerCommand, SessionOwnerReply, SteerOrigin,
    },
    session_turn_machine::{SessionTurn, TurnId},
};
use script::{
    ReplayCapture, SCRIPTED_SESSION, ScriptControls, ScriptObservation, ScriptedHarness,
    ScriptedWork,
};
use session_event_model::{
    InputId, PreparedPrompt, PromptContent, SessionEvent, SessionState, StopReason, TurnOutcome,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use switchboard_harness_controller::{
    ExternalProviderApprovalContext,
    session_owner_calls::{InputAcceptance, OwnedSettlement},
    session_owner_door::{
        OwnerDeliveryHandle, OwnerDoorError, SessionOwnerAddress, SessionOwnerDoor,
    },
    session_owner_scripted_harness_test_support as script,
};
use switchboard_session_events::{ProviderSessionEventHub, SessionRegistrationScopeLookup};
use switchboard_session_store::{ProviderOperationStore, store_fixture::StoreFixture};
use switchboard_session_store_contracts::ProviderOperationAdmission;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
mod session_owner_scripted_truthfulness_test;

async fn wait_for_publications(owner: &SessionOwnerAddress) {
    owner.drain_events_for_test().await;
    while !owner.publications_settled_for_test() {
        tokio::task::yield_now().await;
    }
    let status = owner.save_status_for_test();
    assert_eq!(status.unsaved, 0);
    assert_eq!(status.lost, 0);
}

struct NoCentralRegistration;
impl SessionRegistrationScopeLookup for NoCentralRegistration {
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
#[tokio::test]
async fn scripted_create_adopts_the_same_binding_through_the_production_door() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let endpoint = fixture.binding.endpoint.clone();
    let hub = Arc::new(ProviderSessionEventHub::new(
        fixture.clock.clone(),
        Arc::new(NoCentralRegistration),
    ));
    let mut journal = None;
    let door = Arc::new(SessionOwnerDoor::new(
        None,
        |tasks| {
            let (script, observations) = ScriptedHarness::new(tasks, ReplayCapture::Complete);
            journal = Some(observations);
            script
        },
        fixture.clock.clone(),
        (
            std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                fixture.store.clone(),
            )),
            Default::default(),
        ),
        hub.clone(),
        CancellationToken::new(),
        Default::default(),
    ));
    let mut journal = journal.expect("the production door built the scripted provider");
    let attempt = CreateAttempt(Uuid::now_v7());
    let operation = OperationId::try_from(attempt.0.to_string()).expect("create operation ID");
    fixture
        .store
        .lock()
        .await
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: ProviderOperationKind::ConversationCreate,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: fixture.binding.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .expect("admit create without a target");

    let Ok(created) = door
        .create_with_harness(
            endpoint.clone(),
            operation,
            OpenSetup {
                cwd: fixture.path.parent().expect("working directory").to_owned(),
                work_roots: Default::default(),
                scratch_folder: None,
                mcp_session_auth: None,
            },
            Default::default(),
            Default::default(),
        )
        .await
    else {
        panic!("creation did not settle through the production door");
    };
    assert_eq!(created.session.0, SCRIPTED_SESSION);
    assert!(created.settings_failure.is_none());
    let target = SessionRef {
        endpoint,
        session_id: SessionId::try_from(created.session.0).expect("created session ID"),
    };
    let adopted = door.existing(&target).expect("provider ID was adopted");
    let snapshot = adopted.snapshots().borrow().clone();
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        panic!("the adopted session did not become live");
    };
    let Some(ScriptObservation::Bound(owner)) = journal.recv().await else {
        panic!("creation did not receive its owner binding");
    };
    assert_eq!(snapshot.owner, owner);
    for expected in [
        ScriptObservation::CreateOpened(attempt),
        ScriptObservation::Configured(attempt),
        ScriptObservation::Activated(ActivationSetup::Created {
            attempt,
            generation,
        }),
        ScriptObservation::SkillsReported,
        ScriptObservation::LiveReported,
    ] {
        assert_eq!(journal.recv().await, Some(expected));
    }
    assert!(matches!(
        journal.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let board = ProviderIdentity::session_to_board(&target).expect("board session identity");
    assert_eq!(
        hub.live_state(&board)
            .await
            .expect("created session in the hub"),
        SessionState::Idle
    );
    door.shutdown().await;
}

pub(crate) struct ScriptedSession {
    fixture: StoreFixture<router_clock::ManualClock>,
    pub(crate) door: Arc<SessionOwnerDoor>,
    script: Arc<ScriptedHarness>,
    observations: mpsc::UnboundedReceiver<ScriptObservation>,
    pub(crate) target: SessionRef,
    pub(crate) hub: Arc<ProviderSessionEventHub>,
}

impl ScriptedSession {
    async fn with_saved_session(controls: ScriptControls) -> Self {
        let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
            chrono::DateTime::UNIX_EPOCH,
        )))
        .await;
        let target = fixture.record_session(SCRIPTED_SESSION).await;
        let hub = Arc::new(ProviderSessionEventHub::new(
            fixture.clock.clone(),
            Arc::new(NoCentralRegistration),
        ));
        let mut harness = None;
        let preparation =
            Arc::new(switchboard_harness_controller::session_owner_preparation_fixture::PreparationFixture::default());
        let door = Arc::new(SessionOwnerDoor::new(
            None,
            |tasks| {
                let (script, observations) =
                    ScriptedHarness::with_controls(tasks, ReplayCapture::Complete, controls);
                harness = Some((script.clone(), observations));
                script
            },
            fixture.clock.clone(),
            (
                std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
                    fixture.store.clone(),
                )),
                Default::default(),
            ),
            hub.clone(),
            CancellationToken::new(),
            preparation,
        ));
        let (script, observations) = harness.expect("the production door constructed its harness");
        Self {
            fixture,
            door,
            script,
            observations,
            target,
            hub,
        }
    }

    async fn load_saved(controls: ScriptControls) -> Self {
        let mut setup = Self::with_saved_session(controls).await;
        let owner = setup
            .door
            .open(setup.target.clone(), Default::default())
            .expect("bind the saved session through the production door");
        setup.restore(&owner).await;
        setup
            .observe(|event| matches!(event, ScriptObservation::LiveReported))
            .await;
        setup
    }

    pub(crate) fn owner(&self) -> Arc<SessionOwnerAddress> {
        self.door
            .existing(&self.target)
            .expect("the registered owner")
    }

    async fn observe(&mut self, select: impl Fn(&ScriptObservation) -> bool) -> ScriptObservation {
        loop {
            let event = self.observations.recv().await.expect("script observation");
            if select(&event) {
                return event;
            }
        }
    }

    async fn restore(&self, owner: &SessionOwnerAddress) {
        let restored = self.restore_settlement(owner).await;
        assert!(
            matches!(&restored.reply, SessionOwnerReply::RestoreFinished(result) if matches!(result.disposition, RestoreDisposition::Restored { .. })),
            "exact restore reply was {:?}",
            restored.reply
        );
    }

    pub(crate) async fn restore_settlement(&self, owner: &SessionOwnerAddress) -> OwnedSettlement {
        let load = record_operation(
            &self.fixture,
            &self.target,
            ProviderOperationKind::ConversationLoad,
        )
        .await;
        let persisted = self
            .fixture
            .store
            .lock()
            .await
            .session_record(&self.target)
            .await
            .expect("read the retained session")
            .expect("saved configuration");
        owner
            .restore_explicit(load, RestoreVia::Load, Box::new(persisted))
            .await
            .expect("the owner returns a restore result")
    }

    async fn input(&self, owner: &SessionOwnerAddress, turn: TurnId) -> OwnerInput {
        let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
            panic!("test input needs a live owner");
        };
        OwnerInput {
            generation,
            input: InputId::generate(),
            operation: record_operation(
                &self.fixture,
                &self.target,
                ProviderOperationKind::ConversationPrompt,
            )
            .await,
            turn,
        }
    }
}

async fn start_delivery(
    owner: &SessionOwnerAddress,
    input: OwnerInput,
    command: SessionOwnerCommand,
) -> OwnerDeliveryHandle {
    let content = PreparedPrompt::plain(vec![
        PromptContent::text("scripted input".into()).expect("fixture prompt"),
    ]);
    owner
        .start_delivery(input, content, command)
        .await
        .expect("owner admitted work")
}

pub(crate) async fn force_owner_failure(
    owner: &SessionOwnerAddress,
    generation: provider_session_machines::SessionGeneration,
) {
    let failure_guard = owner.fail_next_effect_reservation();
    let failure = owner
        .admit(SessionOwnerCommand::PlaceDelivery {
            input: OwnerInput {
                generation,
                input: InputId::generate(),
                operation: Uuid::now_v7(),
                turn: TurnId(Uuid::now_v7()),
            },
            delivery: DeliveryInput::Prompt {
                admission: PromptAdmission::Queue,
                selected: Vec::new(),
            },
        })
        .await
        .expect_err("the real owner cannot reserve a placement completion");
    assert!(matches!(failure, OwnerDoorError::OwnerStopped));
    drop(failure_guard);
}

async fn record_operation(
    fixture: &StoreFixture<router_clock::ManualClock>,
    target: &SessionRef,
    operation_kind: ProviderOperationKind,
) -> Uuid {
    let operation = Uuid::now_v7();
    let operation_id = OperationId::try_from(operation.to_string()).expect("operation ID");
    let mut store = fixture.store.lock().await;
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation_id.clone(),
            operation_kind,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: fixture.binding.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .expect("record operation admission");
    store
        .record_target(&operation_id, target, 0)
        .await
        .expect("record operation target");
    operation
}
