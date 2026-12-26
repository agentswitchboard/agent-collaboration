//! One physical socket drains its first offers before spending any second tries.
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, MacCallSkip, SocketMacCallState,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
};
use fleet_approvals::{CommittedApprovalNotice, CommittedApprovalOffer};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[path = "approval_notice_slots.rs"]
mod approval_notice_slots;

#[cfg(feature = "test-support")]
#[derive(Clone, Copy)]
pub enum FixtureMacDeliveryEvent {
    BeforeMacEndingOffer,
    AfterMacEndingOffer,
    BeforeMacNoticeOffer,
    AfterMacNoticeOffer,
    MacEndingRecoveryStarted,
    MacEndingRecoveryFinished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalTry {
    New,
    Recovery,
    Second,
}

impl ApprovalTry {
    pub(crate) fn missed_observation(
        self,
        request_id: workspace_ids::ApprovalRequestId,
        kind: fleet_contracts::ApprovalOfferKind,
        stage: fleet_contracts::ApprovalOfferStage,
        cause: fleet_contracts::ApprovalOfferMissCause,
        retry: bool,
    ) -> fleet_contracts::CentralObservation {
        let try_number = if self == Self::Second { 2 } else { 1 };
        fleet_contracts::CentralObservation::ApprovalOfferMissed {
            request_id,
            kind,
            stage,
            cause,
            try_number,
            waiting_for_event: !retry || self == Self::Second,
        }
    }

    pub fn claim(
        self,
        ledger: &mut SocketMacCallState,
        key: MacCallDeliveryKey,
    ) -> Result<(), MacCallSkip> {
        match self {
            Self::New => ledger.begin(key),
            Self::Recovery | Self::Second => ledger.begin_recovery(key),
        }
    }
}

pub(crate) fn call_failure_miss_cause(
    failure: fleet_rpc::CallFailure,
) -> fleet_contracts::ApprovalOfferMissCause {
    match failure {
        fleet_rpc::CallFailure::NeverReached => {
            fleet_contracts::ApprovalOfferMissCause::NeverReached
        }
        fleet_rpc::CallFailure::AnswerLost => fleet_contracts::ApprovalOfferMissCause::AnswerLost,
    }
}

pub(crate) fn refusal_miss_cause(
    reason: central_link_protocol::LinkCallRefusal,
) -> fleet_contracts::ApprovalOfferMissCause {
    use central_link_protocol::LinkCallRefusal as Refusal;
    use fleet_contracts::ApprovalOfferMissCause as Cause;
    match reason {
        Refusal::UnknownCall => Cause::UnknownCall,
        Refusal::WrongTarget => Cause::WrongTarget,
        Refusal::NotPermitted => Cause::NotPermitted,
        Refusal::SessionProofNotAccepted => Cause::SessionProofNotAccepted,
        Refusal::CentralFault => Cause::CentralFault,
        Refusal::AuthorityLapsed { .. } => Cause::AuthorityLapsed,
    }
}

pub(crate) fn store_failure_cause(
    failure: &central_storage::StoreFailure,
) -> fleet_contracts::ApprovalDeliveryStoreCause {
    use central_storage::StoreFailure;
    use fleet_contracts::ApprovalDeliveryStoreCause as Cause;
    match failure {
        StoreFailure::Unavailable => Cause::Unavailable,
        StoreFailure::AnswerLost => Cause::AnswerLost,
        StoreFailure::Corrupt { .. } => Cause::Corrupt,
        StoreFailure::AlarmUnpublishable { .. } => Cause::AlarmUnpublishable,
    }
}

pub(crate) fn dispatch_failure_store_cause(
    failure: &crate::approval_dispatch::ApprovalDispatchFailure,
) -> fleet_contracts::ApprovalDeliveryStoreCause {
    use crate::{
        ApprovalTransactionFailure, OrganizationLoanFailure,
        approval_dispatch::ApprovalDispatchFailure,
    };
    use fleet_approvals::ApprovalApplyFailure;
    use fleet_contracts::ApprovalDeliveryStoreCause as Cause;
    match failure {
        ApprovalDispatchFailure::Transaction(
            ApprovalTransactionFailure::Store(store)
            | ApprovalTransactionFailure::Loan(OrganizationLoanFailure::Store(store))
            | ApprovalTransactionFailure::RolledBack(ApprovalApplyFailure::Store(store)),
        ) => store_failure_cause(store),
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::Loan(
            OrganizationLoanFailure::Wiring(_),
        )) => Cause::LoanWiringFault,
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::RolledBack(
            ApprovalApplyFailure::GuardChanged,
        )) => Cause::GuardChanged,
        ApprovalDispatchFailure::Transaction(ApprovalTransactionFailure::RolledBack(
            ApprovalApplyFailure::Lifecycle(_),
        )) => Cause::LifecycleRefused,
        ApprovalDispatchFailure::Release(_) => Cause::CustodyMismatch,
    }
}

pub(crate) enum Offer {
    Ending(CommittedApprovalOffer),
    Notice(CommittedApprovalNotice),
}

