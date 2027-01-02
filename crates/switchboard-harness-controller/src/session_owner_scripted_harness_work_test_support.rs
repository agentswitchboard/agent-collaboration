#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A broken test fixture must fail the calling test"
)]
//! Work offers and evidence for the scripted harness.

use super::{
    OfferedWorkKind, ScriptObservation, ScriptedBinding, ScriptedHarness, ScriptedSetting,
    ScriptedWork, lock, record,
};
use crate::session_owner_calls::OwnedSettlement;
use provider_session_machines::{
    ProviderSettingKind,
    harness_lifecycle::{HandOverRefusal, HarnessContent, RunRetirement, SlotEvidence, WorkReply},
    session_owner::{
        AuthorizationTarget, CancelDrainReport, CancelDrainStart, CancelDrainWait,
        CancelReservationRefusal, DispatchAuthorization, DispatchResult, HarnessBinding,
        OwnerIncarnation, OwnerInput, PromptCompletion, ReplyAdmission, ReservedWorkReply,
        SessionOwnerReply, SettingObservation, SettingOffer, SteerIdlePolicy, TakeBackRefusal,
        WireOutcome, WorkOfferRefusal,
    },
    session_setting_machine::SettingValueId,
    session_turn_machine::TurnId,
};
use session_event_model::StopReason;
use std::sync::atomic::Ordering;
use tokio::sync::{mpsc, oneshot};

impl HarnessBinding for ScriptedBinding {
    fn offer_prompt(
        &self,
        authorization: DispatchAuthorization,
        _turn: TurnId,
        _content: HarnessContent<'_>,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.record_work_offer(authorization, OfferedWorkKind::Prompt, reply)
    }

    fn offer_steer(
        &self,
        authorization: DispatchAuthorization,
        _content: HarnessContent<'_>,
        _idle: SteerIdlePolicy,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        if !matches!(
            self.controls.work,
            ScriptedWork::RefuseObservedLease | ScriptedWork::CoalescePromptAndSteer
        ) {
            return Err(WorkOfferRefusal::RouteUnavailable);
        }
        self.record_work_offer(authorization, OfferedWorkKind::Steer, reply)
    }

    fn offer_setting(
        &self,
        authorization: DispatchAuthorization,
        _kind: ProviderSettingKind,
        _value: SettingValueId,
        reply: ReservedWorkReply,
    ) -> Result<SettingOffer, WorkOfferRefusal> {
        match self.controls.setting {
            ScriptedSetting::Unavailable => Err(WorkOfferRefusal::SettingSetterUnavailable),
            ScriptedSetting::UnknownReply | ScriptedSetting::ConfirmedReply(_) => {
                self.record_work_offer(authorization, OfferedWorkKind::Setting, reply)?;
                Ok(SettingOffer::Offered)
            }
        }
    }

