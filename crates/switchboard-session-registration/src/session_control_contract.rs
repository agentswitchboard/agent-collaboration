//! Verified caller, bound target and outcomes shared by commands and recovery.
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{AttachmentGeneration, SessionTime};
use switchboard_session_store_contracts::{ProviderRegistrationAttachment, SessionDesiredState};
use workspace_ids::CentralSessionId;

/// The transport has already verified the owner socket or bound the Hop 1 session.
#[derive(Clone, Copy)]
pub enum SessionControlCaller<'a> {
    RouterOperator,
    Session(&'a SessionRef),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionCloseSaved {
    Closed,
    AlreadyClosed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionReopenSaved {
    Reopened,
    AlreadyOpen,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionCloseReopenError {
    #[error("only the owner or starting parent can close or reopen this session")]
    NotAuthorized,
    #[error("session archived")]
    SessionArchived,
    #[error("session ended")]
    SessionEnded,
    #[error("session closed — reopen explicitly before loading or prompting")]
    SessionClosed,
    #[error("no such session")]
    NoSuchSession,
    #[error("session control unavailable")]
    Unavailable,
    #[error("session change outcome unknown. Check the saved state before retrying")]
    OutcomeUnknown,
}

use SessionCloseReopenError as Failure;

pub(crate) fn closed_state(time: &SessionTime) -> Result<SessionDesiredState, Failure> {
    let closed_at_ms = time
        .as_str()
        .parse::<chrono::DateTime<chrono::Utc>>()
        .map_err(|_| Failure::OutcomeUnknown)?
        .timestamp_millis();
    if closed_at_ms < 0 {
        return Err(Failure::OutcomeUnknown);
    }
    Ok(SessionDesiredState::Closed { closed_at_ms })
}

pub(crate) struct SessionControlTarget {
    pub(crate) session: SessionRef,
    pub(crate) central_id: CentralSessionId,
    pub(crate) address: workspace_ids::SessionRef,
    pub(super) generation: AttachmentGeneration,
    // Managed sessions save their state in the provider store. Only a chat
    // with no managed row can use its credential as the durable mirror.
    pub(super) attachment: Option<ProviderRegistrationAttachment>,
}

impl SessionControlTarget {
    pub(super) fn matches_reply(
        &self,
        target: Option<(&CentralSessionId, &workspace_ids::SessionRef)>,
    ) -> Result<(), Failure> {
        if target.is_some_and(|(id, address)| id != &self.central_id || address != &self.address) {
            return Err(Failure::OutcomeUnknown);
        }
        Ok(())
    }
}
