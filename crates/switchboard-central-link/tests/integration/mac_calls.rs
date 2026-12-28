#![expect(
    clippy::panic,
    reason = "Unexpected socket or lane outcomes fail the test."
)]

use std::time::Duration;

use central_link_client::{LinkLaneDisposition, ReadyLinkLane, RegisteredConnection};
use central_link_protocol::{
    CorrelationId, DataFrame, FrameDirection, HandledMacCalls, LinkCallRefusal, LinkFrame, MacCall,
    MacCallKind, MacCallReply, TokenRenewalResult, TypedCallResult,
    approval_rpc::DeliverEndingReply, decode_text, encode_text,
};
use futures_util::{SinkExt, StreamExt};
use router_clock::RuntimeClock;
use serde_json::json;
use switchboard_central_link::link_lane::LinkLaneHandle;
use tokio::net::TcpStream;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};
use workspace_ids::RouterRunId;

use super::{
    Fixture,
    admitted_commands::{mail_write, send_answer},
    machine, registration_request, text, tick, welcome_before_registration,
    welcome_expecting_capabilities,
};

#[path = "mac_calls_bounds.rs"]
mod bounds;

pub(super) const ORG_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000010";
pub(super) const ENROLLMENT_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000011";
const REQUEST_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000012";
const DIGEST: &str =
    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub(super) fn handled_endings() -> HandledMacCalls {
    HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap()
}

pub(super) fn correlation(index: u32) -> CorrelationId {
    format!("01890f2e-7b4c-7cc0-98c4-{index:012x}")
        .parse()
        .unwrap()
}

pub(super) fn deliver_ending_wire(
    correlation_id: &CorrelationId,
    machine_id: &str,
    run_id: &RouterRunId,
) -> String {
    json!({
        "kind": "callMac",
        "correlationId": correlation_id,
        "request": {
            "call": "deliverEnding",
            "envelope": {
                "target": {
                    "organizationId": ORG_ID,
                    "machineId": machine_id,
                    "enrollmentId": ENROLLMENT_ID,
                    "routerRun": run_id.as_str(),
                },
                "body": {
                    "requestId": REQUEST_ID,
                    "contentsDigest": DIGEST,
                    "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
                }
            }
        }
    })
    .to_string()
}

fn approval_notice_wire(correlation_id: &CorrelationId) -> String {
    json!({
        "kind": "callMac",
        "correlationId": correlation_id,
        "request": {
            "call": "approvalNotice",
            "envelope": {
                "target": {
                    "organizationId": ORG_ID,
                    "machineId": machine().as_str(),
                    "enrollmentId": ENROLLMENT_ID,
                    "sessionId": "01890f2e-7b4c-7cc0-98c4-0000000000a3"
                },
                "body": {"requestId": REQUEST_ID}
            }
        }
    })
    .to_string()
}

pub(super) fn unknown_call_wire(correlation_id: &CorrelationId) -> String {
    json!({
        "kind": "callMac",
        "correlationId": correlation_id,
        "request": {
            "call": "fixtureFutureCall",
            "envelope": {
                "target": machine().as_str(),
                "body": {"sequence": 7}
            }
        }
    })
    .to_string()
}

pub(super) async fn wait_registered(lane: &LinkLaneHandle) -> RegisteredConnection {
    lane.watch_registered()
        .wait_for(Option::is_some)
        .await
        .unwrap()
        .clone()
        .unwrap()
}

pub(super) async fn wait_next_registered(
    lane: &LinkLaneHandle,
    previous: &RegisteredConnection,
) -> RegisteredConnection {
    lane.watch_registered()
        .wait_for(|current| {
            current.as_ref().is_some_and(|registered| {
                registered.admitted().connection != previous.admitted().connection
            })
        })
        .await
        .unwrap()
        .clone()
        .unwrap()
}

pub(super) async fn expect_mac_call_reply(
    socket: &mut WebSocketStream<TcpStream>,
) -> (CorrelationId, TypedCallResult<MacCallReply>) {
    let raw = text(socket).await;
    let LinkFrame::Data(DataFrame::MacCallReply {
        correlation_id,
        result,
    }) = decode_text(&raw, FrameDirection::ToCentral).unwrap()
    else {
        panic!("expected MacCallReply frame, got: {raw}");
    };
    (correlation_id, *result)
}

