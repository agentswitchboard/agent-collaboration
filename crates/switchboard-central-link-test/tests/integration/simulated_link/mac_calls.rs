use std::time::Duration;

use central_link_client::{
    CorrelatedStatusReply, LinkLaneDisposition, MacCallAnswerError, ReadyLinkLane,
    RequestStatusCommand,
};
use central_link_protocol::{
    CorrelationId, DataFrame, HandledMacCalls, LinkFrame, MacCall, MacCallKind, MacCallReply,
    MacWorkRpc, RequestScope, RequestStatusAnswer, RequestStatusQuery, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalServiceTarget, DeliverEndingReply, DeliverEndingRpc,
        RaiseApprovalRpc,
    },
};
use central_storage::{SqlValue, Statement};
use collaboration_central_tokio::test_support::{CallFailure, FixtureApprovalDecision};
use router_clock::RuntimeClock;
use serde_json::json;
use switchboard_central_link::central_call_lane::{CallSettlement, CentralCallSubmission};
use workspace_ids::{ApprovalRequestId, MachineId, RouterRunId, SessionRef};
use workspace_model::Caller;

use super::{
    MACHINE_LINK_FIXTURE_MACHINE, SimulatedLink, run_link_case, run_link_case_with_handled_calls,
};

const DIGEST: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn handled_endings() -> HandledMacCalls {
    HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap()
}

fn holder_target(link: &SimulatedLink, run: &RouterRunId) -> ApprovalHolderTarget {
    ApprovalHolderTarget {
        organization_id: link.central.organization_id.clone(),
        machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
        enrollment_id: link.central.enrollment_id.clone(),
        router_run: run.clone(),
    }
}

fn ending_envelope_value(target: &ApprovalHolderTarget, request_id: &str) -> serde_json::Value {
    json!({
        "target": target,
        "body": {
            "requestId": request_id,
            "contentsDigest": DIGEST,
            "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
        }
    })
}

async fn wait_registered_run(link: &SimulatedLink) -> RouterRunId {
    link.lane
        .watch_registered()
        .wait_for(|registered| {
            registered.as_ref().is_some_and(|registered| {
                registered.admitted().connection == link.admission.connection
            })
        })
        .await
        .unwrap()
        .as_ref()
        .unwrap()
        .router_run()
        .clone()
}

/// The registered run, once Central has read the socket's capabilities. The Mac announces
/// them after its registration reply, and Central refuses a call kind a socket has not
/// announced; Central reads one socket's frames in order, so its answer to a request
/// written after the announcement shows that it has read the capabilities.
async fn wait_announced_run(link: &SimulatedLink, corr_hex: &str) -> RouterRunId {
    let run = wait_registered_run(link).await;
    ordinary_status_exchange(link, corr_hex).await;
    run
}

async fn ordinary_status_exchange(link: &SimulatedLink, corr_hex: &str) {
    let correlation_id: CorrelationId = corr_hex.parse().unwrap();
    let address = SessionRef {
        machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
        session_id: "fixture-mac-calls".parse().unwrap(),
    };
    let proof =
        crate::registered_session_fixture::registered_fixture_session(&link.central, &address)
            .await;
    let outcome = link
        .lane
        .request_status(RequestStatusCommand {
            session_proof: Some(proof),
            connection: link.admission.connection.clone(),
            send_before: link.clock.monotonic_now().after(Duration::from_secs(5)),
            correlation_id: correlation_id.clone(),
            caller: Caller::Session(address),
            query: RequestStatusQuery {
                request_id: "01890f2e-7b4c-7cc0-98c4-0000000000f2".parse().unwrap(),
                scope: RequestScope::Organization,
            },
        })
        .await;
    assert!(
        matches!(
            &outcome,
            LinkLaneDisposition::Answered {
                reply: CorrelatedStatusReply { correlation_id: actual, result }, ..
            } if actual == &correlation_id && **result == RequestStatusAnswer::NotFound
        ),
        "real Central must answer the ordinary request on the replacement socket: {outcome:?}"
    );
}

