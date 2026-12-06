//! The stop's flush at the renewal boundary (`approvals/R51`). Near a scheduled renewal the
//! serving loop holds a ready answer back so the renewal can take the carrier; a stop there
//! ends the socket with no renewal to follow, so the answer is written within the authority
//! lease that is still current. A lease too short to outlast a whole write still refuses it.
//! A call admitted before the stop but never taken by its handler is refused `UnknownCall` on
//! the live wire before the socket closes, not left to a lane that is already gone.

use std::{sync::atomic::Ordering, time::Duration};

use central_link_protocol::{
    DataFrame, FrameDirection, LinkCallRefusal, LinkFrame, TypedCallResult,
};
use futures_util::{FutureExt, StreamExt};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

use super::super::super::{poll_driver, read_frame};
use super::{MacCallSocket, answer_ending, correlation};
use crate::link_policy::LeaseVersion;

/// Every Mac call reply the peer has received so far.
fn replies_on_the_wire(fixture: &mut MacCallSocket) -> Vec<LinkFrame> {
    let mut replies = Vec::new();
    while let Some(Some(Ok(Message::Text(text)))) = fixture.peer.next().now_or_never() {
        let frame =
            central_link_protocol::decode_text(text.as_str(), FrameDirection::ToCentral).unwrap();
        if matches!(frame, LinkFrame::Data(DataFrame::MacCallReply { .. })) {
            replies.push(frame);
        }
    }
    replies
}

#[tokio::test]
async fn a_call_admitted_before_the_stop_and_never_taken_is_refused_on_the_live_wire() {
    // Arrange: Central's call is admitted and queued for its handler, which never takes it
    // (as when the demux stops before popping it).
    let mut fixture = MacCallSocket::start(120, None).await;
    let corr = correlation(52);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    assert!(fixture.peer.next().now_or_never().is_none());

    // Act
    fixture.shutdown.send_replace(true);
    assert!(
        !poll_driver(&fixture.turns).await,
        "the stop ends the socket"
    );

    // Assert: its correlated `UnknownCall` reached the live wire, once, before the close.
    let replies = replies_on_the_wire(&mut fixture);
    assert!(
        matches!(
            replies.as_slice(),
            [LinkFrame::Data(DataFrame::MacCallReply { correlation_id, result })]
                if *correlation_id == corr
                    && matches!(
                        **result,
                        TypedCallResult::Refused { reason: LinkCallRefusal::UnknownCall }
                    )
        ),
        "{replies:?}"
    );
    assert!(fixture.lane.mac_calls().try_next_call().is_none());
    fixture.stop().await;
}

#[tokio::test]
async fn a_stop_just_before_scheduled_renewal_flushes_the_held_answer_onto_the_live_wire() {
    // Arrange: one second before the scheduled renewal (60 s of a 120 s lease), a whole write
    // no longer fits before renewal, so the serving loop holds the given answer back.
    let mut fixture = MacCallSocket::start(120, None).await;
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;
    fixture.clock.advance(Duration::from_secs(19)).unwrap();
    let corr = correlation(50);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    let call = fixture.lane.mac_calls().try_next_call().unwrap();
    let polls_before = fixture.write_polls.load(Ordering::Relaxed);
    answer_ending(call);
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(
        fixture.write_polls.load(Ordering::Relaxed),
        polls_before,
        "the serving loop must hold the answer for the renewal"
    );
    assert!(fixture.peer.next().now_or_never().is_none());

    // Act: the stop arrives before the renewal; the old lease runs to 120 s.
    fixture.shutdown.send_replace(true);
    assert!(
        !poll_driver(&fixture.turns).await,
        "the stop ends the socket"
    );

    // Assert: the answer reached the live wire exactly once, and no renewal was attempted.
    let replies = replies_on_the_wire(&mut fixture);
    assert!(
        matches!(
            replies.as_slice(),
            [LinkFrame::Data(DataFrame::MacCallReply { correlation_id, result })]
                if *correlation_id == corr
                    && matches!(**result, TypedCallResult::Answered { .. })
        ),
        "{replies:?}"
    );
    assert!(fixture.renewed_from.try_recv().is_err());
    fixture.stop().await;
}

#[tokio::test]
async fn a_stop_with_an_authority_lease_too_short_for_a_whole_write_writes_nothing() {
    // Arrange: the renewal's lease never arrives, so the 120 s authority is the only one.
    let (_never_released, held_lease) = oneshot::channel();
    let mut fixture = MacCallSocket::start(120, Some(held_lease)).await;
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    assert!(poll_driver(&fixture.turns).await);
    assert_eq!(
        read_frame(&mut fixture.peer).now_or_never(),
        Some(LinkFrame::Ping)
    );
    assert_eq!(fixture.renewed_from.try_recv().unwrap(), LeaseVersion(1));
    fixture.send_frame(LinkFrame::Pong).await;
    assert!(poll_driver(&fixture.turns).await);
    fixture.heartbeat_after(20).await;
    fixture.heartbeat_after(20).await;
    // 116 s: four seconds of authority are left, less than one write's window.
    fixture.clock.advance(Duration::from_secs(16)).unwrap();
    let corr = correlation(51);
    fixture.send_deliver_ending(&corr).await;
    assert!(poll_driver(&fixture.turns).await);
    let call = fixture.lane.mac_calls().try_next_call().unwrap();
    answer_ending(call);
    assert!(poll_driver(&fixture.turns).await);
    let crossed_before = fixture.crossed.load(Ordering::Relaxed);

    // Act
    fixture.shutdown.send_replace(true);
    assert!(
        !poll_driver(&fixture.turns).await,
        "the stop ends the socket"
    );

    // Assert: the expiring authority fences the flush; nothing crossed.
    assert_eq!(fixture.crossed.load(Ordering::Relaxed), crossed_before);
    assert_eq!(replies_on_the_wire(&mut fixture), Vec::new());
    fixture.stop().await;
}
