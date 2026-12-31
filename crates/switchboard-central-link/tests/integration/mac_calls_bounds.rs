use std::time::Duration;

use central_link_client::{LinkLaneEvent, MacCallAnswerError, ReadyLinkLane};
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, DeliverEndingReply},
};
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{
    ENROLLMENT_ID, ORG_ID, correlation, deliver_ending_wire, expect_mac_call_reply,
    handled_endings, ordinary_exchange, unknown_call_wire, wait_next_registered, wait_registered,
};
use crate::{Fixture, machine, welcome_expecting_capabilities};

#[tokio::test]
async fn sixty_fifth_open_call_closes_connection_and_discards_untaken_calls() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let first = wait_registered(&lane).await;

    for index in 0..64 {
        let corr = correlation(100 + index);
        socket
            .send(Message::Text(
                deliver_ending_wire(&corr, machine().as_str(), first.router_run()).into(),
            ))
            .await
            .unwrap();
    }
    // 65th open call closes the connection
    let overflow = correlation(164);
    socket
        .send(Message::Text(
            deliver_ending_wire(&overflow, machine().as_str(), first.router_run()).into(),
        ))
        .await
        .unwrap();
    let terminal = socket.next().await;
    assert!(matches!(
        terminal,
        Some(Ok(Message::Close(_))) | Some(Err(_)) | None
    ));
    // Reconnect and verify untaken calls from first connection were discarded
    fixture.clock.advance(Duration::from_secs(1)).unwrap();
    let mut replacement = fixture.accept().await;
    welcome_expecting_capabilities(&mut replacement, handled_endings()).await;
    let second = wait_next_registered(&lane, &first).await;
    assert_eq!(first.router_run(), second.router_run());
    assert!(mac_calls.try_next_call().is_none());

    let fresh_corr = correlation(200);
    replacement
        .send(Message::Text(
            deliver_ending_wire(&fresh_corr, machine().as_str(), second.router_run()).into(),
        ))
        .await
        .unwrap();
    let incoming = mac_calls.next_call().await.unwrap();
    assert_eq!(incoming.connection, second);
    let MacCall::DeliverEnding(envelope) = *incoming.request else {
        panic!("expected DeliverEnding");
    };
    let reply = MacCallReply::deliver_ending(envelope.target, DeliverEndingReply::Received {});
    incoming.answer.answer(reply.clone()).unwrap();
    assert_eq!(
        expect_mac_call_reply(&mut replacement).await,
        (fresh_corr, TypedCallResult::Answered { reply })
    );
    fixture.stop().await;
}

#[tokio::test]
async fn late_answer_after_cut_never_writes_on_replacement_and_mismatch_closes() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mac_calls = lane.mac_calls();
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let first = wait_registered(&lane).await;

    let corr1 = correlation(301);
    let corr2 = correlation(302);
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr1, machine().as_str(), first.router_run()).into(),
        ))
        .await
        .unwrap();
    socket
        .send(Message::Text(
            deliver_ending_wire(&corr2, machine().as_str(), first.router_run()).into(),
        ))
        .await
        .unwrap();
    let mut held = mac_calls.next_call().await.unwrap();
    let MacCall::DeliverEnding(held_env) = *held.request else {
        panic!("expected DeliverEnding");
    };

    // Cut connection 1 while call 1 is held and call 2 is untaken
    socket.send(Message::Close(None)).await.unwrap();
    held.answer.closed().await;
    assert!(!held.answer.is_connection_open());
    assert_eq!(
        held.answer.answer(MacCallReply::deliver_ending(
            held_env.target,
            DeliverEndingReply::Received {},
        )),
        Err(MacCallAnswerError::ConnectionClosed)
    );

    // Reconnect on connection 2: untaken call 2 is gone, no old reply written
    fixture.clock.advance(Duration::from_secs(1)).unwrap();
    let mut second_socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut second_socket, handled_endings()).await;
    let second = wait_next_registered(&lane, &first).await;
    assert!(mac_calls.try_next_call().is_none());
    ordinary_exchange(&lane, &mut second_socket, &second).await;

    // Reply mismatch counts as dropped and closes connection 2 without writing a reply
    let corr3 = correlation(303);
    second_socket
        .send(Message::Text(
            deliver_ending_wire(&corr3, machine().as_str(), second.router_run()).into(),
        ))
        .await
        .unwrap();
    let call3 = mac_calls.next_call().await.unwrap();
    let wrong_target: ApprovalHolderTarget = serde_json::from_value(json!({
        "organizationId": ORG_ID,
        "machineId": machine().as_str(),
        "enrollmentId": ENROLLMENT_ID,
        "routerRun": "01890f2e-7b4c-7cc0-98c4-0000000000dd"
    }))
    .unwrap();
    assert_eq!(
        call3.answer.answer(MacCallReply::deliver_ending(
            wrong_target,
            DeliverEndingReply::Received {},
        )),
        Err(MacCallAnswerError::ReplyMismatch)
    );
    let terminal = second_socket.next().await;
    assert!(matches!(
        terminal,
        Some(Ok(Message::Close(_))) | Some(Err(_)) | None
    ));
    let mut events = lane.next_event();
    while let Some(event) = events.await {
        if matches!(event, LinkLaneEvent::ConnectionNotAdmitted { connection } if connection == second.admitted().connection)
        {
            break;
        }
        events = lane.next_event();
    }
    assert!(matches!(
        second_socket.next().now_or_never(),
        None | Some(None)
    ));
    fixture.stop().await;
}

