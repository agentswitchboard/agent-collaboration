//! The machine link's ticket authority subscription (`sessions/DEL-23`). Central's refusal of a
//! session is its answer, so the sink is told and the connection keeps carrying every other
//! call; a frame for another session, or one the sink cannot apply, replaces the connection.
#![expect(
    clippy::panic,
    reason = "The scripted Central fails at the exact frame or settlement it did not get."
)]

use std::sync::{Arc, Mutex};

use central_link_protocol::{
    CentralCall, CentralCallReply, DataFrame, FrameDirection, LinkFrame, MacWorkCall, MacWorkRpc,
    TypedCallResult, decode_text, encode_text,
    session_lifecycle_rpc::EndFleetSessionRpc,
    ticket_authority_feed::{
        RevocationSyncReady, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
        TicketAuthorityRefused,
    },
};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use switchboard_central_link::{
    central_call_lane::{CallSettlement, CentralCallSubmission},
    link_lane::link_lane_channel,
    link_policy::LinkStatus,
    ticket_authority_lane::TicketAuthoritySink,
};
use tokio::{net::TcpStream, sync::watch};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use workspace_ids::TicketAuthoritySyncId;

use super::{Fixture, machine, text, tick, welcome};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000001";
const SESSION: &str = "019f0000-0000-7000-8000-000000000002";
const OTHER_SYNC: &str = "019f0000-0000-7000-8000-0000000000f1";

/// Records what the link hands the Host. Like the Host's gate, it lets no frame in these cases
/// continue a session: a refusal ends the session, and a Ready before any snapshot is out of order.
struct RecordingSink {
    begun: Mutex<Vec<TicketAuthoritySyncId>>,
    lost: Mutex<usize>,
    received: watch::Sender<Vec<TicketAuthorityFeedFrame>>,
}

impl TicketAuthoritySink for RecordingSink {
    fn begin(&self, sync_id: TicketAuthoritySyncId) {
        self.begun.lock().unwrap().push(sync_id);
    }

    fn link_lost(&self) {
        *self.lost.lock().unwrap() += 1;
    }

    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool {
        self.received.send_modify(|frames| frames.push(frame));
        false
    }
}

/// A driver whose lane subscribes every registered connection, with its first connection
/// registered and subscribed. Returns the subscription's session.
async fn subscribed() -> (
    Fixture,
    Arc<RecordingSink>,
    WebSocketStream<TcpStream>,
    TicketAuthoritySyncId,
) {
    let sink = Arc::new(RecordingSink {
        begun: Mutex::default(),
        lost: Mutex::default(),
        received: watch::Sender::new(Vec::new()),
    });
    let (handle, owner) = link_lane_channel();
    let lane = (handle, owner.with_ticket_authority(sink.clone()));
    let mut fixture = Fixture::start_with_lane(lane, None, false).await;
    let mut socket = fixture.accept().await;
    assert_eq!(fixture.acquired.recv().await, Some(None));
    welcome(&mut socket).await;
    let LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) =
        decode_text(&text(&mut socket).await, FrameDirection::ToCentral).unwrap()
    else {
        panic!("a registered connection subscribes to the ticket authority feed");
    };
    assert_eq!(subscribe.target_machine_id, machine());
    assert_eq!(
        *sink.begun.lock().unwrap(),
        std::slice::from_ref(&subscribe.sync_id)
    );
    fixture
        .status
        .wait_for(|status| matches!(status, LinkStatus::Connected { .. }))
        .await
        .unwrap();
    (fixture, sink, socket, subscribe.sync_id)
}

async fn send(socket: &mut WebSocketStream<TcpStream>, frame: TicketAuthorityFeedFrame) {
    let wire = encode_text(&LinkFrame::Data(frame.into()), FrameDirection::ToRouter).unwrap();
    socket.send(Message::Text(wire.into())).await.unwrap();
}

