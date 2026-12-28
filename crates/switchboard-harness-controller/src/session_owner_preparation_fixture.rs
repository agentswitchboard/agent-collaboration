#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "A broken test fixture must fail the calling test"
)]
//! Deterministic controls for Host session owner tests.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::oneshot;

#[derive(Default)]
pub struct PreparationFixture {
    replacements: tokio::sync::watch::Sender<usize>,
    before_recovery: Mutex<Option<PreparationPause>>,
    controller_panics: Mutex<std::collections::VecDeque<ControllerPanic>>,
    restore_pause: Mutex<Option<PreparationPause>>,
    before_restore_wire: Mutex<Option<BlockingEffectPause<()>>>,
    restore_completion_queued: Mutex<Option<oneshot::Sender<()>>>,
    harness_loss_pause: Mutex<Option<PreparationPause>>,
    create_pause: Mutex<Option<PreparationPause>>,
    delivery_ack: Mutex<Option<DeliveryAckPause>>,
    recovery_pause: Mutex<Option<PreparationPause>>,
    named_steer_take: Mutex<Option<PreparationPause>>,
    exact_steer_admission: Mutex<Option<ExactSteerAdmissionPause>>,
    terminal_publication: Mutex<Option<BlockingEffectPause<()>>>,
    dispatch_mark: Mutex<Option<BlockingEffectPause<router_clock::ClockInstant>>>,
    dispatch_expiry: Mutex<Option<BlockingEffectPause<()>>>,
    replacement_installed: Mutex<Option<oneshot::Sender<()>>>,
    refuse_replacement: AtomicBool,
    restore_fault: AtomicBool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControllerPanic {
    BeforeCreate,
    BeforeMark,
    BeforeTake,
    AfterTake,
    Rebase,
    Recovery,
    Settlement,
    Close,
    ReadSetup,
    Reply,
    Dependent,
    Queued,
    Cancel,
}

impl PreparationFixture {
    pub async fn expect_replacements(&self, count: usize) {
        let mut seen = self.replacements.subscribe();
        assert_eq!(
            *seen.wait_for(|value| *value >= count).await.unwrap(),
            count
        );
    }

    pub fn assert_panics_consumed(&self) {
        assert!(self.controller_panics.lock().unwrap().is_empty());
    }

    pub fn arm_panics(&self, points: &[ControllerPanic]) {
        self.controller_panics
            .lock()
            .expect("panic fixture")
            .extend(points);
    }

    pub fn pause_before_recovery(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.before_recovery)
    }

    pub async fn wait_before_recovery(&self) {
        if let Some(release) = Self::enter(&self.before_recovery) {
            let _released = release.await;
        }
    }

    pub fn before_effect(&self, effect: &provider_session_machines::session_owner::OwnerEffect) {
        use provider_session_machines::session_owner::{
            OwnerEffect, PublicationBatch, SessionStoreRequest, SessionWireRequest,
        };
        let point = match effect {
            OwnerEffect::Publish(PublicationBatch::Rebase { .. }) => ControllerPanic::Rebase,
            OwnerEffect::Wire(SessionWireRequest::Restore { .. }) => {
                BlockingEffectPause::hold(&self.before_restore_wire, ());
                return;
            }
            OwnerEffect::Wire(SessionWireRequest::Close(_)) => ControllerPanic::Close,
            OwnerEffect::Store(SessionStoreRequest::ReadRestoreSetup(_)) => {
                ControllerPanic::ReadSetup
            }
            OwnerEffect::SettingQueued { .. } => ControllerPanic::Queued,
            OwnerEffect::DrainCancel(_) => ControllerPanic::Cancel,
            _ => return,
        };
        self.panic_at(point);
    }

    #[expect(
        clippy::panic,
        reason = "deterministic test-only controller task panic injection for A4/R35"
    )]
    pub fn panic_at(&self, point: ControllerPanic) {
        let mut points = self
            .controller_panics
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if points.front() == Some(&point) {
            points.pop_front();
            drop(points);
            panic!("controller panic at {point:?}");
        }
    }
}

struct PreparationPause {
    entered: oneshot::Sender<()>,
    release: oneshot::Receiver<()>,
}

struct BlockingEffectPause<T> {
    reached: oneshot::Sender<T>,
    release: std::sync::mpsc::Receiver<()>,
}

impl<T> BlockingEffectPause<T> {
    fn arm(slot: &Mutex<Option<Self>>) -> (oneshot::Receiver<T>, std::sync::mpsc::Sender<()>) {
        let (send, reached) = oneshot::channel();
        let (release, receive) = std::sync::mpsc::channel();
        let prior = slot.lock().expect("effect fixture").replace(Self {
            reached: send,
            release: receive,
        });
        assert!(prior.is_none(), "the preceding effect fixture did not fire");
        (reached, release)
    }

