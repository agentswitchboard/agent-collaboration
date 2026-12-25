use super::*;
use router_clock::{ManualClock, RuntimeClock};
use std::sync::Mutex;
use switchboard_machine_core_store::DirectHandoff;

#[derive(Default)]
struct Reports(Mutex<Vec<ReportMessageWaits>>);

impl MessageWaitPort for Reports {
    fn detail<'a>(
        &'a self,
        _: &'a SessionRef,
        _: MessageId,
        _: Option<ClockInstant>,
    ) -> NoticeFuture<'a, Option<central_link_protocol::message_wait_rpc::MessageStatusDetailReply>>
    {
        panic!("reporting must not query a sender")
    }

    fn report(&self, batch: ReportMessageWaits, _: ClockInstant) -> NoticeFuture<'_, bool> {
        self.0.lock().unwrap().push(batch);
        Box::pin(std::future::ready(true))
    }
}

#[tokio::test]
async fn marks_report_changes_in_batches_and_skip_unproved_or_unconfirmed_rows() {
    let at = "2026-12-25T14:18:00Z".parse().unwrap();
    let clock = ManualClock::new(at);
    let port = Reports::default();
    let mut waits = MessageWaits::default();
    let rows: Vec<_> = (0..66)
        .map(|index| DirectHandoffRow {
            message_id: format!("019a0000-0000-7000-8000-{index:012}")
                .parse()
                .unwrap(),
            target: SessionRef {
                machine_id: "019a0000-0000-7000-8000-000000000100".parse().unwrap(),
                session_id: "chat".parse().unwrap(),
            },
            expires_at: "2026-12-25T14:32:00Z".parse().unwrap(),
            delivery: workspace_model::central_mail::MessageDelivery::Auto,
            delivery_receipt_confirmed: index != 65,
            handoff: DirectHandoff::Waiting,
            target_generation: None,
        })
        .collect();
    for reason in [
        NoticeDeferred::NotOpen,
        NoticeDeferred::UnprovedRecipient,
        NoticeDeferred::NotOpen,
        NoticeDeferred::WaitingForPerson,
    ] {
        waits.start_mark(&rows);
        waits.deferred(&rows, reason, at);
        waits.flush(&port, clock.monotonic_now()).await;
    }
    let batches = port.0.lock().unwrap();
    assert_eq!(
        batches
            .iter()
            .map(|batch| batch.reports().len())
            .collect::<Vec<_>>(),
        [64, 1, 64, 1]
    );
    assert_eq!(batches[0].reports()[0].reason, MessageWaitReason::NotOpen);
    assert_eq!(
        batches[3].reports()[0].reason,
        MessageWaitReason::WaitingForPerson
    );
}