    fn hand_over(
        &self,
        authorization: &DispatchAuthorization,
        still_requested: &mut dyn FnMut() -> bool,
    ) -> Result<DispatchResult, HandOverRefusal> {
        let mut state = lock(&self.state);
        let Some((authorization, kind, reply)) =
            state.offered.take_if(|offer| &offer.0 == authorization)
        else {
            return Err(HandOverRefusal::NoSuchOffer);
        };
        if !still_requested() {
            state.record_slot(&authorization, SlotEvidence::Revoked);
            return Ok(DispatchResult::DefinitelyUnsent(authorization));
        }
        if self.controls.work == ScriptedWork::UnavailableRecovery
            || (kind == OfferedWorkKind::Prompt
                && self
                    .controls
                    .hold_next_prompt_take
                    .swap(false, Ordering::SeqCst))
        {
            record(
                &self.journal,
                ScriptObservation::PromptHeld(authorization.clone()),
            );
            state.offered = Some((authorization, kind, reply));
            return Err(HandOverRefusal::WriterStopped);
        }
        if kind == OfferedWorkKind::Steer
            && self.controls.work == ScriptedWork::CoalescePromptAndSteer
        {
            let AuthorizationTarget::ExistingTurn { turn } = authorization.target else {
                state.offered = Some((authorization, kind, reply));
                return Err(HandOverRefusal::NoSuchOffer);
            };
            if state.steer_reply.is_some() {
                state.offered = Some((authorization, kind, reply));
                return Err(HandOverRefusal::WriterFull);
            }
            state.record_slot(&authorization, SlotEvidence::Taken);
            state.steer_reply = Some((authorization.clone(), reply));
            record(
                &self.journal,
                ScriptObservation::SteerTaken(authorization.clone(), turn),
            );
            return Ok(DispatchResult::Taken(authorization));
        }
        state.record_slot(&authorization, SlotEvidence::Taken);
        match kind {
            OfferedWorkKind::Setting => {
                record(
                    &self.journal,
                    ScriptObservation::SettingTaken(authorization.clone()),
                );
                reply.send(WorkReply::Dispatch(DispatchResult::SettingFinished {
                    authorization: authorization.clone(),
                    observation: match self.controls.setting {
                        ScriptedSetting::ConfirmedReply(value) => {
                            SettingObservation::Applied(SettingValueId(value.into()))
                        }
                        ScriptedSetting::UnknownReply => SettingObservation::Unknown,
                        ScriptedSetting::Unavailable => return Err(HandOverRefusal::NoSuchOffer),
                    },
                }));
                return Ok(DispatchResult::Taken(authorization));
            }
            OfferedWorkKind::Prompt => {}
            OfferedWorkKind::Steer => {
                let turn = TurnId(uuid::Uuid::now_v7());
                record(
                    &self.journal,
                    ScriptObservation::SteerTaken(authorization.clone(), turn),
                );
                reply.send(WorkReply::Dispatch(DispatchResult::SteerStartedNewTurn {
                    authorization: authorization.clone(),
                    turn,
                }));
                return Ok(DispatchResult::Taken(authorization));
            }
        }
        if self.controls.work == ScriptedWork::ReceivedOnly {
            record(
                &self.journal,
                ScriptObservation::PromptReceived(authorization.clone()),
            );
            return Ok(DispatchResult::Received(authorization));
        }
        record(
            &self.journal,
            ScriptObservation::PromptTaken(authorization.clone()),
        );
        if self.controls.work == ScriptedWork::Complete {
            finish_prompt(authorization.clone(), reply);
        } else {
            state.prompt_reply = Some((authorization.clone(), reply));
            if let (Some(policy), Some((turn, context))) =
                (&self.controls.policy, state.approval.take())
            {
                state.pending_request = Some(super::loss::PendingRequest::start(
                    &self.tasks,
                    policy.clone(),
                    turn,
                    context,
                ));
            }
        }
        Ok(DispatchResult::Taken(authorization))
    }

    fn take_back(
        &mut self,
        authorization: &DispatchAuthorization,
    ) -> Result<DispatchResult, TakeBackRefusal> {
        let mut state = lock(&self.state);
        if state
            .dispatches
            .iter()
            .any(|(recorded, slot)| recorded == authorization && *slot == SlotEvidence::Taken)
        {
            return Ok(DispatchResult::AlreadyTaken(authorization.clone()));
        }
        let (authorization, _, _) = state
            .offered
            .take_if(|offer| &offer.0 == authorization)
            .ok_or(TakeBackRefusal::NoRecord)?;
        state.record_slot(&authorization, SlotEvidence::Revoked);
        Ok(DispatchResult::Revoked(authorization))
    }

    fn begin_cancel(
        &mut self,
        authorization: DispatchAuthorization,
        reserve: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
        _retired: RunRetirement,
    ) -> CancelDrainStart {
        if !self.controls.hold_cancel_drain {
            record(&self.journal, ScriptObservation::CancelBegun(authorization));
            return CancelDrainStart::AlreadyDrained;
        }
        let result = match reserve() {
            ReplyAdmission::Reserved(reply) => {
                let mut state = lock(&self.state);
                assert!(state.cancel_drain_reply.is_none());
                state.cancel_drain_reply = Some((authorization.clone(), reply));
                CancelDrainStart::Waiting
            }
            ReplyAdmission::OwnerStopped => {
                CancelDrainStart::Refused(CancelReservationRefusal::Stopped)
            }
        };
        record(&self.journal, ScriptObservation::CancelBegun(authorization));
        result
    }

    fn send_cancel(
        &mut self,
        authorization: DispatchAuthorization,
        _wait: CancelDrainWait,
    ) -> DispatchResult {
        record(
            &self.journal,
            ScriptObservation::CancelSent(authorization.clone()),
        );
        DispatchResult::CancelTaken {
            authorization,
            drain: CancelDrainReport::Drained,
        }
    }
}

impl ScriptedBinding {
    fn record_work_offer(
        &self,
        authorization: DispatchAuthorization,
        kind: OfferedWorkKind,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        let mut state = lock(&self.state);
        if authorization.incarnation != self.address.incarnation
            || state.active != Some(authorization.run)
        {
            return Err(WorkOfferRefusal::RouteUnavailable);
        }
        if state.offered.is_some() {
            return Err(WorkOfferRefusal::OtherAuthorizationOffered);
        }
        state.record_slot(&authorization, SlotEvidence::Offered);
        if self.controls.work != ScriptedWork::Complete && kind == OfferedWorkKind::Prompt {
            record(
                &self.journal,
                ScriptObservation::PromptOffered(authorization.clone()),
            );
        }
        state.offered = Some((authorization, kind, reply));
        Ok(())
    }
}