#[test]
fn real_central_delivers_ending_and_mac_answers_on_registered_link() {
    run_link_case_with_handled_calls(handled_endings(), |link| async move {
        let run = wait_announced_run(&link, "01890f2e-7b4c-7cc0-98c4-0000000000b1").await;
        let machine: MachineId = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
        let target = holder_target(&link, &run);
        let request = serde_json::from_value(ending_envelope_value(
            &target,
            "01890f2e-7b4c-7cc0-98c4-0000000000c1",
        ))
        .unwrap();

        let mac_calls = link.lane.mac_calls();
        let central_call = tokio::spawn({
            let host = link.central.host.clone();
            let org = link.central.organization_id.clone();
            async move {
                host.fixture_call_machine::<DeliverEndingRpc>(&org, &machine, request)
                    .await
            }
        });

        let incoming = mac_calls.next_call().await.unwrap();
        assert_eq!(incoming.connection.router_run(), &run);
        let MacCall::DeliverEnding(envelope) = *incoming.request else {
            panic!("expected DeliverEnding from real Central");
        };
        assert_eq!(envelope.target, target);
        incoming
            .answer
            .answer(MacCallReply::deliver_ending(
                envelope.target,
                DeliverEndingReply::Received {},
            ))
            .unwrap();

        let outcome = central_call.await.unwrap();
        assert!(
            matches!(
                outcome,
                Ok(TypedCallResult::Answered { ref reply })
                    if reply.target == target && reply.body == DeliverEndingReply::Received {}
            ),
            "real Central must observe the typed DeliverEndingReply: {outcome:?}"
        );
        link.close().await;
    });
}

#[test]
fn approval_lease_countdown_acknowledges_and_expires_on_its_registered_run() {
    use central_link_protocol::{
        CentralCall,
        approval_rpc::{
            ActivateApprovalLeaseReply, ActivateApprovalLeaseRpc, ClearApprovalLeaseReply,
            ClearApprovalLeaseRpc,
        },
    };
    let kinds = HandledMacCalls::try_from(vec![
        MacCallKind::DeliverEnding,
        MacCallKind::ActivateApprovalLease,
        MacCallKind::ClearApprovalLease,
    ])
    .unwrap();
    run_link_case_with_handled_calls(kinds, |link| async move {
        let run = wait_announced_run(&link, "01890f2e-7b4c-7cc0-98c4-0000000000b4").await;
        let target = holder_target(&link, &run);
        let registered = link.lane.central_calls().registered_work_link().unwrap();
        assert_eq!(registered.enrollment().machine_id, target.machine_id);
        assert_eq!(
            registered.enrollment().organization_id,
            target.organization_id
        );
        assert_eq!(registered.enrollment().enrollment_id, target.enrollment_id);
        let bridge = switchboard_message_system::ApprovalLinkBridge::new(link.clock.clone());
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let driver = bridge.run_generation_for_test(
            link.lane.watch_registered(),
            link.lane.central_calls(),
            link.lane.mac_calls(),
            stopped,
        );
        let journey = async {
            let kept = "019f0000-0000-7000-8000-00000000a010";
            let cleared = "019f0000-0000-7000-8000-00000000a011";
            for id in [kept, cleared] {
                let start = link.network.frames().len();
                let request=serde_json::from_value(json!({"target":target,"body":{
                    "approvalGrantLeaseId":id,"routerRun":run,"remainingMs":1000,"hardExpiresAt":"2030-03-17T17:46:41Z"
                }})).unwrap();
                let reply = link
                    .central
                    .host
                    .fixture_call_machine::<ActivateApprovalLeaseRpc>(
                        &target.organization_id,
                        &target.machine_id,
                        request,
                    )
                    .await
                    .unwrap();
                assert!(
                    matches!(reply,TypedCallResult::Answered{reply} if reply.body==ActivateApprovalLeaseReply::Accepted{})
                );
                link.network.seen_matching(start,|entry|matches!(&entry.frame,
                    LinkFrame::Data(DataFrame::CallCentral{request,..}) if matches!(request.as_ref(),
                        CentralCall::ActivateApprovalLeaseAck(envelope) if envelope.body.approval_grant_lease_id.as_str()==id && envelope.body.router_run==run)),0).await;
            }
            let clear = serde_json::from_value(
                json!({"target":target,"body":{"approvalGrantLeaseId":cleared,"routerRun":run}}),
            )
            .unwrap();
            let reply = link
                .central
                .host
                .fixture_call_machine::<ClearApprovalLeaseRpc>(
                    &target.organization_id,
                    &target.machine_id,
                    clear,
                )
                .await
                .unwrap();
            assert!(
                matches!(reply,TypedCallResult::Answered{reply} if reply.body==ClearApprovalLeaseReply::Cleared{})
            );
            link.clock.advance(Duration::from_secs(1)).unwrap();
            link.network.seen_matching(0,|entry|matches!(&entry.frame,
                LinkFrame::Data(DataFrame::CallCentral{request,..}) if matches!(request.as_ref(),
                    CentralCall::ExpireApprovalLease(envelope) if envelope.body.approval_grant_lease_id.as_str()==kept && envelope.body.router_run==run)),0).await;
            ordinary_status_exchange(&link, "01890f2e-7b4c-7cc0-98c4-0000000000b5").await;
            assert_eq!(link.network.frames().iter().filter(|entry|matches!(&entry.frame,
                LinkFrame::Data(DataFrame::CallCentral{request,..}) if matches!(request.as_ref(),CentralCall::ExpireApprovalLease(_)))).count(),1);
            stop.send_replace(true);
        };
        tokio::join!(driver, journey);
        link.close().await;
    });
}

