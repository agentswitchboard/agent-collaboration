//! Restore only sessions previously live on this profile after a child replacement.
use super::{AntigravityAccountPool, PoolError};
use provider_session_machines::session_owner::{RestoreDisposition, SessionOwnerReply};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptFenceAction {
    UseActive,
    RestorePinned,
}

impl AntigravityAccountPool {
    pub fn prompt_fence_action(
        &self,
        id: Uuid,
        session: &str,
        has_active_owner: bool,
    ) -> PromptFenceAction {
        if !has_active_owner && self.was_live(id, session) {
            PromptFenceAction::RestorePinned
        } else {
            PromptFenceAction::UseActive
        }
    }

    pub fn prompt_restore_decision(
        &self,
        reply: Option<&SessionOwnerReply>,
    ) -> Result<(), PoolError> {
        match reply {
            Some(SessionOwnerReply::RestoreFinished(result))
                if matches!(result.disposition, RestoreDisposition::Restored { .. }) =>
            {
                Ok(())
            }
            _ => Err(PoolError::Unavailable),
        }
    }
}
