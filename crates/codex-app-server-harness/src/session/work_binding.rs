//! Offers remain revocable until the caller's final question under the writer lock.
use super::{Binding, lock};
use crate::session::work_frame::{InputKind, Work};
use session_event_model::HarnessRequestPayloads;
use switchboard_harness_contracts::{
    ApprovalLease, ApprovalLeaseBinding, ApprovalLeaseRefusalReason, AuthorizationTarget,
    BeforeOfferApprovalLeaseRefusal, CancelDrainStart, CancelDrainWait, DispatchAuthorization,
    DispatchResult, ExactTurn, HandOverRefusal, HarnessBinding, HarnessContent,
    ObservedTurnApprovalLeaseRefusal, ProviderSettingKind, ReplyAdmission, ReservedWorkReply,
    RunRetirement, SettingOffer, SettingValueId, SteerIdlePolicy, TakeBackRefusal, TurnId,
    WorkOfferRefusal, WorkReply,
};
use switchboard_harness_shared_mechanics::run_ledger::{
    HandOverCheck, HandOverCommit, OfferRefusal,
};
use tokio::sync::mpsc;
impl<P: HarnessRequestPayloads> Binding<P> {
    fn install(
        &self,
        turn: ExactTurn,
        context: P::Context,
    ) -> Result<Box<dyn ApprovalLease>, ApprovalLeaseRefusalReason> {
        let state = lock(&self.route);
        if state.active.as_ref().is_none_or(|a| a.run != turn.run) {
            return Err(ApprovalLeaseRefusalReason::ContextUnavailable);
        }
        let session = state
            .session
            .clone()
            .ok_or(ApprovalLeaseRefusalReason::ContextUnavailable)?;
        drop(state);
        let lease = self
            .approvals
            .install_lease(session.0, turn.run, turn.turn, context)?;
        if lock(&self.route)
            .active
            .as_ref()
            .is_none_or(|a| a.run != turn.run)
        {
            return Err(ApprovalLeaseRefusalReason::ContextUnavailable);
        }
        Ok(Box::new(lease))
    }
    fn offer(
        &self,
        auth: DispatchAuthorization,
        turn: TurnId,
        kind: InputKind,
        content: HarnessContent<'_>,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        let new_turn = matches!(kind, InputKind::Prompt).then_some(turn);
        let frame = match content {
            HarnessContent::Input(blocks) => {
                let paths = lock(&self.route)
                    .active
                    .as_ref()
                    .map(|active| active.skills.clone())
                    .ok_or(WorkOfferRefusal::RouteUnavailable)?;
                let input = crate::session::prompt::encode_input(blocks, &lock(&paths))?;
                Work::Input {
                    auth: auth.clone(),
                    turn,
                    kind,
                    input,
                    reply,
                }
            }
            HarnessContent::Compaction(_) if new_turn.is_some() => Work::Compact {
                auth: auth.clone(),
                turn,
                reply,
            },
            HarnessContent::Compaction(_) => return Err(WorkOfferRefusal::PreparationFailed),
        };
        self.record_offer(auth, new_turn, frame)
    }
    fn record_offer(
        &self,
        auth: DispatchAuthorization,
        new_turn: Option<TurnId>,
        frame: Work,
    ) -> Result<(), WorkOfferRefusal> {
        lock(&self.route)
            .ledger
            .offer(auth, new_turn, frame)
            .map_err(|refused| match refused.refusal {
                OfferRefusal::RouteUnavailable => WorkOfferRefusal::RouteUnavailable,
                OfferRefusal::Closing => WorkOfferRefusal::RouteClosing,
                OfferRefusal::WorkDoesNotFitAuthorization => {
                    WorkOfferRefusal::WorkDoesNotFitAuthorization
                }
                OfferRefusal::OtherAuthorizationOffered => {
                    WorkOfferRefusal::OtherAuthorizationOffered
                }
                OfferRefusal::AuthorizationSequenceOnRecord => {
                    WorkOfferRefusal::AuthorizationSequenceOnRecord
                }
            })
    }
}
impl<P: HarnessRequestPayloads> ApprovalLeaseBinding<P::Context> for Binding<P> {
    fn install_approval_lease_before_offer(
        &self,
        turn: ExactTurn,
        context: P::Context,
    ) -> Result<Box<dyn ApprovalLease>, BeforeOfferApprovalLeaseRefusal> {
        self.install(turn, context)
            .map_err(BeforeOfferApprovalLeaseRefusal)
    }
    fn install_approval_lease_for_observed_turn(
        &self,
        turn: ExactTurn,
        context: P::Context,
    ) -> Result<Box<dyn ApprovalLease>, ObservedTurnApprovalLeaseRefusal> {
        let stale =
            || ObservedTurnApprovalLeaseRefusal(ApprovalLeaseRefusalReason::ContextUnavailable);
        let observed = lock(&self.route)
            .active
            .as_ref()
            .filter(|active| active.run == turn.run)
            .map(|active| active.observed_lease.clone())
            .ok_or_else(stale)?;
        if !observed.expects(turn.turn) {
            return Err(stale());
        }
        let lease = self
            .install(turn, context)
            .map_err(ObservedTurnApprovalLeaseRefusal)?;
        // The reader may complete the turn while the approval context is being prepared.
        let state = lock(&self.route);
        if state
            .active
            .as_ref()
            .is_none_or(|active| active.run != turn.run)
            || !observed.install(turn, self.inputs.clock.monotonic_now())
        {
            return Err(stale());
        }
        Ok(lease)
    }
}
impl<P: HarnessRequestPayloads> HarnessBinding for Binding<P> {
    fn offer_prompt(
        &self,
        auth: DispatchAuthorization,
        turn: TurnId,
        content: HarnessContent<'_>,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.offer(auth, turn, InputKind::Prompt, content, reply)
    }
    fn offer_steer(
        &self,
        auth: DispatchAuthorization,
        content: HarnessContent<'_>,
        idle: SteerIdlePolicy,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        let AuthorizationTarget::ExistingTurn { turn } = auth.target else {
            return Err(WorkOfferRefusal::WorkDoesNotFitAuthorization);
        };
        self.offer(auth, turn, InputKind::Steer(idle), content, reply)
    }
    fn offer_setting(
        &self,
        auth: DispatchAuthorization,
        kind: ProviderSettingKind,
        value: SettingValueId,
        reply: ReservedWorkReply,
    ) -> Result<SettingOffer, WorkOfferRefusal> {
        let frame = Work::SetSetting {
            auth: auth.clone(),
            kind,
            value,
            reply,
        };
        self.record_offer(auth, None, frame)?;
        Ok(SettingOffer::Offered)
    }
    fn hand_over(
        &self,
        auth: &DispatchAuthorization,
        still_requested: &mut dyn FnMut() -> bool,
    ) -> Result<DispatchResult, HandOverRefusal> {
        let mut state = lock(&self.route);
        let sender = state.active.as_ref().map(|a| a.sender.clone());
        let checked = state
            .ledger
            .check_hand_over(auth)
            .map_err(|_| HandOverRefusal::NoSuchOffer)?;
        let ready = match checked {
            HandOverCheck::Settled(result) => return Ok(result),
            HandOverCheck::Ready(ready) => ready,
        };
        let sender = sender.ok_or(HandOverRefusal::WriterStopped)?;
        let permit = sender.try_reserve().map_err(|e| match e {
            mpsc::error::TrySendError::Closed(_) => HandOverRefusal::WriterStopped,
            mpsc::error::TrySendError::Full(_) => HandOverRefusal::WriterFull,
        })?;
        match ready.commit(still_requested()) {
            HandOverCommit::Unsent(result) => Ok(result),
            HandOverCommit::Send { frame, .. } => {
                permit.send(frame);
                Ok(DispatchResult::Taken(auth.clone()))
            }
        }
    }
    fn take_back(
        &mut self,
        auth: &DispatchAuthorization,
    ) -> Result<DispatchResult, TakeBackRefusal> {
        self.drains.discard(auth);
        lock(&self.route)
            .ledger
            .revoke(auth)
            .ok_or(TakeBackRefusal::NoRecord)
    }
    fn begin_cancel(
        &mut self,
        auth: DispatchAuthorization,
        reserve: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
        retired: RunRetirement,
    ) -> CancelDrainStart {
        let Some(id) = lock(&self.route).session.clone() else {
            return CancelDrainStart::AlreadyDrained;
        };
        self.drains
            .begin_work(&id.0, auth, reserve, &self.tasks, retired)
    }
    fn send_cancel(
        &mut self,
        auth: DispatchAuthorization,
        wait: CancelDrainWait,
    ) -> DispatchResult {
        let drain = self.drains.take_report(&auth, wait);
        let AuthorizationTarget::ExistingTurn { turn } = auth.target else {
            return DispatchResult::DefinitelyUnsent(auth);
        };
        let mut route = lock(&self.route);
        if route
            .ledger
            .offer(auth.clone(), None, Work::Interrupt(turn))
            .is_err()
        {
            return DispatchResult::DefinitelyUnsent(auth);
        }
        drop(route);
        match self.hand_over(&auth, &mut || true) {
            Ok(
                DispatchResult::Taken(authorization) | DispatchResult::AlreadyTaken(authorization),
            ) => DispatchResult::CancelTaken {
                authorization,
                drain,
            },
            Ok(result) => result,
            Err(_) => {
                let _revoked = self.take_back(&auth);
                DispatchResult::DefinitelyUnsent(auth)
            }
        }
    }
}
