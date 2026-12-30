#![forbid(unsafe_code)]
//! Notice and wake handover to a Claude Code terminal, read through a real registry on
//! disk and a recording peer writer.

use super::*;
use router_clock::ClockNow as _;
use std::time::Duration;

use crate::push_delivery_test_support::{
    MACHINE, OTHER_MACHINE, PeerRegistry, RecordingPeerWriter, claimed_notice, mail_target,
    manual_clock, wake_request,
};

async fn ready_result(
    registry: &PeerRegistry,
    writer: Arc<RecordingPeerWriter>,
    machine: &str,
) -> Result<Box<dyn ManagedNoticeRun>, NoticeDeferred> {
    let adapter = ClaudePeerNoticeAdapter::new(registry.terminals(writer, manual_clock()));
    adapter.ready(&mail_target(machine)).await
}

fn deferral(result: Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>) -> NoticeDeferred {
    match result {
        Ok(_) => panic!("expected the notice to wait"),
        Err(deferred) => deferred,
    }
}

#[tokio::test]
async fn an_open_terminal_gets_the_notice_words_and_its_socket_answer_settles_the_claim() {
    let registry = PeerRegistry::writable();
    let clock = manual_clock();
    let taken_at = clock.utc_now();
    for (writer, expected) in [
        (
            RecordingPeerWriter::written(),
            NoticeWriteOutcome::Written { taken_at },
        ),
        (
            RecordingPeerWriter::not_submitted(),
            NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake),
        ),
        (
            RecordingPeerWriter::unknown(),
            NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
        ),
    ] {
        // Arrange
        let adapter =
            ClaudePeerNoticeAdapter::new(registry.terminals(writer.clone(), clock.clone()));
        let target = mail_target(MACHINE);
        let (notice, _authority) = claimed_notice(&clock, target.clone());
        let text = notice.text();
        // Act
        let run = adapter.ready(&target).await.expect("an open terminal");
        let outcome = run.offer(notice).await;
        // Assert: one write of the notice words, settled by what the socket said.
        assert_eq!(writer.writes(), vec![text]);
        assert_eq!(outcome, expected);
    }
}

#[tokio::test]
async fn a_terminal_that_is_not_open_or_not_provable_never_gets_a_run() {
    let writer = RecordingPeerWriter::written();
    assert_eq!(
        deferral(ready_result(&PeerRegistry::empty(), writer.clone(), MACHINE).await),
        NoticeDeferred::NotOpen
    );
    assert_eq!(
        deferral(ready_result(&PeerRegistry::live_unsupported(), writer.clone(), MACHINE).await),
        NoticeDeferred::NoWayIn
    );
    {
        let registry = PeerRegistry::ambiguous();
        assert_eq!(
            deferral(ready_result(&registry, writer.clone(), MACHINE).await),
            NoticeDeferred::UnprovedRecipient
        );
    }
    assert_eq!(
        deferral(ready_result(&PeerRegistry::writable(), writer.clone(), OTHER_MACHINE).await),
        NoticeDeferred::UnprovedRecipient
    );
    assert!(writer.writes().is_empty());
}

#[tokio::test]
async fn an_expired_or_retired_claim_is_never_written() {
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    let clock = manual_clock();
    let adapter = ClaudePeerNoticeAdapter::new(registry.terminals(writer.clone(), clock.clone()));
    let target = mail_target(MACHINE);

    // Expired: the injected clock passes the claim's monotonic cutoff before the take.
    let (notice, _authority) = claimed_notice(&clock, target.clone());
    let run = adapter.ready(&target).await.expect("an open terminal");
    clock
        .advance(Duration::from_secs(61))
        .expect("advance clock");
    assert_eq!(
        run.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::Expired)
    );

    // Retired: custody closed its authority before the writer took the claim.
    let (notice, authority) = claimed_notice(&clock, target.clone());
    authority.close();
    let run = adapter.ready(&target).await.expect("an open terminal");
    assert_eq!(
        run.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RunChanged)
    );

    // A claim for another address offered to this terminal's run.
    let (other, _authority) = claimed_notice(&clock, mail_target(OTHER_MACHINE));
    let run = adapter.ready(&target).await.expect("an open terminal");
    assert_eq!(
        run.offer(other).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RunChanged)
    );
    assert!(writer.writes().is_empty());
}

async fn offer_wake(
    registry: &PeerRegistry,
    writer: Arc<RecordingPeerWriter>,
    delivery: MessageDelivery,
) -> WakeTierOutcome {
    let adapter = ClaudePeerWakeAdapter::new(
        registry.terminals(writer, manual_clock()),
        "Build Mac".to_owned().try_into().expect("machine label"),
    );
    adapter.offer_wake(&wake_request(delivery, false)).await
}