fn refused(sync_id: TicketAuthoritySyncId) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Refused(TicketAuthorityRefused {
        sync_id,
        reason: TicketAuthorityRefusal::Unavailable {},
    })
}

fn end_call() -> MacWorkCall {
    EndFleetSessionRpc::work_request(
        serde_json::from_value(json!(ORGANIZATION)).unwrap(),
        serde_json::from_value(json!({
            "target": {"kind": "centralId", "sessionId": SESSION, "attachmentGeneration": 1},
            "cause": {"kind": "givenUp"}
        }))
        .unwrap(),
    )
}

async fn answer_end_call(socket: &mut WebSocketStream<TcpStream>) {
    let LinkFrame::Data(DataFrame::CallCentral {
        correlation_id,
        request,
    }) = decode_text(&text(socket).await, FrameDirection::ToCentral).unwrap()
    else {
        panic!("the connection must still carry the Central call");
    };
    assert!(matches!(*request, CentralCall::EndFleetSession(_)));
    let reply: CentralCallReply = serde_json::from_value(json!({
        "call": "endFleetSession",
        "envelope": {"target": ORGANIZATION, "body": {"result": "noSuchSession"}}
    }))
    .unwrap();
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result: Box::new(TypedCallResult::Answered { reply }),
    });
    let wire = encode_text(&frame, FrameDirection::ToRouter).unwrap();
    socket.send(Message::Text(wire.into())).await.unwrap();
}

/// Central refusing the session (here `Unavailable`, as with no ticket custody) reaches the sink,
/// which fences reads; the same connection stays connected and answers a Central call after it.
///
/// Wrong-build falsifier: a link that replaced the connection on the refusal closes the socket,
/// so the call is never carried and the connection reconnects.
#[tokio::test]
async fn a_refused_session_reaches_the_sink_and_keeps_the_connection_for_central_calls() {
    let (mut fixture, sink, mut socket, sync_id) = subscribed().await;
    send(&mut socket, refused(sync_id.clone())).await;
    sink.received
        .subscribe()
        .wait_for(|frames| *frames == [refused(sync_id.clone())])
        .await
        .unwrap();

    let calls = fixture.inbox_events.lane.central_calls();
    let CentralCallSubmission::Accepted(receipt) = calls.submit(end_call(), tick(10)) else {
        panic!("the connection must still admit Central calls after a refusal");
    };
    answer_end_call(&mut socket).await;
    let CallSettlement::Answered(reply) = receipt.resolve().await else {
        panic!("the Central call on the refused connection was not answered");
    };
    assert!(EndFleetSessionRpc::take_work_reply(*reply).is_some());
    assert!(matches!(
        &*fixture.status.borrow_and_update(),
        LinkStatus::Connected { .. }
    ));
    assert_eq!(*sink.lost.lock().unwrap(), 0, "the connection never ended");
    assert!(
        fixture.acquired.try_recv().is_err(),
        "no reconnection was asked for"
    );
    fixture.stop().await;
}

/// Positive control: a frame for another session, and a frame of this session the sink cannot
/// apply, each replace the connection and tell the sink the link was lost.
#[tokio::test]
async fn a_frame_for_another_session_or_one_the_sink_cannot_apply_replaces_the_connection() {
    for wrong_session in [true, false] {
        let (fixture, sink, mut socket, sync_id) = subscribed().await;
        let frame = if wrong_session {
            refused(OTHER_SYNC.parse().unwrap())
        } else {
            TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
                sync_id,
                last_stream_seq: 0,
                ready_durable_seq: 1,
            })
        };
        send(&mut socket, frame.clone()).await;
        assert!(matches!(
            socket.next().await,
            None | Some(Ok(Message::Close(_)) | Err(_))
        ));
        fixture.stop().await;
        let expected_received = if wrong_session { vec![] } else { vec![frame] };
        assert_eq!(*sink.received.borrow(), expected_received);
        assert!(
            *sink.lost.lock().unwrap() >= 1,
            "the sink fenced on the loss"
        );
    }
}