    fn hold(slot: &Mutex<Option<Self>>, value: T) {
        let pause = slot.lock().expect("effect fixture").take();
        if let Some(pause) = pause
            && pause.reached.send(value).is_ok()
        {
            let _released = pause.release.recv();
        }
    }
}

pub type SampledExactSteer = (
    collaboration_protocol::OperationId,
    crate::session_owner_notice::ExactTurnSteer,
);

struct ExactSteerAdmissionPause {
    reached: oneshot::Sender<SampledExactSteer>,
    release: oneshot::Receiver<()>,
}

pub struct DeliveryAckPause {
    reached: oneshot::Sender<DeliveryAcknowledgement>,
    release: oneshot::Receiver<()>,
    pub finished: oneshot::Sender<()>,
    pub lose_ack: bool,
}

pub struct DeliveryAckControl {
    pub reached: oneshot::Receiver<DeliveryAcknowledgement>,
    pub release: oneshot::Sender<()>,
    pub finished: oneshot::Receiver<()>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum DeliveryAcknowledgement {
    Accepted,
    Refused,
    OwnerStopped,
}

impl DeliveryAckPause {
    pub async fn resolve(
        self,
        admission: Result<(), crate::session_owner_door::OwnerDoorError>,
    ) -> (
        Result<(), crate::session_owner_door::OwnerDoorError>,
        Option<oneshot::Sender<()>>,
    ) {
        let observed = match &admission {
            Ok(()) => DeliveryAcknowledgement::Accepted,
            Err(crate::session_owner_door::OwnerDoorError::OwnerStopped) => {
                DeliveryAcknowledgement::OwnerStopped
            }
            Err(_) => DeliveryAcknowledgement::Refused,
        };
        let _test_withdrew_pause = self.reached.send(observed);
        let _test_withdrew_resume = self.release.await;
        let admission = if self.lose_ack {
            Err(crate::session_owner_door::OwnerDoorError::OwnerStopped)
        } else {
            admission
        };
        (admission, Some(self.finished))
    }
}

impl PreparationFixture {
    pub fn observe_replacement_installation(&self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        let previous = self
            .replacement_installed
            .lock()
            .expect("replacement fixture")
            .replace(sender);
        assert!(previous.is_none());
        receiver
    }

    pub fn observe_installed_replacement(&self) {
        self.replacements.send_modify(|count| *count += 1);
        if let Some(observer) = self
            .replacement_installed
            .lock()
            .expect("replacement fixture")
            .take()
        {
            let _test_stopped = observer.send(());
        }
    }

    pub fn pause_dispatch_expiry(&self) -> (oneshot::Receiver<()>, std::sync::mpsc::Sender<()>) {
        BlockingEffectPause::arm(&self.dispatch_expiry)
    }

    pub fn before_store_offer(
        &self,
        request: &provider_session_machines::session_owner::SessionStoreRequest,
    ) {
        use provider_session_machines::session_owner::{
            RemoteEffect, SessionOwnerReply, SessionStoreRequest,
        };
        if matches!(request, SessionStoreRequest::UndoDispatch(_))
            || matches!(request, SessionStoreRequest::RecordTerminal { reply, .. } if matches!(
                reply.as_ref(),
                SessionOwnerReply::InputFinished { remote: RemoteEffect::None, .. }
                | SessionOwnerReply::InputUnsent { .. }
            ))
        {
            BlockingEffectPause::hold(&self.dispatch_expiry, ());
        }
    }

    pub fn pause_terminal_publication(
        &self,
    ) -> (oneshot::Receiver<()>, std::sync::mpsc::Sender<()>) {
        BlockingEffectPause::arm(&self.terminal_publication)
    }

    pub fn hold_terminal_publication(&self) {
        BlockingEffectPause::hold(&self.terminal_publication, ());
    }

    pub fn pause_dispatch_mark(
        &self,
    ) -> (
        oneshot::Receiver<router_clock::ClockInstant>,
        std::sync::mpsc::Sender<()>,
    ) {
        BlockingEffectPause::arm(&self.dispatch_mark)
    }

    pub fn hold_dispatch_mark(&self, deadline: router_clock::ClockInstant) {
        self.panic_at(ControllerPanic::BeforeMark);
        BlockingEffectPause::hold(&self.dispatch_mark, deadline);
    }

