//! The ACP implementation of one session owner's harness work calls.

use crate::{
    AcpRequestPayloads, OwnerApprovalBindings, approval_cancel_drain::OwnerCancelDrainExecutor,
    owner_wire::OwnerAcpWire, provider_prompt_content::acp_blocks_from_prompt_content,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct ProviderSessionSlot {
    current: Option<String>,
    pending_reset: Option<(switchboard_harness_contracts::SessionGeneration, String)>,
}
type SharedProviderSession = Arc<Mutex<ProviderSessionSlot>>;
fn session_slot(session: &SharedProviderSession) -> std::sync::MutexGuard<'_, ProviderSessionSlot> {
    session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

use switchboard_harness_contracts::{
    CancelDrainStart, CancelDrainWait, DispatchAuthorization, DispatchResult, HandOverRefusal,
    HarnessBinding, HarnessContent, ProviderSettingKind, ReplyAdmission, ReservedWorkReply,
    RunRetirement, SettingOffer, SettingValueId, SteerIdlePolicy, TakeBackRefusal, TurnId,
    WorkOfferRefusal, WorkReply,
};
use tokio_util::task::TaskTracker;

#[path = "owner_acp_lifecycle.rs"]
mod lifecycle;
pub use lifecycle::OwnerAcpProvider;

pub struct OwnerAcpBinding<Port: AcpRequestPayloads> {
    wire: Arc<OwnerAcpWire>,
    provider_session: SharedProviderSession,
    cancel_drains: OwnerCancelDrainExecutor<Port>,
    tasks: TaskTracker,
}

impl<Port: AcpRequestPayloads> OwnerAcpBinding<Port> {
    #[must_use]
    pub fn new(
        wire: Arc<OwnerAcpWire>,
        provider_session: String,
        approvals: OwnerApprovalBindings<Port>,
        tasks: TaskTracker,
    ) -> Self {
        Self::with_session_slot(
            wire,
            Arc::new(Mutex::new(ProviderSessionSlot {
                current: Some(provider_session),
                pending_reset: None,
            })),
            approvals,
            tasks,
        )
    }

    fn with_session_slot(
        wire: Arc<OwnerAcpWire>,
        provider_session: SharedProviderSession,
        approvals: OwnerApprovalBindings<Port>,
        tasks: TaskTracker,
    ) -> Self {
        Self {
            wire,
            provider_session,
            cancel_drains: OwnerCancelDrainExecutor::new(approvals),
            tasks,
        }
    }

    fn session(&self) -> Result<String, WorkOfferRefusal> {
        session_slot(&self.provider_session)
            .current
            .clone()
            .ok_or(WorkOfferRefusal::RouteUnavailable)
    }
}

impl<Port: AcpRequestPayloads> HarnessBinding for OwnerAcpBinding<Port> {
    fn offer_prompt(
        &self,
        authorization: DispatchAuthorization,
        turn: TurnId,
        content: HarnessContent<'_>,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.wire.offer_work_prompt(
            authorization,
            turn,
            self.session()?,
            acp_blocks_from_prompt_content(content.blocks()),
            matches!(content, HarnessContent::Compaction(_)),
            reply,
        )
    }

    fn offer_steer(
        &self,
        authorization: DispatchAuthorization,
        content: HarnessContent<'_>,
        idle: SteerIdlePolicy,
        reply: ReservedWorkReply,
    ) -> Result<(), WorkOfferRefusal> {
        self.wire.offer_work_steer(
            authorization,
            self.session()?,
            acp_blocks_from_prompt_content(content.blocks()),
            idle,
            reply,
        )
    }

    fn offer_setting(
        &self,
        authorization: DispatchAuthorization,
        kind: ProviderSettingKind,
        wanted: SettingValueId,
        reply: ReservedWorkReply,
    ) -> Result<SettingOffer, WorkOfferRefusal> {
        self.wire
            .offer_work_setting(authorization, self.session()?, kind, wanted.0, reply)
    }

    fn hand_over(
        &self,
        authorization: &DispatchAuthorization,
        still_requested: &mut dyn FnMut() -> bool,
    ) -> Result<DispatchResult, HandOverRefusal> {
        self.wire.hand_over_work(authorization, still_requested)
    }

    fn take_back(
        &mut self,
        authorization: &DispatchAuthorization,
    ) -> Result<DispatchResult, TakeBackRefusal> {
        self.cancel_drains.discard(authorization);
        self.wire
            .revoke(authorization)
            .map_err(|_| TakeBackRefusal::NoRecord)
    }

    fn begin_cancel(
        &mut self,
        authorization: DispatchAuthorization,
        reserve_reply: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
        retired: RunRetirement,
    ) -> CancelDrainStart {
        let Some(session) = session_slot(&self.provider_session).current.clone() else {
            return CancelDrainStart::AlreadyDrained;
        };
        self.cancel_drains
            .begin_work(&session, authorization, reserve_reply, &self.tasks, retired)
    }

    fn send_cancel(
        &mut self,
        authorization: DispatchAuthorization,
        wait: CancelDrainWait,
    ) -> DispatchResult {
        let Some(session) = session_slot(&self.provider_session).current.clone() else {
            return DispatchResult::DefinitelyUnsent(authorization);
        };
        let drain = self.cancel_drains.take_report(&authorization, wait);
        crate::approval_cancel_drain::send_after_drain(
            &self.wire,
            session,
            authorization,
            drain,
        )
    }
}