pub(super) async fn ordinary_exchange(
    lane: &LinkLaneHandle,
    socket: &mut WebSocketStream<TcpStream>,
    registered: &RegisteredConnection,
) {
    let request = mail_write(31);
    let correlation_id = request.correlation_id().clone();
    let answer = serde_json::from_value(json!({
        "kind": "mail", "reply": {"kind": "done", "value": {
            "kind": "noticeCadenceSet", "cadence": "m25"
        }}
    }))
    .unwrap();
    let mut outcome = lane.submit_immediate_request(central_link_client::ImmediateRequestCommand {
        connection: registered.admitted().connection.clone(),
        send_before: tick(500),
        request: Box::new(request),
    });
    let frame = tokio::select! {
        raw = text(socket) => raw,
        disposition = &mut outcome => panic!("ordinary exchange ended early: {disposition:?}"),
    };
    assert!(matches!(
        decode_text(&frame, FrameDirection::ToCentral).unwrap(),
        LinkFrame::Data(DataFrame::Request { .. })
    ));
    send_answer(
        socket,
        DataFrame::Reply {
            correlation_id,
            result: Box::new(answer),
        },
    )
    .await;
    assert!(matches!(
        outcome.await,
        LinkLaneDisposition::Answered { .. }
    ));
}

#[tokio::test]
async fn announced_deliver_ending_is_handled_once_with_reply_refusal_and_duplicate_suppression() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    assert_eq!(mac_calls.handled_calls(), &handled_endings());
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let registered = wait_registered(&lane).await;

    let corr1 = correlation(1);
    let wire1 = deliver_ending_wire(&corr1, machine().as_str(), registered.router_run());
    socket
        .send(Message::Text(wire1.clone().into()))
        .await
        .unwrap();
    // Duplicate while waiting untaken
    socket
        .send(Message::Text(wire1.clone().into()))
        .await
        .unwrap();

    let incoming = mac_calls.next_call().await.unwrap();
    assert_eq!(incoming.connection, registered);
    let MacCall::DeliverEnding(envelope) = *incoming.request else {
        panic!("expected DeliverEnding request");
    };
    assert_eq!(&envelope.target.router_run, registered.router_run());

    // Duplicate while handler holds the answer
    socket
        .send(Message::Text(wire1.clone().into()))
        .await
        .unwrap();
    let expected_reply =
        MacCallReply::deliver_ending(envelope.target, DeliverEndingReply::Received {});
    incoming.answer.answer(expected_reply.clone()).unwrap();

    let (reply_corr, result) = expect_mac_call_reply(&mut socket).await;
    assert_eq!(reply_corr, corr1);
    assert_eq!(
        result,
        TypedCallResult::Answered {
            reply: expected_reply
        }
    );

    // Duplicate after writing (both known and unknown name)
    socket.send(Message::Text(wire1.into())).await.unwrap();
    socket
        .send(Message::Text(unknown_call_wire(&corr1).into()))
        .await
        .unwrap();

    // Second call refused by the handler
    let corr2 = correlation(2);
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr2, machine().as_str(), registered.router_run()).into(),
        ))
        .await
        .unwrap();
    let second = mac_calls.next_call().await.unwrap();
    second.answer.refuse(LinkCallRefusal::NotPermitted).unwrap();
    let (reply_corr2, result2) = expect_mac_call_reply(&mut socket).await;
    assert_eq!(reply_corr2, corr2);
    assert_eq!(
        result2,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    );

    assert!(mac_calls.try_next_call().is_none());
    ordinary_exchange(&lane, &mut socket, &registered).await;
    fixture.stop().await;
}

#[tokio::test]
async fn unannounced_unknown_and_wrong_target_calls_are_refused_and_repeats_ignored() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let registered = wait_registered(&lane).await;

    // 1. Unannounced kind (approvalNotice)
    let corr_notice = correlation(10);
    let notice_wire = approval_notice_wire(&corr_notice);
    socket
        .send(Message::Text(notice_wire.clone().into()))
        .await
        .unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut socket).await,
        (
            corr_notice.clone(),
            TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall,
            }
        )
    );
    socket
        .send(Message::Text(notice_wire.into()))
        .await
        .unwrap();

    // 2. Unknown call name
    let corr_unknown = correlation(11);
    let unknown_wire = unknown_call_wire(&corr_unknown);
    socket
        .send(Message::Text(unknown_wire.clone().into()))
        .await
        .unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut socket).await,
        (
            corr_unknown.clone(),
            TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall,
            }
        )
    );
    socket
        .send(Message::Text(unknown_wire.into()))
        .await
        .unwrap();

    // 3. Wrong machine ID
    let corr_wrong_mac = correlation(12);
    socket
        .send(Message::Text(
            deliver_ending_wire(
                &corr_wrong_mac,
                "01890f2e-7b4c-7cc0-98c4-0000000000ff",
                registered.router_run(),
            )
            .into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut socket).await,
        (
            corr_wrong_mac.clone(),
            TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            }
        )
    );
    // Repeat under an unknown name -> still ignored!
    socket
        .send(Message::Text(unknown_call_wire(&corr_wrong_mac).into()))
        .await
        .unwrap();

    // 4. Wrong RouterRunId
    let corr_wrong_run = correlation(13);
    let other_run: RouterRunId = "01890f2e-7b4c-7cc0-98c4-0000000000ee".parse().unwrap();
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr_wrong_run, machine().as_str(), &other_run).into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut socket).await,
        (
            corr_wrong_run.clone(),
            TypedCallResult::Refused {
                reason: LinkCallRefusal::WrongTarget,
            }
        )
    );
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr_wrong_run, machine().as_str(), registered.router_run())
                .into(),
        ))
        .await
        .unwrap();

    assert!(mac_calls.try_next_call().is_none());
    ordinary_exchange(&lane, &mut socket, &registered).await;
    fixture.stop().await;
}

