//! The real ACP item projection and the reader's own fact conversions, for composed tests
//! that drive a session owner and hub without starting an agent process.
//!
//! A load's history goes through the production load replay, which recovers each turn
//! from the agent's history and reports events and typed items in one order, exactly as a
//! restore reports it. The live stream then continues on the projection the replay left,
//! as the reader does, and its facts are converted exactly as the reader reports them.
//! Only the SDK transport and the reader's turn loop are left out.

use std::sync::Arc;

use agent_client_protocol::{Dispatch, UntypedMessage, schema::v1::SessionUpdate};
use provider_session_machines::{
    ProviderSettingsCatalog, SessionGeneration, harness_lifecycle::SessionLifecycleFact,
    session_turn_machine::TurnId,
};

use crate::owner_session_replay::replay_queued_session_updates;
use crate::owner_wire::owner_session_stream::{ProjectionBuffer, ReplayedSessionFacts};
use crate::provider_item_projection::ProviderItemProjection;
use crate::{ExternalProviderRuntimeError, ProviderBehavior, SessionEventSink};

pub struct AcpProjectionFixture {
    projection: ProviderItemProjection,
    buffer: Arc<ProjectionBuffer>,
}

impl AcpProjectionFixture {
    /// A fresh projection for a session that was created, not loaded.
    #[must_use]
    pub fn new(session_id: &str, behavior: Arc<dyn ProviderBehavior>) -> Self {
        let buffer = Arc::new(ProjectionBuffer::default());
        Self {
            projection: ProviderItemProjection::new(
                session_id.to_owned(),
                Arc::clone(&buffer) as Arc<dyn SessionEventSink>,
                behavior,
            ),
            buffer,
        }
    }

    /// Load `history` (each the `update` object of a `session/update` notification)
    /// through the production load replay. Returns the replayed facts as a restore reports
    /// them, and the fixture holding the projection the live stream continues on.
    pub fn load(
        session_id: &str,
        behavior: Arc<dyn ProviderBehavior>,
        history: &[serde_json::Value],
    ) -> Result<(Self, ReplayedSessionFacts), ExternalProviderRuntimeError> {
        let (sender, mut updates) = tokio::sync::mpsc::unbounded_channel();
        for update in history {
            let notification = UntypedMessage::new(
                "session/update",
                serde_json::json!({ "sessionId": session_id, "update": update }),
            )
            .map_err(|_| ExternalProviderRuntimeError::FrameDecodeFailure)?;
            sender
                .send(Dispatch::Notification(notification))
                .map_err(|_| ExternalProviderRuntimeError::TransportFailure)?;
        }
        drop(sender);
        let buffer = Arc::new(ProjectionBuffer::default());
        let (projection, completeness) = replay_queued_session_updates(
            session_id.to_owned(),
            &mut updates,
            Arc::clone(&buffer) as Arc<dyn SessionEventSink>,
            behavior,
            &mut ProviderSettingsCatalog::default(),
        )?;
        let replayed = ReplayedSessionFacts::from_projected(buffer.take(), completeness)?;
        Ok((Self { projection, buffer }, replayed))
    }

    /// Project one live ACP `session/update` body (the notification's `update` object).
    pub fn observe(
        &mut self,
        update: &serde_json::Value,
    ) -> Result<(), ExternalProviderRuntimeError> {
        let typed: SessionUpdate = serde_json::from_value(update.clone())
            .map_err(|_| ExternalProviderRuntimeError::FrameDecodeFailure)?;
        self.projection
            .observe(&typed, Some(update))
            .map_err(|_| ExternalProviderRuntimeError::PromptOutputLimitExceeded)
    }

    /// The turn's end, as the reader projects it: open items are completed.
    pub fn finish_turn(&mut self) -> Result<(), ExternalProviderRuntimeError> {
        self.projection
            .finish()
            .map_err(|_| ExternalProviderRuntimeError::PromptOutputLimitExceeded)
    }

    /// The projected live facts, converted as the reader reports them for `run` and `turn`.
    #[must_use]
    pub fn take_live(
        &self,
        run: SessionGeneration,
        turn: Option<TurnId>,
    ) -> Vec<SessionLifecycleFact> {
        self.buffer
            .take()
            .into_iter()
            .map(|fact| fact.into_live_fact(run, turn))
            .collect()
    }
}