    pub fn pause_delivery_ack(&self, lose_ack: bool) -> DeliveryAckControl {
        let (entered, reached) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let (finished, complete) = oneshot::channel();
        let previous = self
            .delivery_ack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(DeliveryAckPause {
                reached: entered,
                release: released,
                finished,
                lose_ack,
            });
        assert!(previous.is_none(), "prior delivery pause was not reached");
        DeliveryAckControl {
            reached,
            release,
            finished: complete,
        }
    }

    pub fn take_delivery_ack_pause(&self) -> Option<DeliveryAckPause> {
        self.delivery_ack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub fn pause_recovery(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.recovery_pause)
    }

    pub fn refuse_next_replacement(&self) {
        self.refuse_replacement.store(true, Ordering::Release);
    }

    pub fn take_replacement_refusal(&self) -> bool {
        self.refuse_replacement.swap(false, Ordering::AcqRel)
    }

    pub fn hold_recovery(&self) -> Option<oneshot::Receiver<()>> {
        Self::enter(&self.recovery_pause)
    }

    pub fn pause_before_restore_wire(
        &self,
    ) -> (oneshot::Receiver<()>, std::sync::mpsc::Sender<()>) {
        BlockingEffectPause::arm(&self.before_restore_wire)
    }

    pub fn pause_restore(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.restore_pause)
    }

    pub fn pause_harness_loss(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.harness_loss_pause)
    }

    pub fn hold_harness_loss(&self) -> Option<oneshot::Receiver<()>> {
        Self::enter(&self.harness_loss_pause)
    }

    pub fn observe_restore_completion_queued(&self) -> oneshot::Receiver<()> {
        let (queued, observed) = oneshot::channel();
        let old = self
            .restore_completion_queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(queued);
        assert!(
            old.is_none(),
            "a previous restore completion witness is still armed"
        );
        observed
    }

    pub fn witness_restore_completion_queued(&self) {
        if let Some(queued) = self
            .restore_completion_queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _fixture_stopped_waiting = queued.send(());
        }
    }

    pub fn pause_create(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.create_pause)
    }

    pub fn fault_restore(&self) {
        self.restore_fault.store(true, Ordering::Release);
    }

    pub fn fault_pending(&self) -> bool {
        self.restore_fault.load(Ordering::Acquire)
    }

    pub fn take_restore_fault(&self) -> bool {
        self.restore_fault.swap(false, Ordering::AcqRel)
    }

    pub fn hold_restore(&self) -> Option<oneshot::Receiver<()>> {
        Self::enter(&self.restore_pause)
    }

    pub fn hold_create(&self) -> Option<oneshot::Receiver<()>> {
        Self::enter(&self.create_pause)
    }

    pub fn pause_named_steer_take(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::arm(&self.named_steer_take)
    }

    pub fn hold_named_steer_take(&self) -> Option<oneshot::Receiver<()>> {
        Self::enter(&self.named_steer_take)
    }

    pub fn pause_exact_steer_admission(
        &self,
    ) -> (oneshot::Receiver<SampledExactSteer>, oneshot::Sender<()>) {
        let (reached, sample) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let previous = self
            .exact_steer_admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(ExactSteerAdmissionPause {
                reached,
                release: released,
            });
        assert!(
            previous.is_none(),
            "the previous steer admission pause was never reached"
        );
        (sample, release)
    }

    pub fn hold_exact_steer_admission(
        &self,
        operation: collaboration_protocol::OperationId,
        steer: crate::session_owner_notice::ExactTurnSteer,
    ) -> Option<oneshot::Receiver<()>> {
        let pause = self
            .exact_steer_admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        let _test_withdrew = pause.reached.send((operation, steer));
        Some(pause.release)
    }

    fn arm(slot: &Mutex<Option<PreparationPause>>) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, reaching) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let previous = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(PreparationPause {
                entered,
                release: released,
            });
        assert!(previous.is_none(), "the prior pause was never reached");
        (reaching, release)
    }

    fn enter(slot: &Mutex<Option<PreparationPause>>) -> Option<oneshot::Receiver<()>> {
        let pause = slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        let _test_withdrew_pause = pause.entered.send(());
        Some(pause.release)
    }
}

pub fn publishes_turn_ending(
    batch: &provider_session_machines::session_owner::PublicationBatch,
) -> bool {
    use provider_session_machines::session_owner::{
        PublicationBatch, PublicationFact, SessionPublication,
    };
    matches!(batch, PublicationBatch::Commit { facts, .. } if facts.iter().any(|fact| {
        matches!(fact, PublicationFact::Live(SessionPublication::TurnEnded { .. }))
    }))
}
