use super::{Arc, Duration, Mutex, OfferedNotice, RuntimeClock};
use router_clock::{ClockInstant, ClockNow, ManualClock};
use switchboard_message_custody::{
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture,
    },
};
use workspace_ids::SessionRef;

/// Port where `alpha`'s `ready()` consumes `ready_delay` before returning a writer that records
/// `ClaimedNotice::not_after()` and stalls forever, while `bravo` accepts immediately.
pub(super) struct SlowReadyStalledOfferPort {
    pub(super) clock: Arc<ManualClock>,
    pub(super) ready_delay: Duration,
    pub(super) alpha_not_after: Arc<Mutex<Option<ClockInstant>>>,
    pub(super) bravo_offered: Arc<Mutex<Vec<OfferedNotice>>>,
    pub(super) alpha_ready_entered: tokio::sync::watch::Sender<bool>,
    pub(super) alpha_offer_entered: tokio::sync::watch::Sender<bool>,
}

struct RecordingRun {
    stall: bool,
    clock: Arc<ManualClock>,
    not_after: Arc<Mutex<Option<ClockInstant>>>,
    bravo_offered: Arc<Mutex<Vec<OfferedNotice>>>,
    offer_entered: tokio::sync::watch::Sender<bool>,
}

#[expect(
    clippy::unwrap_used,
    reason = "Recording test port fails loudly on mutex poison."
)]
impl ManagedNoticeRun for RecordingRun {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        if self.stall {
            *self.not_after.lock().unwrap() = Some(notice.not_after());
            let _ = self.offer_entered.send(true);
            return Box::pin(std::future::pending());
        }
        let taken_at = self.clock.utc_now();
        notice.while_live(|| {
            self.bravo_offered.lock().unwrap().push(OfferedNotice {
                session: notice.target().session_id.as_str().to_owned(),
                text: notice.text(),
                board_notices: notice.board_notices().to_vec(),
            });
        });
        Box::pin(async move { NoticeWriteOutcome::Written { taken_at } })
    }
}

impl ManagedNoticePort for SlowReadyStalledOfferPort {
    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        let session = target.session_id.as_str().to_owned();
        let clock = self.clock.clone();
        let delay = self.ready_delay;
        let not_after = self.alpha_not_after.clone();
        let bravo_offered = self.bravo_offered.clone();
        let ready_entered = self.alpha_ready_entered.clone();
        let offer_entered = self.alpha_offer_entered.clone();
        Box::pin(async move {
            if session == "alpha" {
                let wake_at = clock.monotonic_now().after(delay);
                let _ = ready_entered.send(true);
                clock.sleep_until(wake_at).await;
                return Ok(Box::new(RecordingRun {
                    stall: true,
                    clock,
                    not_after,
                    bravo_offered,
                    offer_entered,
                }) as Box<dyn ManagedNoticeRun>);
            }
            Ok(Box::new(RecordingRun {
                stall: false,
                clock,
                not_after,
                bravo_offered,
                offer_entered,
            }) as Box<dyn ManagedNoticeRun>)
        })
    }
}