#[test]
fn cut_after_handler_acted_reports_answer_lost_and_writes_no_late_reply_on_replacement() {
    run_link_case_with_handled_calls(handled_endings(), |mut link| async move {
        let first_run = wait_announced_run(&link, "01890f2e-7b4c-7cc0-98c4-0000000000b2").await;
        let machine: MachineId = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
        let target = holder_target(&link, &first_run);
        let request = serde_json::from_value(ending_envelope_value(
            &target,
            "01890f2e-7b4c-7cc0-98c4-0000000000c2",
        ))
        .unwrap();

        let mac_calls = link.lane.mac_calls();
        let central_call = tokio::spawn({
            let host = link.central.host.clone();
            let org = link.central.organization_id.clone();
            async move {
                host.fixture_call_machine::<DeliverEndingRpc>(&org, &machine, request)
                    .await
            }
        });

        // Handler receives the call, records its effect, and holds the answer across the cut
        let mut incoming = mac_calls.next_call().await.unwrap();
        let MacCall::DeliverEnding(envelope) = *incoming.request else {
            panic!("expected DeliverEnding from real Central");
        };
        let original_call_port = link
            .network
            .frames()
            .iter()
            .find(|entry| matches!(entry.frame, LinkFrame::Data(DataFrame::CallMac { .. })))
            .expect("the CallMac frame must have crossed simulated TCP")
            .connection_port;

        // Cut the connection before Central's 5-second timeout
        link.reset_socket().await;
        let outcome = central_call.await.unwrap();
        assert!(
            matches!(outcome, Err(CallFailure::AnswerLost)),
            "Central must record AnswerLost when cut after frame write: {outcome:?}"
        );

        // Late answer from the handler is refused locally and cannot cross to any later connection
        incoming.answer.closed().await;
        assert!(!incoming.answer.is_connection_open());
        assert_eq!(
            incoming.answer.answer(MacCallReply::deliver_ending(
                envelope.target,
                DeliverEndingReply::Received {},
            )),
            Err(MacCallAnswerError::ConnectionClosed)
        );

        // Replacement socket registers the same run, handles an ordinary exchange, and carries zero MacCallReply
        link.reconnect().await;
        let second_run = wait_registered_run(&link).await;
        assert_eq!(second_run, first_run);
        ordinary_status_exchange(&link, "01890f2e-7b4c-7cc0-98c4-0000000000c3").await;

        let leaked_replies: Vec<_> = link
            .network
            .frames()
            .into_iter()
            .filter(|entry| {
                entry.connection_port != original_call_port
                    && matches!(entry.frame, LinkFrame::Data(DataFrame::MacCallReply { .. }))
            })
            .collect();
        assert!(
            leaked_replies.is_empty(),
            "no late MacCallReply may appear on the replacement connection: {leaked_replies:?}"
        );
        link.close().await;
    });
}

