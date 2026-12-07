//! The real ACP item projection and the reader's own fact conversions, for composed tests
//! that drive a session owner and hub without starting an agent process.
//!
//! Each `session/update` body passes through `ProviderItemProjection` into the same buffer
//! the reader drains. Live facts are converted exactly as the reader reports them, and a
//! load's history is split exactly as the restore reports it. Only the SDK transport and
//! the reader's turn loop are left out.

use std::sync::Arc;

use agent_client_protocol::schema::v1::SessionUpdate;
use provider_session_machines::{
    SessionGeneration, harness_lifecycle::SessionLifecycleFact, session_turn_machine::TurnId,
};
use switchboard_harness_contracts::ReplayCompleteness;

use crate::owner_wire::owner_session_stream::{ProjectionBuffer, ReplayedSessionFacts};
use crate::provider_item_projection::ProviderItemProjection;
use crate::{ExternalProviderRuntimeError, ProviderBehavior, SessionEventSink};

pub struct AcpProjectionFixture {
    projection: ProviderItemProjection,
    buffer: Arc<ProjectionBuffer>,
}

impl AcpProjectionFixture {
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

    /// Project one ACP `session/update` body (the notification's `update` object).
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

    /// The projected history, split as a load reports its replay.
    pub fn take_replay(&self) -> Result<ReplayedSessionFacts, ExternalProviderRuntimeError> {
        ReplayedSessionFacts::from_projected(self.buffer.take(), ReplayCompleteness::Complete)
    }
}
