//! A socket can lose a whole receipt frame or its answer. Both decisions stay on the Mac.
use super::super::{
    DataFrame, Duration, FrameKind, InFlightFrame, LinkFrame, MessageId, MessageStatus,
    NetworkCustody, ReceiptKind, ReceiptResult, assert_one_offer_per_socket, offered_message,
    offers_for, run_link_case,
};
use fleet_runtime::PausePoint;
use switchboard_machine_core_store::InboxReceipt;

async fn two_offers(case: &mut NetworkCustody, hold_second: bool) -> [MessageId; 2] {
    let first = case.enqueue(1).await;
    let second = case.enqueue(2).await;
    assert_eq!(first.flush_at, second.flush_at);
    let after = if hold_second {
        case.link.network.hold_after(FrameKind::Offer, 1)
    } else {
        case.link.network.frames().len()
    };
    case.first_flush(&first).await;
    let first = case.link.network.seen(after, FrameKind::Offer).await;
    let second = case.link.network.seen_nth(after, FrameKind::Offer, 1).await;
    assert_ne!(offered_message(&first), offered_message(&second));
    case.wait_for_kept(offered_message(&first)).await;
    [
        offered_message(&first).clone(),
        offered_message(&second).clone(),
    ]
}

async fn pending(case: &mut NetworkCustody) -> Vec<InboxReceipt> {
    let rows = case.inbox.pending_receipts().await.unwrap();
    assert!(rows.corrupt_rows.is_empty());
    rows.healthy
}

async fn send_at_mark(case: &NetworkCustody, expected: &[InboxReceipt]) -> InFlightFrame {
    let after = case.link.network.frames().len();
    case.advance_to_next_mark().await;
    let sent = case.link.network.seen(after, FrameKind::Receipt).await;
    let LinkFrame::Data(DataFrame::Receipts { receipts, .. }) = &sent.frame else {
        panic!("expected a receipt frame");
    };
    assert_eq!(receipts.receipts().len(), expected.len());
    for (receipt, row) in receipts.receipts().iter().zip(expected) {
        assert_eq!(receipt.message_id, row.message_id);
        assert!(matches!(receipt.kind, ReceiptKind::Delivered { arrived_at }
            if arrived_at.timestamp_millis() == row.received_at_ms));
    }
    sent
}

async fn confirm_both(mut case: NetworkCustody, decisions: &[InboxReceipt], port: u16) {
    assert_eq!(pending(&mut case).await, decisions);
    let replay = send_at_mark(&case, decisions).await;
    assert_eq!(replay.connection_port, port);
    case.wait_for_confirmation(&[ReceiptResult::Recorded, ReceiptResult::Recorded])
        .await;
    assert!(pending(&mut case).await.is_empty());
    for row in decisions {
        case.wait_for_kept(&row.message_id).await;
        assert!(matches!(
            case.central_status(&row.message_id).await,
            MessageStatus::Delivered { .. }
        ));
        assert_one_offer_per_socket(&case, &row.message_id);
    }
    case.close().await;
}

#[test]
fn a_disconnect_before_receipt_batch_commit_keeps_both_decisions_and_reoffers_both() {
    run_link_case(|link| async move {
        let mut case = NetworkCustody::start(link).await;
        let [first, second] = two_offers(&mut case, false).await;
        case.wait_for_kept(&second).await;
        let decisions = pending(&mut case).await;
        assert_eq!(decisions.len(), 2);
        // Once Central receives the frame, resetting the Mac cannot cancel its write.
        case.link.network.hold_next(FrameKind::Receipt);
        let sent = send_at_mark(&case, &decisions).await;
        case.link.network.discard().await;

        case.advance_to(sent.sent_at + Duration::from_secs(7));
        case.link.reset_socket().await;
        assert_eq!(pending(&mut case).await, decisions);
        let after = case.link.network.frames().len();
        case.link.reconnect().await;
        let welcome = case.link.network.seen(after, FrameKind::Welcome).await;
        assert_ne!(welcome.connection_port, sent.connection_port);
        let statuses = [
            case.central_status(&first).await,
            case.central_status(&second).await,
        ];
        assert_eq!(
            statuses,
            [const {
                MessageStatus::Sent {
                    deadline_passed: false,
                }
            }; 2]
        );
        for id in [&first, &second] {
            let repeated = case
                .link
                .network
                .seen_matching(
                    after,
                    |frame| frame.kind == FrameKind::Offer && offered_message(frame) == id,
                    0,
                )
                .await;
            assert_eq!(repeated.connection_port, welcome.connection_port);
            assert_eq!(offers_for(&case, id).len(), 2);
        }
        confirm_both(case, &decisions, welcome.connection_port).await;
    });
}

#[test]
fn a_disconnect_after_committed_receipt_frame_keeps_both_decisions_and_only_reoffers_the_unrecorded_one()
 {
    run_link_case(|link| async move {
        let mut case = NetworkCustody::start(link).await;
        let [recorded, unrecorded] = two_offers(&mut case, true).await;
        let first = pending(&mut case).await;
        assert!(matches!(first.as_slice(), [row] if row.message_id == recorded));
        let central = case
            .link
            .central
            .host
            .central(&case.link.central.organization_id)
            .await
            .unwrap();
        let mut first_commit = central
            .runtime()
            .pause_points()
            .hold_engine(PausePoint::AfterEngineCommit, recorded.as_str());
        let sent = send_at_mark(&case, &first).await;
        first_commit.until_held().await;
        case.link.network.release_and_wait().await;
        case.wait_for_kept(&unrecorded).await;
        let decisions = pending(&mut case).await;
        assert!(
            matches!(decisions.as_slice(), [one,two] if Some(one)==first.first() && two.message_id==unrecorded)
        );
        let after = case.link.network.frames().len();
        case.advance_to(sent.sent_at + Duration::from_secs(7));
        case.link.reset_socket().await;
        case.link.reconnect().await;
        let repeated = case.link.network.seen(after, FrameKind::Offer).await;
        assert_ne!(repeated.connection_port, sent.connection_port);
        assert_eq!(offered_message(&repeated), &unrecorded);
        assert!(matches!(
            case.central_status(&recorded).await,
            MessageStatus::Delivered { .. }
        ));
        assert_eq!(
            case.central_status(&unrecorded).await,
            MessageStatus::Sent {
                deadline_passed: false
            }
        );
        assert_eq!(offers_for(&case, &recorded).len(), 1);
        assert_eq!(offers_for(&case, &unrecorded).len(), 2);
        first_commit.release();
        confirm_both(case, &decisions, repeated.connection_port).await;
    });
}
