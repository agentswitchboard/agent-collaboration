//! One physical socket drains its first offers before spending any second tries.
use approval_request_protocol::RouterRunId;
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, MacCallSkip, SocketMacCallState,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
};
use fleet_approvals::{CommittedApprovalNotice, CommittedApprovalOffer};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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
}

/// Recovery work requested for a physical socket (merged into the single `recovery_due` mark).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RecoveryDemand {
    pub(crate) run: Option<RouterRunId>,
    pub(crate) notices: bool,
}

impl RecoveryDemand {
    pub(crate) fn new(run: Option<RouterRunId>, notices: bool) -> Self {
        Self { run, notices }
    }

    fn merge(&mut self, other: Self) {
        if let Some(run) = other.run {
            self.run = Some(run);
        }
        self.notices |= other.notices;
    }

    fn is_empty(&self) -> bool {
        self.run.is_none() && !self.notices
    }
}

/// One physical socket owns at most one active recovery run and one `recovery_due` mark.
#[derive(Default)]
pub struct SocketApprovalRounds {
    state: Mutex<SocketActivity>,
    notices: approval_notice_slots::NoticeSlots,
}

#[derive(Default)]
struct SocketActivity {
    live: Vec<MacCallDeliveryKey>,
    recovery_run: bool,
    recovery_due: Option<RecoveryDemand>,
    recovery: Option<ActiveRound>,
    renewal: Option<PendingRenewal>,
    #[cfg(test)]
    peak_held_endings: usize,
    #[cfg(test)]
    active_recovery_runs: usize,
    #[cfg(test)]
    peak_recovery_runs: usize,
}

struct PendingRenewal {
    prior: Vec<MacCallDeliveryKey>,
    wake: Box<dyn FnOnce() + Send>,
}

impl SocketActivity {
    fn wake_if_idle(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        if !self.recovery_run && self.recovery.is_none() && self.renewal.as_ref()?.prior.is_empty()
        {
            self.renewal.take().map(|renewal| renewal.wake)
        } else {
            None
        }
    }

    fn record_due(&mut self, demand: RecoveryDemand) {
        if demand.is_empty() {
            return;
        }
        if let Some(existing) = &mut self.recovery_due {
            existing.merge(demand);
        } else {
            self.recovery_due = Some(demand);
        }
    }

    #[cfg(test)]
    fn record_peak(&mut self) {
        let held = self
            .recovery
            .as_ref()
            .map_or(0, |active| active.active_endings);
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
}

impl ActiveRound {
    fn started(round: &Round) -> Self {
        Self {
            keys: round.positions.keys().cloned().collect(),
            #[cfg(test)]
            active_endings: round.ending_count(),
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
        if !pending.recovery_run && pending.recovery.is_none() && pending.live.is_empty() {
            return false;
        }
        // New traffic after this event must not keep postponing the read.
        pending.renewal = Some(PendingRenewal {
            prior: pending.live.clone(),
            wake: Box::new(wake),
        });
        true
    }

    /// When a recovery run or active round is already running on this socket, record that
    /// another recovery pass is due and return `true` immediately without waiting.
    pub fn mark_recovery_due_if_active(&self, run: Option<RouterRunId>, notices: bool) -> bool {
        let mut pending = self.pending();
        if pending.recovery_run || pending.recovery.is_some() {
            pending.record_due(RecoveryDemand::new(run, notices));
            return true;
        }
        false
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
        self.pending()
            .recovery
            .as_ref()
            .map_or(0, |active| active.active_endings)
    }

    #[cfg(test)]
    pub(crate) fn peak_recovery_runs(&self) -> usize {
        self.pending().peak_recovery_runs
    }

    #[cfg(test)]
    pub(crate) fn has_recovery_due(&self) -> bool {
        self.pending().recovery_due.is_some()
    }

    /// Marks one new offer as open for as long as the returned value lives.
    pub(crate) fn begin_live(self: &Arc<Self>, key: MacCallDeliveryKey) -> LiveOffer {
        self.pending().live.push(key.clone());
        LiveOffer(self.clone(), key)
    }

    pub(crate) async fn notice_place(&self) -> approval_notice_slots::NoticePermit<'_> {
        self.notices.acquire().await
    }

    /// Claims sole ownership of the socket's recovery run, or merges `demand` into the
    /// `recovery_due` mark and returns `None` immediately if a run or round is already active.
    pub(crate) fn try_begin_recovery(
        self: &Arc<Self>,
        demand: RecoveryDemand,
    ) -> Option<(RecoveryRunOwner, RecoveryDemand)> {
        if demand.is_empty() {
            return None;
        }
        let mut pending = self.pending();
        if pending.recovery_run || pending.recovery.is_some() {
            pending.record_due(demand);
            return None;
        }
        pending.recovery_run = true;
        #[cfg(test)]
        {
            pending.active_recovery_runs += 1;
            pending.peak_recovery_runs =
                pending.peak_recovery_runs.max(pending.active_recovery_runs);
        }
        Some((RecoveryRunOwner(Some(self.clone())), demand))
    }

    /// Marks one recovery page as active on this socket until the returned guard drops.
    pub(crate) fn begin_round(self: &Arc<Self>, round: &Round) -> Option<RoundOwner> {
        let mut pending = self.pending();
        if pending.recovery.is_some() {
            return None;
        }
        pending.recovery = Some(ActiveRound::started(round));
        #[cfg(test)]
        pending.record_peak();
        Some(RoundOwner(Some(self.clone())))
    }
}

pub(crate) struct RecoveryRunOwner(Option<Arc<SocketApprovalRounds>>);

impl RecoveryRunOwner {
    pub(crate) fn take_due_or_finish(&mut self) -> Option<RecoveryDemand> {
        let owner = self.0.take()?;
        let mut pending = owner.pending();
        if let Some(next) = pending.recovery_due.take() {
            drop(pending);
            self.0 = Some(owner);
            return Some(next);
        }
        pending.recovery_run = false;
        #[cfg(test)]
        {
            pending.active_recovery_runs = pending.active_recovery_runs.saturating_sub(1);
        }
        let wake = pending.wake_if_idle();
        drop(pending);
        if let Some(wake) = wake {
            wake();
        }
        None
    }
}

impl Drop for RecoveryRunOwner {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            let mut state = owner.pending();
            state.recovery_run = false;
            state.recovery_due = None;
            #[cfg(test)]
            {
                state.active_recovery_runs = state.active_recovery_runs.saturating_sub(1);
            }
            let wake = state.wake_if_idle();
            drop(state);
            if let Some(wake) = wake {
                wake();
            }
        }
    }
}

pub(crate) struct RoundOwner(Option<Arc<SocketApprovalRounds>>);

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
