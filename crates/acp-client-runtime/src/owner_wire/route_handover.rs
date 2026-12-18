use super::{
    AcpFrame, BTreeSet, DispatchAuthorization, DispatchResult, HandOverRefusal, InputId,
    LifecycleReply, LoadAttempt, OwnerAcpWire, OwnerEvidence, OwnerIncarnation, OwnerSetting,
    OwnerSettingWirePlan, ResponseKind, RunAttempt, SettingCorrelation, SettingFact, SlotEvidence,
    TransportRefusal, TurnMembership,
};
#[cfg(any(test, feature = "test-support"))]
use super::{CloseAttempt, CloseFact, CloseSessionRequest, OwnerWireRefusal, TransportRun};
#[cfg(feature = "test-support")]
use super::{OwnerCompletion, owner_event_for_close, owner_event_for_restore_setting};
#[cfg(any(test, feature = "test-support"))]
use agent_client_protocol::JsonRpcMessage as _;
impl OwnerAcpWire {
    #[cfg(feature = "test-support")]
    pub fn reapply_setting(
        &self,
        owner: OwnerIncarnation,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        plan: OwnerSettingWirePlan,
        completion: OwnerCompletion,
    ) -> Result<(), TransportRefusal> {
        self.reapply_lifecycle_setting(
            owner,
            run,
            setting,
            plan,
            completion.map(owner_event_for_restore_setting),
        )
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn reapply_lifecycle_setting(
        &self,
        owner: OwnerIncarnation,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        plan: OwnerSettingWirePlan,
        completion: LifecycleReply<SettingFact>,
    ) -> Result<(), TransportRefusal> {
        self.transport.enqueue_request(
            TransportRun {
                incarnation: owner,
                generation: run.generation,
            },
            restore_setting_frame(run, setting, plan, completion),
        )
    }

    pub(crate) fn reapply_exact_setting(
        &self,
        route: &switchboard_harness_shared_mechanics::opening::LifecycleRoute,
        run: RunAttempt<LoadAttempt>,
        setting: OwnerSetting,
        plan: OwnerSettingWirePlan,
        claim: &switchboard_harness_shared_mechanics::opening::OpeningOffer,
        completion: LifecycleReply<SettingFact>,
    ) -> Result<(), TransportRefusal> {
        self.transport.enqueue_lifecycle_request(
            route,
            claim,
            restore_setting_frame(run, setting, plan, completion),
        )
    }
}

pub(super) fn restore_setting_frame(
    run: RunAttempt<LoadAttempt>,
    setting: OwnerSetting,
    plan: OwnerSettingWirePlan,
    completion: LifecycleReply<SettingFact>,
) -> AcpFrame {
    let correlation = match setting.kind {
        provider_session_machines::ProviderSettingKind::Fast => {
            SettingCorrelation::RestoreFastOff {
                run,
                setting,
                completion,
            }
        }
        _ => SettingCorrelation::RestoreMode {
            run,
            setting,
            completion,
        },
    };
    let (message, setting) = plan.correlate(correlation);
    AcpFrame::Request {
        message,
        correlation: ResponseKind::Setting(Box::new(setting)),
    }
}

impl OwnerAcpWire {
    pub(crate) fn take(
        &self,
        authorization: &DispatchAuthorization,
    ) -> Result<DispatchResult, TransportRefusal> {
        self.hand_over_work(authorization, || true)
            .map_err(TransportRefusal::from)
    }

    pub(crate) fn hand_over_work(
        &self,
        authorization: &DispatchAuthorization,
        still_requested: impl FnOnce() -> bool,
    ) -> Result<DispatchResult, HandOverRefusal> {
        let result = self
            .transport
            .hand_over_work(authorization, still_requested)?;
        if matches!(result, DispatchResult::Taken(_))
            && authorization.target
                == provider_session_machines::session_owner::AuthorizationTarget::NewTurn
        {
            crate::provider_transport_diagnostics::record_prompt_enqueued();
        }
        Ok(result)
    }

    pub(crate) fn revoke(
        &self,
        authorization: &DispatchAuthorization,
    ) -> Result<DispatchResult, TransportRefusal> {
        self.transport.revoke(authorization)
    }

    pub fn revoke_incarnation(
        &self,
        owner: OwnerIncarnation,
    ) -> Vec<(DispatchAuthorization, SlotEvidence)> {
        self.transport.revoke_incarnation(owner)
    }

    pub fn forget(&self, authorization: &DispatchAuthorization) {
        self.transport.forget(authorization);
    }

    pub fn abandon_incarnation(
        &self,
        owner: OwnerIncarnation,
        asked_inputs: &BTreeSet<InputId>,
    ) -> OwnerEvidence {
        let evidence = self.transport.give_up_owner(owner, asked_inputs);
        for generation in self.transport.runs_of(owner) {
            self.apply_membership(owner, TurnMembership::Retire(generation));
        }
        evidence
    }

    #[cfg(feature = "test-support")]
    pub fn enqueue_close(
        &self,
        owner: OwnerIncarnation,
        run: RunAttempt<CloseAttempt>,
        session: String,
        completion: OwnerCompletion,
    ) -> Result<(), OwnerWireRefusal> {
        self.enqueue_lifecycle_close(owner, run, session, completion.map(owner_event_for_close))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn enqueue_lifecycle_close(
        &self,
        owner: OwnerIncarnation,
        run: RunAttempt<CloseAttempt>,
        session: String,
        completion: LifecycleReply<CloseFact>,
    ) -> Result<(), OwnerWireRefusal> {
        let frame = AcpFrame::Request {
            message: CloseSessionRequest::new(session)
                .to_untyped_message()
                .map_err(|_| OwnerWireRefusal::Encoding)?,
            correlation: ResponseKind::Close { run, completion },
        };
        Ok(self.transport.enqueue_close(
            TransportRun {
                incarnation: owner,
                generation: run.generation,
            },
            run.attempt,
            frame,
        )?)
    }
}
