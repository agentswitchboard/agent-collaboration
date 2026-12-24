//! The managed notice's writer fence and take-time evidence.

use provider_session_machines::harness_lifecycle::HandOverRefusal;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{
        DispatchAuthorization, DispatchResult, HarnessBinding, OwnerAddress, SessionSnapshot,
    },
    session_turn_machine::TurnId,
};
use std::sync::{Arc, OnceLock};

pub trait NoticeTakeGate: Send + Sync {
    fn while_live(
        &self,
        take: &mut dyn FnMut() -> Result<DispatchResult, HandOverRefusal>,
    ) -> Option<Result<DispatchResult, HandOverRefusal>>;

    fn can_take_at(
        &self,
        clock: &dyn router_clock::RuntimeClock,
        taken_at: chrono::DateTime<chrono::Utc>,
    ) -> bool;
}

#[derive(Clone, Copy)]
pub struct NoticeRun {
    pub owner: OwnerAddress,
    pub generation: SessionGeneration,
    pub placement: NoticePlacement,
}

#[derive(Clone, Copy)]
pub enum NoticePlacement {
    Direct,
    Steer(TurnId),
}

pub fn notice_waits_for_session(snapshot: &SessionSnapshot) -> bool {
    use session_event_model::SessionState;
    matches!(
        snapshot.projection.state,
        SessionState::RequiresAction { .. } | SessionState::AuthenticationRequired
    )
}

#[derive(Clone)]
pub struct NoticeWriterTake {
    notice: Arc<dyn NoticeTakeGate>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    taken_at: Arc<OnceLock<chrono::DateTime<chrono::Utc>>>,
    snapshots: tokio::sync::watch::Receiver<SessionSnapshot>,
}

impl NoticeWriterTake {
    pub fn new(
        notice: Arc<dyn NoticeTakeGate>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        snapshots: tokio::sync::watch::Receiver<SessionSnapshot>,
    ) -> Self {
        Self {
            notice,
            clock,
            taken_at: Arc::new(OnceLock::new()),
            snapshots,
        }
    }

    pub fn taken_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        self.taken_at.get().copied()
    }

    pub(crate) fn take(
        &self,
        authorization: &DispatchAuthorization,
        binding: &dyn HarnessBinding,
    ) -> Option<DispatchResult> {
        let mut checked_at = None;
        let result = self.notice.while_live(&mut || {
            binding.hand_over(authorization, &mut || {
                let taken_at = self.clock.utc_now();
                if !self.notice.can_take_at(self.clock.as_ref(), taken_at)
                    || notice_waits_for_session(&self.snapshots.borrow())
                {
                    return false;
                }
                checked_at = Some(taken_at);
                true
            })
        });
        let result = match result {
            Some(result) => result,
            None => binding.hand_over(authorization, &mut || false),
        }
        .ok()?;
        if matches!(result, DispatchResult::Taken(_))
            && let Some(taken_at) = checked_at
        {
            let _ = self.taken_at.set(taken_at);
        }
        Some(result)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExactTurnSteer {
    Named {
        run: provider_session_machines::harness_lifecycle::TransportRun,
        turn: TurnId,
    },
    Auto {
        turn: TurnId,
    },
}
