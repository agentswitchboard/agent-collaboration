use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use router_clock::RuntimeClock;
use switchboard_message_custody::{
    handover::{NoticePreTakeRefusal, NoticeWriteOutcome},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use workspace_ids::SessionRef;

#[derive(Clone, Copy)]
/// The notice fixture picks whether the taken notice gets an immediate writer result.
pub(super) enum NoticeResultScript {
    ReturnWriterTake,
    #[cfg(debug_assertions)]
    HoldAfterWriterTake,
    #[cfg(debug_assertions)]
    PromptRequiredThenWrite,
    /// The harness cannot take a notice into the running turn.
    CannotSteer,
    /// The writer takes the notice and the provider then refuses the steer.
    SteerRefusedAfterTake,
}

#[derive(Clone)]
/// The link tests supply this scripted managed writer and watch its captured notices.
/// `calls` and `offers` see only notices of waiting messages and board changes; the session's
/// own write-outcome entries (R13) are written at once and kept in `outcome_entries`.
pub(super) struct ManagedPromptPort {
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) enabled: Arc<AtomicBool>,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) offers: tokio::sync::mpsc::UnboundedSender<ClaimedNotice>,
    pub(super) result: NoticeResultScript,
    pub(super) outcome_entries: Arc<Mutex<Vec<String>>>,
}

impl ManagedPromptPort {
    /// The write-outcome entries written so far, in order.
    pub(super) fn outcome_entries(&self) -> Vec<String> {
        self.outcome_entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ManagedNoticePort for ManagedPromptPort {
    fn ready<'a>(
        &'a self,
        _target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        Box::pin(async {
            if self.enabled.load(Ordering::SeqCst) {
                Ok(Box::new(self.clone()) as Box<dyn ManagedNoticeRun>)
            } else {
                Err(NoticeDeferred::WaitingForSession)
            }
        })
    }
}

impl ManagedNoticeRun for ManagedPromptPort {
    fn offer(self: Box<Self>, claimed: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        Box::pin(async move {
            if claimed.write_outcomes().is_some() {
                let taken_at = self.clock.utc_now();
                self.outcome_entries
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(claimed.text());
                return NoticeWriteOutcome::Written { taken_at };
            }
            #[cfg(debug_assertions)]
            let offer_index = self.calls.fetch_add(1, Ordering::SeqCst);
            #[cfg(not(debug_assertions))]
            self.calls.fetch_add(1, Ordering::SeqCst);
            let taken_at = self.clock.utc_now();
            assert!(self.offers.send(claimed).is_ok());
            match self.result {
                NoticeResultScript::ReturnWriterTake => NoticeWriteOutcome::Written { taken_at },
                #[cfg(debug_assertions)]
                NoticeResultScript::HoldAfterWriterTake => std::future::pending().await,
                #[cfg(debug_assertions)]
                NoticeResultScript::PromptRequiredThenWrite if offer_index == 0 => {
                    NoticeWriteOutcome::SteerNotInjected
                }
                #[cfg(debug_assertions)]
                NoticeResultScript::PromptRequiredThenWrite => {
                    NoticeWriteOutcome::Written { taken_at }
                }
                NoticeResultScript::CannotSteer => {
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
                }
                NoticeResultScript::SteerRefusedAfterTake => NoticeWriteOutcome::SteerRefused,
            }
        })
    }
}
