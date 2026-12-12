//! Restore only sessions previously live on this profile after a child replacement.
use provider_session_machines::session_owner::{RestoreDisposition, SessionOwnerReply};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptFenceAction {
    UseActive,
    RestorePinned,
}

pub(crate) fn decide_prompt_fence(was_live: bool, has_active_owner: bool) -> PromptFenceAction {
    if was_live && !has_active_owner {
        PromptFenceAction::RestorePinned
    } else {
        PromptFenceAction::UseActive
    }
}

pub(crate) fn is_restored_reply(reply: Option<&SessionOwnerReply>) -> bool {
    matches!(
        reply,
        Some(SessionOwnerReply::RestoreFinished(result))
            if matches!(result.disposition, RestoreDisposition::Restored { .. })
    )
}