#[tokio::test]
async fn a_call_before_registration_closes_without_capabilities_reply_or_handoff() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    let mut socket = fixture.accept().await;
    // The unregistered socket has announced no capabilities: its only frame is its
    // registration, so a call Central sends anyway closes it.
    welcome_before_registration(&mut socket).await;
    let (_, _, run_id) = registration_request(&mut socket).await;
    assert!(lane.watch_registered().borrow().is_none());

    let corr = correlation(20);
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr, machine().as_str(), &run_id).into(),
        ))
        .await
        .unwrap();

    let terminal = socket.next().await;
    assert!(
        matches!(terminal, Some(Ok(Message::Close(_))) | Some(Err(_)) | None),
        "call before registration must close without replying: {terminal:?}"
    );
    assert!(mac_calls.try_next_call().is_none());
    fixture.stop().await;
}

async fn observed_reads(socket: &mut WebSocketStream<TcpStream>) {
    // Wait until the driver's socket loop has processed all earlier text frames.
    socket
        .send(Message::Ping(b"read-barrier".as_slice().into()))
        .await
        .unwrap();
    assert!(
        matches!(socket.next().await, Some(Ok(Message::Pong(bytes))) if bytes.as_ref() == b"read-barrier")
    );
}

#[tokio::test]
async fn slow_handler_does_not_stop_heartbeats_or_token_renewal() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let registered = wait_registered(&lane).await;

    let corr = correlation(30);
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr, machine().as_str(), registered.router_run()).into(),
        ))
        .await
        .unwrap();
    let incoming = mac_calls.next_call().await.unwrap();
    let MacCall::DeliverEnding(envelope) = *incoming.request else {
        panic!("expected DeliverEnding");
    };

    // Hold the handler across TWO heartbeats (t=20s, t=40s) and token renewal (t=60s),
    // then past the original 120s expiry (t=140s).
    for _ in 0..2 {
        fixture.clock.advance(Duration::from_secs(20)).unwrap();
        assert_eq!(
            decode_text(&text(&mut socket).await, FrameDirection::ToCentral).unwrap(),
            LinkFrame::Ping
        );
        socket
            .send(Message::Text(
                encode_text(&LinkFrame::Pong, FrameDirection::ToRouter)
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        observed_reads(&mut socket).await;
    }

    // t = 60s triggers both ping and scheduled token renewal
    fixture.clock.advance(Duration::from_secs(20)).unwrap();
    let mut renewal_corr = None;
    let mut saw_ping = false;
    while !saw_ping || renewal_corr.is_none() {
        match decode_text(&text(&mut socket).await, FrameDirection::ToCentral).unwrap() {
            LinkFrame::Ping => {
                saw_ping = true;
                socket
                    .send(Message::Text(
                        encode_text(&LinkFrame::Pong, FrameDirection::ToRouter)
                            .unwrap()
                            .into(),
                    ))
                    .await
                    .unwrap();
            }
            LinkFrame::Data(DataFrame::RenewMachineToken { correlation_id, .. }) => {
                renewal_corr = Some(correlation_id);
            }
            other => panic!("unexpected frame during slow handler renewal: {other:?}"),
        }
    }
    let central_time = fixture.clock.utc_now();
    let renewed = LinkFrame::Data(DataFrame::MachineTokenRenewal {
        correlation_id: renewal_corr.unwrap(),
        result: TokenRenewalResult::Renewed {
            central_time,
            effective_expires_at: central_time + Duration::from_secs(300),
        },
    });
    socket
        .send(Message::Text(
            encode_text(&renewed, FrameDirection::ToRouter)
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
    observed_reads(&mut socket).await;

    // Advance past the original 120s expiry (t=80, 100, 120, 140)
    for _ in 0..4 {
        fixture.clock.advance(Duration::from_secs(20)).unwrap();
        assert_eq!(
            decode_text(&text(&mut socket).await, FrameDirection::ToCentral).unwrap(),
            LinkFrame::Ping
        );
        socket
            .send(Message::Text(
                encode_text(&LinkFrame::Pong, FrameDirection::ToRouter)
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        observed_reads(&mut socket).await;
    }

    // Handler still answers on the exact same connection!
    assert!(incoming.answer.is_connection_open());
    assert_eq!(lane.watch_registered().borrow().as_ref(), Some(&registered));
    let reply = MacCallReply::deliver_ending(envelope.target, DeliverEndingReply::Received {});
    incoming.answer.answer(reply.clone()).unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut socket).await,
        (corr, TypedCallResult::Answered { reply })
    );
    fixture.stop().await;
}
