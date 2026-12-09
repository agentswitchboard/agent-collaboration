//! Commands on an admitted link wait their turn in the bounded queue: an immediate request
//! queues behind an awaited answer instead of reporting `WriterBusy`, and a queued request
//! whose submitter stopped waiting never reaches the wire.

use std::time::Duration;

use central_link_client::{
    ImmediateRequestCommand, LinkLaneDisposition, ReadyLinkLane, UntouchedCommand,
    WriteBatchCommand, WriteBatchDisposition,
};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, LinkRequestBatch, RequestStatusAnswer, decode_text,
};
use futures_util::FutureExt;
use workspace_model::central_mail::NoticeCadence;

use super::{
    Fixture,
    admitted_commands::{
        admit, cadence_answer, correlation, mail_write, send_answer, status_command,
    },
    text, tick,
};

#[tokio::test]
async fn queued_immediate_requests_wait_their_turn_and_abandoned_ones_never_reach_the_wire() {
    let mut fixture = Fixture::new().await;
    let lane = fixture.inbox_events.lane.clone();
    let mut socket = fixture.accept().await;
    let admitted = admit(&mut fixture, &mut socket, &lane).await;
    let mut status = lane.request_status(status_command(&admitted, 12));
    let _ = tokio::select! { wire = text(&mut socket) => wire, _ = &mut status => panic!("fixture expected status on the wire") };
    let mut batch = lane.submit_write_batch(WriteBatchCommand {
        connection: admitted.connection.clone(),
        send_before: tick(3),
        requests: LinkRequestBatch::new(vec![mail_write(13)]).unwrap(),
    });
    assert!(batch.as_mut().now_or_never().is_none());
    let (lane_ref, connection) = (&lane, &admitted.connection);
    let immediate = move |number: u8| {
        lane_ref.submit_immediate_request(ImmediateRequestCommand {
            connection: connection.clone(),
            send_before: tick(8),
            request: Box::new(mail_write(number)),
        })
    };
    let mut abandoned = immediate(15);
    let mut waiting = [
        (14, immediate(14)),
        (16, immediate(16)),
        (17, immediate(17)),
        (18, immediate(18)),
    ];
    assert!(abandoned.as_mut().now_or_never().is_none());
    for (number, request) in &mut waiting {
        assert!(
            request.as_mut().now_or_never().is_none(),
            "immediate request {number} must queue behind the status answer, not report WriterBusy"
        );
    }
    drop(abandoned);

    fixture.clock.advance(Duration::from_secs(3)).unwrap();
    send_answer(
        &mut socket,
        DataFrame::RequestStatusReply {
            correlation_id: correlation(12),
            result: Box::new(RequestStatusAnswer::NotFound),
        },
    )
    .await;
    assert!(matches!(status.await, LinkLaneDisposition::Answered { .. }));
    assert_eq!(
        batch.await,
        WriteBatchDisposition::NotReached {
            cause: UntouchedCommand::SendWindowElapsed
        },
        "queued batch must not leave at its exclusive boundary"
    );

    for (number, mut request) in waiting {
        let wire = tokio::select! {
            wire = text(&mut socket) => wire,
            outcome = &mut request => panic!("request {number} settled before its frame: {outcome:?}"),
        };
        let LinkFrame::Data(DataFrame::Request { request: written }) =
            decode_text(&wire, FrameDirection::ToCentral).unwrap()
        else {
            panic!("expected immediate request {number} on the wire");
        };
        assert_eq!(
            written.correlation_id(),
            &correlation(number),
            "the next frame is the next waiting request; the abandoned one never leaves"
        );
        send_answer(
            &mut socket,
            DataFrame::Reply {
                correlation_id: correlation(number),
                result: Box::new(cadence_answer(NoticeCadence::M25)),
            },
        )
        .await;
        assert!(
            matches!(request.await, LinkLaneDisposition::Answered { .. }),
            "immediate request {number} must be answered after waiting its turn"
        );
    }
    fixture.stop().await;
}
