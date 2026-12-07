#![forbid(unsafe_code)]
//! A real managed ACP owner held busy or cancelling, for the push-delivery overlap tests.
//! The provider records each prompt and never answers it, even after a cancel, so the
//! owner's turn stays where the test put it.

use std::sync::Arc;

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationPromptRequest, MessageContent, MessageDelivery, MessageText, OperationId,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_turn_machine::SessionTurn,
};

use crate::{ExternalProviderSupervisor, external_provider_supervisor::RestoreRig};

/// The session id the managed owner runs, which a terminal record may also claim.
pub(crate) const MANAGED_SESSION: &str = "saved-session";

pub(crate) struct LiveManagedOwner {
    rig: RestoreRig,
    pub(crate) supervisor: Arc<ExternalProviderSupervisor>,
}

impl LiveManagedOwner {
    /// A live owner whose foreground turn is running.
    pub(crate) async fn busy() -> Self {
        let rig = RestoreRig::new();
        rig.seed_session().await;
        let (supervisor, _store) = rig.open_with_store_and_behaviors(&["silent-prompts"]).await;
        rig.assert_loads(&supervisor).await;
        let supervisor = Arc::new(supervisor);
        supervisor
            .prompt(ConversationPromptRequest {
                delivery: MessageDelivery::Auto,
                input_id: None,
                operation_id: OperationId::generate(),
                target: rig.target.clone(),
                generation: None,
                requested_by: rig.target.clone().into(),
                approver: rig.target.clone().into(),
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from("held foreground".to_owned()).expect("text"),
                },
            })
            .await
            .expect("foreground admitted");
        let owner = Self { rig, supervisor };
        owner
            .wait_for_turn(|turn| matches!(turn, SessionTurn::Running { .. }))
            .await;
        // The provider has the prompt before anything is cancelled or counted.
        while owner.recorded_prompts() == 0 {
            tokio::task::yield_now().await;
        }
        owner
    }

    /// A live owner whose foreground turn was cancelled and has not yet ended.
    pub(crate) async fn cancelling() -> Self {
        let owner = Self::busy().await;
        let session = owner
            .supervisor
            .session_owner_for(&owner.rig.target)
            .expect("live owner");
        let snapshot = owner
            .supervisor
            .owner_session_snapshot(&owner.rig.target)
            .expect("live snapshot");
        let (SessionLifecycle::Live { generation }, SessionTurn::Running { turn }) =
            (snapshot.lifecycle, snapshot.turn)
        else {
            panic!("the foreground turn is running on a live owner");
        };
        session
            .cancel_turn(generation, turn)
            .await
            .expect("cancel dispatched")
            .expect("cancel receipt");
        owner
            .wait_for_turn(|turn| matches!(turn, SessionTurn::Cancelling { .. }))
            .await;
        owner
    }

    async fn wait_for_turn(&self, reached: impl Fn(&SessionTurn) -> bool) {
        self.supervisor
            .session_owner_for(&self.rig.target)
            .expect("live owner")
            .snapshots()
            .wait_for(|snapshot| reached(&snapshot.turn))
            .await
            .expect("owner snapshots");
    }

    pub(crate) fn turn(&self) -> SessionTurn {
        self.supervisor
            .owner_session_snapshot(&self.rig.target)
            .expect("live snapshot")
            .turn
    }

    /// How many prompts the provider has received over the wire.
    pub(crate) fn wire_prompts(&self) -> usize {
        self.rig.wire_receipt()["prompts"]
            .as_array()
            .map_or(0, Vec::len)
    }

    /// The provider writes its receipt as it answers, so it may not exist yet.
    fn recorded_prompts(&self) -> usize {
        std::fs::read(self.rig.root.path().join("wire.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|wire| wire["prompts"].as_array().map(Vec::len))
            .unwrap_or(0)
    }

    pub(crate) async fn shutdown(self) {
        self.supervisor.shutdown().await.expect("shutdown");
    }
}
