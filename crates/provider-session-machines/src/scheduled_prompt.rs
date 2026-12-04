#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exact live-owner eligibility for a scheduled, non-queued prompt.

use session_event_model::{InteractionKind, SessionState};

use crate::{
    SessionGeneration,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{OwnerAddress, SessionSnapshot},
    session_turn_machine::SessionTurn,
};

pub struct ScheduledPromptRun {
    pub owner: OwnerAddress,
    pub generation: SessionGeneration,
}

pub enum ScheduledPromptRefusal {
    BlockedOnApproval,
    Busy,
}

pub fn scheduled_prompt_run(
    snapshot: &SessionSnapshot,
) -> Result<ScheduledPromptRun, ScheduledPromptRefusal> {
    if matches!(&snapshot.projection.state, SessionState::RequiresAction { pending }
        if pending.iter().any(|interaction| interaction.kind() == InteractionKind::Approval))
    {
        return Err(ScheduledPromptRefusal::BlockedOnApproval);
    }
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        return Err(ScheduledPromptRefusal::Busy);
    };
    if snapshot.turn != SessionTurn::Idle || snapshot.foreground.is_some() {
        return Err(ScheduledPromptRefusal::Busy);
    }
    Ok(ScheduledPromptRun {
        owner: snapshot.owner,
        generation,
    })
}