#[test]
fn unannounced_ending_is_refused_by_real_central_without_sending_a_frame() {
    run_link_case(|link| async move {
        let run = wait_registered_run(&link).await;
        let machine: MachineId = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
        let target = holder_target(&link, &run);
        let request = serde_json::from_value(ending_envelope_value(
            &target,
            "01890f2e-7b4c-7cc0-98c4-0000000000c4",
        ))
        .unwrap();

        let outcome = link
            .central
            .host
            .fixture_call_machine::<DeliverEndingRpc>(
                &link.central.organization_id,
                &machine,
                request,
            )
            .await;
        assert!(
            matches!(outcome, Err(CallFailure::NeverReached)),
            "Central must refuse to send an unannounced call kind: {outcome:?}"
        );
        let sent_calls: Vec<_> = link
            .network
            .frames()
            .into_iter()
            .filter(|entry| matches!(entry.frame, LinkFrame::Data(DataFrame::CallMac { .. })))
            .collect();
        assert!(
            sent_calls.is_empty(),
            "no CallMac frame may be sent for an unannounced kind: {sent_calls:?}"
        );
        link.close().await;
    });
}

async fn read_approval_states(link: &SimulatedLink, request_id: &str) -> Vec<SqlValue> {
    let owner = link
        .central
        .host
        .central(&link.central.organization_id)
        .await
        .unwrap();
    let outcome = owner
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT record_state,delivery_state FROM approval_lifecycle_requests WHERE request_id=?",
            args: vec![SqlValue::Text(request_id.to_owned())],
        })
        .await
        .unwrap();
    assert_eq!(outcome.rows.len(), 1, "expected one durable approval row");
    outcome.rows.into_iter().next().unwrap()
}

fn call_mac_correlations_for_port(link: &SimulatedLink, port: u16) -> Vec<CorrelationId> {
    link.network
        .frames()
        .into_iter()
        .filter_map(|entry| {
            (entry.connection_port == port)
                .then_some(entry.frame)
                .and_then(|frame| {
                    if let LinkFrame::Data(DataFrame::CallMac { correlation_id, .. }) = frame {
                        Some(correlation_id)
                    } else {
                        None
                    }
                })
        })
        .collect()
}

