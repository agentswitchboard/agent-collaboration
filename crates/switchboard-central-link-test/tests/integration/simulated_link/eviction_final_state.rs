//! The end-of-case reading for the eviction cases: the canonical state in
//! Central, a live round trip, then every custody event published up to and
//! including custody's own shutdown.

use central_link_protocol::{CorrelationId, DataFrame, LinkFrame, ReceiptKind, ReceiptResult};
use central_storage::SqlValue;
use switchboard_message_custody::{
    custody_status::CustodyRequestStatus, custody_task::CustodyTaskEvent,
    receipt_delivery::ReceiptFrameOutcome,
};
use tokio::sync::mpsc::error::TryRecvError;
use workspace_ids::{MessageId, RequestId};
use workspace_model::central_mail::MessageStatus;

use super::NEVER_SUBMITTED;
use crate::simulated_link::{
    custody_cases::{NetworkCustody, request_id},
    packet_flight::PacketFlight,
};

/// Exactly one delivery receipt for `message` crossed the wire, and Central
/// answered that frame's correlation exactly once, recording it.
pub(super) fn assert_one_receipt_confirmation(network: &PacketFlight, message: &MessageId) {
    let frames = network.frames();
    let sent: Vec<(&CorrelationId, usize)> = frames
        .iter()
        .filter_map(|frame| match &frame.frame {
            LinkFrame::Data(DataFrame::Receipts {
                correlation_id,
                receipts,
            }) => receipts
                .receipts()
                .iter()
                .position(|receipt| {
                    &receipt.message_id == message
                        && matches!(receipt.kind, ReceiptKind::Delivered { .. })
                })
                .map(|position| (correlation_id, position)),
            _ => None,
        })
        .collect();
    let [(correlation_id, position)] = sent.as_slice() else {
        panic!("expected one delivery receipt for {message}, sent {sent:?}");
    };
    let answers: Vec<Option<&ReceiptResult>> = frames
        .iter()
        .filter_map(|frame| match &frame.frame {
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id: answered,
                results,
            }) if answered == *correlation_id => Some(results.get(*position)),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        [Some(&ReceiptResult::Recorded)],
        "the receipt for {message} must be confirmed exactly once"
    );
}

/// Each request reached one canonical message, delivered once and confirmed
/// once over the whole case, and the link still answers a live round trip.
/// Custody is then stopped and joined with its event receiver still held, so
/// whatever it published while those checks ran, or while it shut down, is
/// read before the case ends: the receiver is drained until custody's sender
/// is gone. Every round consumed its own confirmation, so one still queued is
/// a second confirmation; a flush must have no issues, and a custody failure
/// or operator event fails the case. The wire count is taken again once the
/// joined link driver can write nothing more and the packet observer has
/// recorded the step it last wrote in.
pub(super) async fn finish_and_assert_canonical_state(
    case: NetworkCustody,
    settled: &[(RequestId, MessageId)],
) {
    for (request, message) in settled {
        assert_eq!(
            case.direct_message_rows(request).await,
            [vec![SqlValue::Text(message.to_string())]],
            "request {request} must reach exactly one message"
        );
        assert_one_receipt_confirmation(&case.link.network, message);
        assert!(matches!(
            case.central_status(message).await,
            MessageStatus::Delivered { .. }
        ));
    }
    assert!(case.central_queued_messages().await.is_empty());
    assert_eq!(
        case.status(request_id(NEVER_SUBMITTED)).await,
        CustodyRequestStatus::NotFound
    );
    case.assert_minute_writes();

    let NetworkCustody {
        link,
        calls,
        mut events,
        write_reports,
        receipt_outcomes,
        custody_group,
        ..
    } = case;
    custody_group.request_stop();
    custody_group.join().await.unwrap();
    drop(calls);
    assert!(
        write_reports.is_empty(),
        "a checked write report was never consumed"
    );
    let mut unconsumed: Vec<_> = receipt_outcomes.into_iter().collect();
    loop {
        match events.try_recv() {
            Ok(CustodyTaskEvent::Receipt(outcome)) => unconsumed.push(outcome),
            Ok(CustodyTaskEvent::Flush(report)) => {
                assert!(report.issues.is_empty(), "{:?}", report.issues);
            }
            Ok(failure @ (CustodyTaskEvent::Operator(_) | CustodyTaskEvent::Failed(_))) => {
                panic!("custody reported a failure by the end of the case: {failure:?}");
            }
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {
                panic!("the custody event sender outlived the joined custody worker");
            }
        }
    }
    assert!(
        !unconsumed
            .iter()
            .any(|outcome| matches!(outcome, ReceiptFrameOutcome::Confirmed { .. })),
        "a receipt was confirmed more than once: {unconsumed:?}"
    );
    // Custody may have handed the driver a duplicate receipt and stopped before
    // its reply, so the wire is the last witness. Join the driver, so the Mac
    // can write nothing more, then let the packet observer finish the step
    // that driver last wrote in: it records a step's segments only after the
    // step returns.
    let network = link.network.clone();
    link.close().await;
    network.step().await;
    for (_, message) in settled {
        assert_one_receipt_confirmation(&network, message);
    }
}