impl Offer {
    #[cfg(feature = "test-support")]
    pub(crate) fn before(&self) -> FixtureMacDeliveryEvent {
        match self {
            Self::Ending(_) => FixtureMacDeliveryEvent::BeforeMacEndingOffer,
            Self::Notice(_) => FixtureMacDeliveryEvent::BeforeMacNoticeOffer,
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn after(&self) -> FixtureMacDeliveryEvent {
        match self {
            Self::Ending(_) => FixtureMacDeliveryEvent::AfterMacEndingOffer,
            Self::Notice(_) => FixtureMacDeliveryEvent::AfterMacNoticeOffer,
        }
    }

    pub(crate) fn address(&self) -> MacCallAddress {
        match self {
            Self::Ending(ending) => {
                let holder = ending.holder_address();
                MacCallAddress::DeliverEnding(ApprovalHolderTarget {
                    organization_id: holder.organization_id.clone(),
                    machine_id: holder.run.enrollment.machine_id.clone(),
                    enrollment_id: holder.run.enrollment.enrollment_id.clone(),
                    router_run: holder.run.router_run.clone(),
                })
            }
            Self::Notice(notice) => {
                let (organization_id, destination, _) = notice.clone().into_destination();
                MacCallAddress::ApprovalNotice(ApprovalNoticeTarget {
                    organization_id,
                    machine_id: destination.enrollment.machine_id,
                    enrollment_id: destination.enrollment.enrollment_id,
                    session_id: destination.session_id,
                })
            }
        }
    }

    pub(crate) fn key(&self) -> MacCallDeliveryKey {
        match self {
            Self::Ending(ending) => MacCallDeliveryKey::Ending(
                ending.request_id().clone(),
                ending.holder_address().run.router_run.clone(),
            ),
            Self::Notice(notice) => {
                let (_, destination, request) = notice.clone().into_destination();
                MacCallDeliveryKey::Notice(request, destination.session_id)
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Round(pub(crate) Vec<(Offer, ApprovalTry)>);

impl Round {
    fn merge(&mut self, other: Self) {
        for (offer, attempt) in other.0 {
            let key = offer.key();
            if let Some((_, pending)) = self.0.iter_mut().find(|(item, _)| item.key() == key) {
                if attempt == ApprovalTry::Recovery {
                    *pending = attempt;
                }
            } else {
                self.0.push((offer, attempt));
            }
        }
    }
}

/// None is idle. While owned, concurrent submissions share the one following round.
#[derive(Default)]
pub struct SocketApprovalRounds {
    state: Mutex<SocketActivity>,
    notices: approval_notice_slots::NoticeSlots,
}

#[derive(Default)]
struct SocketActivity {
    live: Vec<MacCallDeliveryKey>,
    recovery: Option<ActiveRound>,
    renewal: Option<PendingRenewal>,
}

struct PendingRenewal {
    prior: Vec<MacCallDeliveryKey>,
    wake: Box<dyn FnOnce() + Send>,
}

impl SocketActivity {
    fn wake_if_idle(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        if self.recovery.is_none() && self.renewal.as_ref()?.prior.is_empty() {
            self.renewal.take().map(|renewal| renewal.wake)
        } else {
            None
        }
    }
}

pub(crate) struct LiveOffer(Arc<SocketApprovalRounds>, MacCallDeliveryKey);

impl Drop for LiveOffer {
    fn drop(&mut self) {
        let mut pending = self.0.pending();
        pending.live.retain(|key| key != &self.1);
        if let Some(renewal) = &mut pending.renewal {
            renewal.prior.retain(|key| key != &self.1);
        }
        let wake = pending.wake_if_idle();
        drop(pending);
        if let Some(wake) = wake {
            wake();
        }
    }
}

struct ActiveRound {
    keys: Vec<MacCallDeliveryKey>,
    following: Round,
}

impl ActiveRound {
    fn started(round: &Round) -> Self {
        Self {
            keys: round.0.iter().map(|(item, _)| item.key()).collect(),
            following: Round::default(),
        }
    }
}

impl SocketApprovalRounds {
    fn pending(&self) -> MutexGuard<'_, SocketActivity> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replacing the previous wake coalesces renewals. The surviving check
    /// takes a fresh ledger snapshot only after the offers have finished.
    pub fn defer_renewal(&self, wake: impl FnOnce() + Send + 'static) -> bool {
        let mut pending = self.pending();
        if pending.recovery.is_none() && pending.live.is_empty() {
            return false;
        }
        // New traffic after this event must not keep postponing the read.
        pending.renewal = Some(PendingRenewal {
            prior: pending.live.clone(),
            wake: Box::new(wake),
        });
        true
    }

    pub fn is_active(&self, key: &MacCallDeliveryKey) -> bool {
        let state = self.pending();
        state.live.contains(key)
            || state
                .recovery
                .as_ref()
                .is_some_and(|active| active.keys.contains(key))
    }

    /// Marks one new offer as open for as long as the returned value lives.
    pub(crate) fn begin_live(self: &Arc<Self>, key: MacCallDeliveryKey) -> LiveOffer {
        self.pending().live.push(key.clone());
        LiveOffer(self.clone(), key)
    }

    pub(crate) async fn notice_place(&self) -> approval_notice_slots::NoticePermit<'_> {
        self.notices.acquire().await
    }

    pub(crate) fn submit(self: &Arc<Self>, round: Round) -> Option<(RoundOwner, Round)> {
        let mut pending = self.pending();
        if let Some(next) = pending.recovery.as_mut() {
            next.following.merge(round);
            return None;
        }
        pending.recovery = Some(ActiveRound::started(&round));
        Some((RoundOwner(Some(self.clone())), round))
    }
}

pub(crate) struct RoundOwner(Option<Arc<SocketApprovalRounds>>);

impl RoundOwner {
    pub(crate) fn next(&mut self) -> Option<Round> {
        let owner = self.0.take()?;
        let mut pending = owner.pending();
        let active = pending.recovery.take()?;
        let next = active.following;
        if next.0.is_empty() {
            let wake = pending.wake_if_idle();
            drop(pending);
            if let Some(wake) = wake {
                wake();
            }
            return None;
        }
        pending.recovery = Some(ActiveRound::started(&next));
        drop(pending);
        self.0 = Some(owner);
        Some(next)
    }
}

impl Drop for RoundOwner {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            let mut state = owner.pending();
            state.recovery = None;
            let wake = state.wake_if_idle();
            drop(state);
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}