impl ScriptedHarness {
    pub fn take_held_prompt(&self, authorization: &DispatchAuthorization) -> DispatchResult {
        let binding = lock(&self.owners)
            .get(&authorization.incarnation)
            .expect("held prompt owner")
            .clone();
        let mut state = lock(&binding);
        assert_eq!(state.active, Some(authorization.run));
        assert!(state.prompt_reply.is_none());
        let (taken, _, reply) = state
            .offered
            .take_if(|(offered, kind, _)| {
                offered == authorization && *kind == OfferedWorkKind::Prompt
            })
            .expect("take the held exact prompt offer");
        state.record_slot(&taken, SlotEvidence::Taken);
        state.prompt_reply = Some((taken.clone(), reply));
        record(&self.journal, ScriptObservation::PromptTaken(taken.clone()));
        DispatchResult::Taken(taken)
    }

    pub fn finish_prompt_and_steer(
        &self,
        primary: &DispatchAuthorization,
        credited: &DispatchAuthorization,
    ) {
        assert_eq!(self.controls.work, ScriptedWork::CoalescePromptAndSteer);
        let binding = lock(&self.owners)
            .get(&primary.incarnation)
            .expect("coalesced reply owner")
            .clone();
        let mut state = lock(&binding);
        let (_, reply) = state
            .prompt_reply
            .take_if(|(authorization, _)| authorization == primary)
            .expect("primary reply reservation");
        let (_, unused) = state
            .steer_reply
            .take_if(|(authorization, _)| authorization == credited)
            .expect("credited steer reply reservation");
        drop(unused);
        reply.send(WorkReply::Dispatch(DispatchResult::InputsFinished {
            primary: primary.clone(),
            outcome: WireOutcome::Confirmed(prompt_completion()),
            credited: vec![(credited.clone(), WireOutcome::Confirmed(()))],
        }));
    }
}

pub(super) fn finish_prompt(authorization: DispatchAuthorization, reply: ReservedWorkReply) {
    finish_prompt_as(
        authorization,
        reply,
        WireOutcome::Confirmed(prompt_completion()),
    );
}

pub(super) fn finish_prompt_as(
    authorization: DispatchAuthorization,
    reply: ReservedWorkReply,
    outcome: WireOutcome<PromptCompletion>,
) {
    reply.send(WorkReply::Dispatch(DispatchResult::PromptFinished {
        authorization,
        outcome,
    }));
}

fn prompt_completion() -> PromptCompletion {
    PromptCompletion {
        turn_usage: None,
        stop_reason: StopReason::EndTurn,
        local_cause: None,
        response: "scripted answer".into(),
    }
}

pub fn assert_pending<T>(receipt: &mut oneshot::Receiver<T>) {
    assert!(matches!(
        receipt.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
}

pub fn assert_prompt_end(expected: &OwnerInput, result: OwnedSettlement) {
    assert!(result.saved);
    assert!(
        matches!(result.reply, SessionOwnerReply::PromptCompleted { ref input, ref completion }
        if input == expected && completion.stop_reason == StopReason::EndTurn && completion.local_cause.is_none()),
        "{:?}",
        result.reply
    );
}

pub async fn exact_prompt_offer(
    observations: &mut mpsc::UnboundedReceiver<ScriptObservation>,
    incarnation: OwnerIncarnation,
    input: &OwnerInput,
) -> DispatchAuthorization {
    let Some(ScriptObservation::PromptOffered(authorization)) = observations.recv().await else {
        panic!("expected the exact prompt offer");
    };
    assert_eq!(authorization.input_id, input.input);
    assert_eq!(authorization.run, input.generation);
    assert_eq!(authorization.incarnation, incarnation);
    authorization
}

pub async fn exact_prompt_take(
    observations: &mut mpsc::UnboundedReceiver<ScriptObservation>,
    incarnation: OwnerIncarnation,
    input: &OwnerInput,
) -> DispatchAuthorization {
    let offered = exact_prompt_offer(observations, incarnation, input).await;
    assert_eq!(
        observations.recv().await,
        Some(ScriptObservation::PromptTaken(offered.clone()))
    );
    assert!(
        matches!(
            observations.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ),
        "unexpected observation following prompt take"
    );
    offered
}