#[tokio::test]
async fn one_registered_socket_serves_over_five_thousand_calls_in_each_direction() {
    let fixture = Fixture::with_handled_calls(handled_endings(), None).await;
    let lane = fixture.inbox_events.lane.clone();
    let mut socket = fixture.accept().await;
    welcome_expecting_capabilities(&mut socket, handled_endings()).await;
    let registered = wait_registered(&lane).await;

    // 4,096 distinct unknown calls are each refused once without closing
    for index in 0..4096u32 {
        let corr = correlation(10_000 + index);
        let wire: Value = json!({
            "kind": "callMac",
            "correlationId": corr,
            "request": {
                "call": "fixtureFutureCall",
                "envelope": { "target": machine().as_str(), "body": {"sequence": index} }
            }
        });
        socket
            .send(Message::Text(wire.to_string().into()))
            .await
            .unwrap();
        let (reply_corr, result) = expect_mac_call_reply(&mut socket).await;
        assert_eq!(reply_corr, corr);
        assert_eq!(
            result,
            TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall,
            }
        );
    }

    // Duplicate of the first seen correlation is ignored even at 4,096
    socket
        .send(Message::Text(
            unknown_call_wire(&correlation(10_000)).into(),
        ))
        .await
        .unwrap();

    for index in 4096..5001 {
        let id = correlation(10_000 + index);
        socket
            .send(Message::Text(unknown_call_wire(&id).into()))
            .await
            .unwrap();
        let (actual, result) = expect_mac_call_reply(&mut socket).await;
        assert_eq!(actual, id);
        assert_eq!(
            result,
            TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall
            }
        );
    }

    use crate::admitted_commands::{send_answer, status_command};
    use central_link_protocol::{
        DataFrame, FrameDirection, LinkFrame, RequestStatusAnswer, decode_text,
    };
    for index in 0..5001 {
        let id = correlation(20_000 + index);
        let mut command = status_command(registered.admitted(), 1);
        command.correlation_id = id.clone();
        let mut result = lane.request_status(command);
        let wire = tokio::select! {
            wire=crate::text(&mut socket)=>wire,
            early=&mut result=>panic!("status call {index} settled before writing: {early:?}"),
        };
        assert!(
            matches!(decode_text(&wire,FrameDirection::ToCentral).unwrap(),LinkFrame::Data(DataFrame::RequestStatus {correlation_id,..}) if correlation_id==id)
        );
        send_answer(
            &mut socket,
            DataFrame::RequestStatusReply {
                correlation_id: id.clone(),
                result: Box::new(RequestStatusAnswer::NotFound),
            },
        )
        .await;
        assert!(
            matches!(result.await,central_link_client::LinkLaneDisposition::Answered{reply,..} if reply.correlation_id==id)
        );
    }
    assert_eq!(lane.watch_registered().borrow().as_ref(), Some(&registered));
    fixture.stop().await;
}
