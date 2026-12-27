//! One physical socket drains its first offers before spending any second tries.
use approval_request_protocol::RouterRunId;
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, MacCallSkip, SocketMacCallState,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
};
use fleet_approvals::{CommittedApprovalNotice, CommittedApprovalOffer};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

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
        Refusal::AuthorityLapsed { cause } => Cause::AuthorityLapsed { cause },
    }
}

pub(crate) fn answer_save_cause(
    failure: crate::approval_dispatch::ApprovalDispatchFailure,
) -> fleet_contracts::ApprovalAnswerSaveCause {
    use crate::{
        ApprovalTransactionFailure, OrganizationLoanFailure,
        approval_dispatch::ApprovalDispatchFailure,
    };
    use fleet_approvals::ApprovalApplyFailure;
    use fleet_contracts::ApprovalAnswerSaveCause as Cause;
    match failure {
        ApprovalDispatchFailure::Transaction(
            ApprovalTransactionFailure::Store(store)
            | ApprovalTransactionFailure::Loan(OrganizationLoanFailure::Store(store))
            | ApprovalTransactionFailure::RolledBack(ApprovalApplyFailure::Store(store)),
        ) => Cause::Store(store),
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

    fn round_key(&self) -> RoundKey {
        match self {
            Self::Ending(ending) => RoundKey::Ending(
                ending.request_id().clone(),
                ending.holder_address().run.router_run.clone(),
            ),
            Self::Notice(notice) => {
                let (_, destination, request) = notice.clone().into_destination();
                RoundKey::Notice(request, destination.session_id)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum RoundKey {
    Ending(ApprovalRequestId, RouterRunId),
    Notice(ApprovalRequestId, CentralSessionId),
}

impl RoundKey {
    fn from_delivery_key(key: &MacCallDeliveryKey) -> Option<Self> {
        match key {
            MacCallDeliveryKey::Ending(request, run) => {
                Some(Self::Ending(request.clone(), run.clone()))
            }
            MacCallDeliveryKey::Notice(request, session) => {
                Some(Self::Notice(request.clone(), session.clone()))
            }
            MacCallDeliveryKey::ScheduleRunStart(..) => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Round {
    items: Vec<(Offer, ApprovalTry)>,
    positions: HashMap<RoundKey, usize>,
}

impl Round {
    pub(crate) fn from_single(offer: Offer, attempt: ApprovalTry) -> Self {
        let mut round = Self::default();
        round.push(offer, attempt);
        round
    }

    pub(crate) fn push(&mut self, offer: Offer, attempt: ApprovalTry) {
        let key = offer.round_key();
        if let Some(&slot) = self.positions.get(&key) {
            if attempt == ApprovalTry::Recovery
                && let Some((_, pending)) = self.items.get_mut(slot)
            {
                *pending = attempt;
            }
        } else {
            let slot = self.items.len();
            self.items.push((offer, attempt));
            self.positions.insert(key, slot);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn first(&self) -> Option<&(Offer, ApprovalTry)> {
        self.items.first()
    }

    pub(crate) fn into_sorted_items(mut self) -> Vec<(Offer, ApprovalTry)> {
        self.items
            .sort_by_key(|(offer, _)| matches!(offer, Offer::Notice(_)));
        self.items
    }

    #[cfg(test)]
    fn ending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|(offer, _)| matches!(offer, Offer::Ending(_)))
            .count()
    }

    fn merge(&mut self, other: Self) {
        for (offer, attempt) in other.items {
            self.push(offer, attempt);
        }
    }
}

#[derive(Default)]
struct RoundSignalState {
    done: bool,
    wakers: Vec<Waker>,
}

#[derive(Clone, Default)]
struct RoundSignal(Arc<Mutex<RoundSignalState>>);

impl RoundSignal {
    fn finish(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.done {
            return;
        }
        state.done = true;
        let wakers = std::mem::take(&mut state.wakers);
        drop(state);
        for waker in wakers {
            waker.wake();
        }
    }

    fn waiter(&self) -> RoundWait {
        RoundWait(self.0.clone())
    }
}

/// Resolves when the round holding a queued submission completes or its owner drops.
pub(crate) struct RoundWait(Arc<Mutex<RoundSignalState>>);

impl Future for RoundWait {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.done {
            return Poll::Ready(());
        }
        if !state.wakers.iter().any(|waker| waker.will_wake(cx.waker())) {
            state.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

pub(crate) enum RoundSubmission {
    Owned(RoundOwner, Round),
    Queued(RoundWait),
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
    #[cfg(test)]
    peak_held_endings: usize,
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

    #[cfg(test)]
    fn record_peak(&mut self) {
        let held = self.recovery.as_ref().map_or(0, |active| {
            active.active_endings + active.following.ending_count()
        });
        self.peak_held_endings = self.peak_held_endings.max(held);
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
    keys: HashSet<RoundKey>,
    #[cfg(test)]
    active_endings: usize,
    current_done: RoundSignal,
    following: Round,
    following_done: RoundSignal,
}

impl ActiveRound {
    fn started(round: &Round) -> Self {
        Self::with_signal(round, RoundSignal::default())
    }

    fn with_signal(round: &Round, current_done: RoundSignal) -> Self {
        Self {
            keys: round.positions.keys().cloned().collect(),
            #[cfg(test)]
            active_endings: round.ending_count(),
            current_done,
            following: Round::default(),
            following_done: RoundSignal::default(),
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
            || RoundKey::from_delivery_key(key).is_some_and(|round_key| {
                state
                    .recovery
                    .as_ref()
                    .is_some_and(|active| active.keys.contains(&round_key))
            })
    }

    #[cfg(test)]
    pub(crate) fn peak_held_endings(&self) -> usize {
        self.pending().peak_held_endings
    }

    #[cfg(test)]
    pub(crate) fn current_held_endings(&self) -> usize {
        self.pending().recovery.as_ref().map_or(0, |active| {
            active.active_endings + active.following.ending_count()
        })
    }

    /// Marks one new offer as open for as long as the returned value lives.
    pub(crate) fn begin_live(self: &Arc<Self>, key: MacCallDeliveryKey) -> LiveOffer {
        self.pending().live.push(key.clone());
        LiveOffer(self.clone(), key)
    }

    pub(crate) async fn notice_place(&self) -> approval_notice_slots::NoticePermit<'_> {
        self.notices.acquire().await
    }

    pub(crate) fn submit(self: &Arc<Self>, round: Round) -> RoundSubmission {
        let mut pending = self.pending();
        if let Some(active) = pending.recovery.as_mut() {
            active.following.merge(round);
            let wait = active.following_done.waiter();
            #[cfg(test)]
            pending.record_peak();
            return RoundSubmission::Queued(wait);
        }
        pending.recovery = Some(ActiveRound::started(&round));
        #[cfg(test)]
        pending.record_peak();
        RoundSubmission::Owned(RoundOwner(Some(self.clone())), round)
    }
}

pub(crate) struct RoundOwner(Option<Arc<SocketApprovalRounds>>);

impl RoundOwner {
    pub(crate) fn next(&mut self) -> Option<Round> {
        let owner = self.0.take()?;
        let mut pending = owner.pending();
        let active = pending.recovery.take()?;
        let finished = active.current_done;
        let next = active.following;
        if next.is_empty() {
            let following_done = active.following_done;
            let wake = pending.wake_if_idle();
            drop(pending);
            finished.finish();
            following_done.finish();
            if let Some(wake) = wake {
                wake();
            }
            return None;
        }
        pending.recovery = Some(ActiveRound::with_signal(&next, active.following_done));
        #[cfg(test)]
        pending.record_peak();
        drop(pending);
        finished.finish();
        self.0 = Some(owner);
        Some(next)
    }
}

impl Drop for RoundOwner {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            let mut state = owner.pending();
            let active = state.recovery.take();
            let wake = state.wake_if_idle();
            drop(state);
            if let Some(active) = active {
                active.current_done.finish();
                active.following_done.finish();
            }
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}