#[tokio::test]
async fn auto_and_steer_wakes_are_written_as_one_user_message() {
    let registry = PeerRegistry::writable();
    let accepted_at = manual_clock().utc_now();
    for delivery in [MessageDelivery::Auto, MessageDelivery::Steer] {
        let writer = RecordingPeerWriter::written();
        assert_eq!(
            offer_wake(&registry, writer.clone(), delivery).await,
            WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { accepted_at }))
        );
        let writes = writer.writes();
        assert_eq!(writes.len(), 1);
        assert!(writes[0].starts_with("⏰ Router wake @Build Mac · \"check the build\" · "));
    }
}

#[tokio::test]
async fn a_queued_wake_waits_and_writer_answers_settle_the_wake() {
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    assert_eq!(
        offer_wake(&registry, writer.clone(), MessageDelivery::Queue).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    assert!(writer.writes().is_empty());
    assert_eq!(
        offer_wake(
            &registry,
            RecordingPeerWriter::not_submitted(),
            MessageDelivery::Auto
        )
        .await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    assert_eq!(
        offer_wake(
            &registry,
            RecordingPeerWriter::unknown(),
            MessageDelivery::Steer
        )
        .await,
        WakeTierOutcome::Handled(Err(WakeHandoverUncertain))
    );
}

#[tokio::test]
async fn registry_answers_decide_whether_the_terminal_owns_the_wake() {
    let writer = RecordingPeerWriter::written();
    assert_eq!(
        offer_wake(
            &PeerRegistry::empty(),
            writer.clone(),
            MessageDelivery::Auto
        )
        .await,
        WakeTierOutcome::NotMine
    );
    assert_eq!(
        offer_wake(
            &PeerRegistry::ambiguous(),
            writer.clone(),
            MessageDelivery::Auto
        )
        .await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Refused(
            MessageRefusal::AmbiguousSession
        )))
    );
    assert_eq!(
        offer_wake(
            &PeerRegistry::live_unsupported(),
            writer.clone(),
            MessageDelivery::Auto
        )
        .await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    assert!(writer.writes().is_empty());
}

#[tokio::test]
async fn rex_changes_approval_and_wake_routing_but_an_open_unsupported_terminal_has_no_notice_route()
 {
    use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery as Answer;
    let registry = PeerRegistry::live_unsupported();
    let terminals = registry.terminals(RecordingPeerWriter::written(), manual_clock());
    let target = mail_target(MACHINE);
    assert_eq!(
        terminals.approval(&target, "id", false).await,
        Answer::Failed
    );
    assert_eq!(
        terminals.approval(&target, "id", true).await,
        Answer::NotHere
    );
    assert_eq!(
        deferral(
            ClaudePeerNoticeAdapter::new(terminals.clone())
                .ready(&target)
                .await
        ),
        NoticeDeferred::NoWayIn
    );
    let wake = ClaudePeerWakeAdapter::new(terminals, "Build Mac".to_owned().try_into().unwrap())
        .with_rex(true);
    assert_eq!(
        wake.offer_wake(&wake_request(MessageDelivery::Auto, false))
            .await,
        WakeTierOutcome::NotMine
    );
    let ambiguous = PeerRegistry::ambiguous();
    assert_eq!(
        ambiguous
            .terminals(RecordingPeerWriter::written(), manual_clock())
            .approval(&target, "id", true)
            .await,
        Answer::Failed
    );
}

#[tokio::test]
async fn unreadable_live_record_returns_lookup_unavailable_without_calling_before_write() {
    let registry = PeerRegistry::empty();
    let pid = std::process::id();
    std::fs::write(registry.root.path().join(format!("{pid}.json")), "{broken")
        .expect("write unreadable live peer record");
    let writer = RecordingPeerWriter::written();
    let terminals = registry.terminals(writer.clone(), manual_clock());
    let before_write = std::sync::atomic::AtomicBool::new(false);
    let outcome = terminals
        .approval_outcome(
            &mail_target(MACHINE),
            "only the id",
            true,
            Duration::from_secs(5),
            || before_write.store(true, std::sync::atomic::Ordering::SeqCst),
        )
        .await;
    assert_eq!(outcome, TerminalApprovalOutcome::LookupUnavailable);
    assert!(!before_write.load(std::sync::atomic::Ordering::SeqCst));
    assert!(writer.writes().is_empty());
}