#[test]
fn owed_ending_reoffered_after_cut_and_settled_once() {
    run_link_case_with_handled_calls(handled_endings(), |mut link| async move {
        let first_run = wait_registered_run(&link).await;
        let request_id_str = "01890f2e-7b4c-7cc0-98c4-0000000000d1";
        let request_id: ApprovalRequestId = request_id_str.parse().unwrap();

        // 1. Seed a real waiting provider approval a bound session raised on this registered
        //    Router run (`initiative/D120`).
        let provider = crate::registered_session_fixture::registered_fixture_session(
            &link.central,
            &SessionRef {
                machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
                session_id: "fixture-approval-provider".parse().unwrap(),
            },
        )
        .await
        .central_session_id;
        let raise = serde_json::from_value(json!({
            "kind": "providerApproval",
            "requestId": request_id_str,
            "holder": {"routerRun": first_run.as_str(), "sessionId": provider},
            "offer": {
                "title": "Approve the fixture request",
                "description": null,
                "subject": null,
                "options": [{"id": 1, "label": "Allow", "effect": "allow",
                    "lasts": {"kind": "thisRequest"}}]
            }
        }))
        .unwrap();
        let work = RaiseApprovalRpc::work_request(
            ApprovalServiceTarget {
                organization_id: link.central.organization_id.clone(),
            },
            raise,
        );
        let CentralCallSubmission::Accepted(submitted) = link.lane.central_calls().submit(
            work,
            link.clock.monotonic_now().after(Duration::from_secs(5)),
        ) else {
            panic!("RaiseApprovalRpc must be accepted on registered link");
        };
        assert!(matches!(
            submitted.resolve().await,
            CallSettlement::Answered(_)
        ));
        assert_eq!(
            read_approval_states(&link, request_id_str).await,
            vec![SqlValue::Text("waiting".to_owned()), SqlValue::Null]
        );

        // 2. Central decides the approval -> real Central commits the owed ending and offers it on socket 1.
        let mac_calls = link.lane.mac_calls();
        link.central
            .host
            .fixture_decide_approval(
                &link.central.organization_id,
                FixtureApprovalDecision {
                    request_id: request_id.clone(),
                    operation_id: "01890f2e-7b4c-7cc0-98c4-0000000000d2".parse().unwrap(),
                    person_id: "01890f2e-7b4c-7cc0-98c4-0000000000d3".parse().unwrap(),
                },
            )
            .await
            .unwrap();

        // This test proves the transport and Central side: the same request_id is re-offered under
        // a fresh correlation_id on the replacement socket, Central keeps the ending owed across the
        // cut, and settles it to received_by_holder once the handler answers. The counter below is
        // test-side bookkeeping of the offers this handler saw, not a deduplication witness; the
        // real Mac handler's deduplication is proof owed by its consumer deliverables,
        // wakes/DEL-02 and approvals/DEL-08.
        let mut handler_entries = 0usize;

        // First offer arrives on socket 1; the handler holds its answer across the cut.
        let mut first_offer = mac_calls.next_call().await.unwrap();
        let MacCall::DeliverEnding(first_env) = *first_offer.request else {
            panic!("expected owed DeliverEnding from real Central");
        };
        handler_entries += 1;
        let first_req_id = serde_json::to_value(&first_env.body).unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(first_req_id, request_id_str);

        let first_call = link
            .network
            .frames()
            .into_iter()
            .find(|entry| matches!(entry.frame, LinkFrame::Data(DataFrame::CallMac { .. })))
            .expect("first CallMac frame must have crossed simulated TCP");
        let first_port = first_call.connection_port;
        let first_correlations = call_mac_correlations_for_port(&link, first_port);
        assert_eq!(first_correlations.len(), 1);

        // 3. Cut socket 1 before the handler answers -> debt stays owed in Central's durable store.
        link.reset_socket().await;
        first_offer.answer.closed().await;
        assert_eq!(
            first_offer.answer.answer(MacCallReply::deliver_ending(
                first_env.target,
                DeliverEndingReply::Received {},
            )),
            Err(MacCallAnswerError::ConnectionClosed)
        );
        assert_eq!(
            read_approval_states(&link, request_id_str).await,
            vec![
                SqlValue::Text("ended".to_owned()),
                SqlValue::Text("owed".to_owned()),
            ]
        );

        // 4. Reconnect and register the same run -> real Central re-offers the same owed ending under a fresh correlation.
        link.reconnect().await;
        let second_run = wait_registered_run(&link).await;
        assert_eq!(second_run, first_run);

        let second_offer = mac_calls.next_call().await.unwrap();
        let MacCall::DeliverEnding(second_env) = *second_offer.request else {
            panic!("expected recovered DeliverEnding on replacement socket");
        };
        handler_entries += 1;
        let second_req_id = serde_json::to_value(&second_env.body).unwrap()["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        // Both offers name the same owed request.
        assert_eq!(second_req_id, request_id_str);

        // Arm Central's deterministic settlement pause point before sending the reply.
        let owner = link
            .central
            .host
            .central(&link.central.organization_id)
            .await
            .unwrap();
        let mut answer_applied = owner
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::ApprovalEndingAnswerApplied);

        // Handler answers idempotently on the replacement connection.
        second_offer
            .answer
            .answer(MacCallReply::deliver_ending(
                second_env.target,
                DeliverEndingReply::Received {},
            ))
            .unwrap();

        // Wait deterministically until Central has applied and committed the holder's answer.
        answer_applied.until_held().await;
        answer_applied.release();
        ordinary_status_exchange(&link, "01890f2e-7b4c-7cc0-98c4-0000000000d9").await;

        let second_correlations: Vec<_> = link
            .network
            .frames()
            .into_iter()
            .filter_map(|entry| {
                (entry.connection_port != first_port)
                    .then_some(entry.frame)
                    .and_then(|frame| {
                        if let LinkFrame::Data(DataFrame::CallMac { correlation_id, .. }) = frame {
                            Some(correlation_id)
                        } else {
                            None
                        }
                    })
            })
            .collect();
        assert_eq!(second_correlations.len(), 1);
        assert_ne!(
            first_correlations.first(),
            second_correlations.first(),
            "recovered ending on replacement socket must carry a fresh correlation ID"
        );
        assert_eq!(handler_entries, 2);
        assert_eq!(
            read_approval_states(&link, request_id_str).await,
            vec![
                SqlValue::Text("ended".to_owned()),
                SqlValue::Text("received_by_holder".to_owned()),
            ]
        );
        link.close().await;
    });
}
