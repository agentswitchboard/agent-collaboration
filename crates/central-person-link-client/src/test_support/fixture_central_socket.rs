//! Separate Central-side TLS endpoint for observing the client's direct upgrade.
use super::{
    ObservedAllowanceCall, ObservedApprovalCall, ObservedRead, ObservedWorkspaceCreate, TestSignIn,
    approval_reply_with_fault, closes_after_allowance_reply, header, scripted_approval_reply,
};
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use central_link_protocol::{
    CentralCall, DataFrame, FrameDirection, LinkFrame, PersonLinkCloseCode, TypedCallResult,
    decode_text, encode_text,
};
use futures_util::SinkExt;
use reqwest_websocket::{Message as CentralMessage, RequestBuilderExt, WebSocket as CentralSocket};
use std::sync::Arc;

pub(super) async fn upgrade_cli_socket(
    State(signin): State<Arc<TestSignIn>>,
    Path(organization): Path<String>,
    headers: HeaderMap,
    downstream: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if ["origin", "authorization", "dpop"]
        .iter()
        .any(|name| headers.contains_key(*name))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let bearer = header(&headers, "sec-websocket-protocol")
        .and_then(|value| value.strip_prefix("switchboard.v1, bearer."))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if organization != signin.person.organization
        || !signin
            .evidence
            .lock()
            .unwrap()
            .minted_bearers
            .remove(bearer)
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if let Some(status) = signin.next_upgrade_refusal.lock().unwrap().take() {
        signin
            .evidence
            .lock()
            .unwrap()
            .refused_upgrades
            .push(status.as_u16());
        return Err(status);
    }
    let central = signin
        .central
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let upstream = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!(
            "{}/v1/organizations/{organization}/ws/cli",
            central.upstream_origin,
        ))
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let status = upstream.status();
    if status != StatusCode::SWITCHING_PROTOCOLS {
        signin
            .evidence
            .lock()
            .unwrap()
            .refused_upgrades
            .push(status.as_u16());
        return Err(status);
    }
    let upstream = upstream
        .into_websocket()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;
    let socket = {
        let mut evidence = signin.evidence.lock().unwrap();
        evidence.upgrades += 1;
        evidence.upgrades
    };
    let running = signin.sockets.token();
    Ok(downstream
        .protocols(["switchboard.v1"])
        .on_upgrade(move |remote| async move {
            let _running = running;
            relay(remote, upstream, &signin, socket).await;
        })
        .into_response())
}

async fn relay(
    mut downstream: WebSocket,
    mut central: CentralSocket,
    signin: &TestSignIn,
    socket: usize,
) {
    use futures_util::StreamExt;

    loop {
        tokio::select! {
            incoming = downstream.recv() => {
                let Some(Ok(Message::Text(text))) = incoming else { return };
                let decoded = decode_text(&text, FrameDirection::ToCentral);
                // A daemon's ticket authority subscription passes the edge unchanged
                // (sessions/DEL-23).
                if let Ok(LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe))) = &decoded {
                    signin.evidence.lock().unwrap().ticket_subscriptions.push(subscribe.sync_id.clone());
                    if central.send(CentralMessage::Text(text.to_string())).await.is_err() { return }
                    continue;
                }
                let Ok(LinkFrame::Data(DataFrame::CallCentral { correlation_id, request })) = decoded
                else { return };
                if let CentralCall::ListOrganizationWorkspaces(request) = *request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                    signin.evidence.lock().unwrap().reads.push(ObservedRead {
                        socket, correlation: correlation_id, request: request.body,
                    });
                } else if let CentralCall::CreateOrganizationWorkspace(request) = *request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                    signin.evidence.lock().unwrap().workspace_creates.push(
                        ObservedWorkspaceCreate {
                            socket,
                            correlation: correlation_id,
                            request: request.body,
                        },
                    );
                } else if signin.approval_bearer.is_some()
                    && matches!(*request, CentralCall::ListPersonApprovals(_) | CentralCall::ReadPersonApproval(_) | CentralCall::DecidePersonApproval(_))
                {
                    let scripted = scripted_approval_reply(&signin.approval_fault, &request);
                    signin.evidence.lock().unwrap().approval_calls.push(ObservedApprovalCall {
                        socket, correlation: correlation_id.clone(), request: *request,
                    });
                    if let Some(reply) = scripted {
                        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
                            correlation_id,
                            result: Box::new(TypedCallResult::Answered { reply }),
                        });
                        let text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
                        if downstream.send(Message::Text(text.into())).await.is_err() { return }
                        continue;
                    }
                } else if let CentralCall::EngineRepair(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::RevokeOrganizationMachineEnrollment(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::ListOrganizationMachines(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::SetMachineWorkspaceAllowance(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                    signin.evidence.lock().unwrap().allowance_calls.push(ObservedAllowanceCall {
                        socket,
                        correlation: correlation_id.clone(),
                        request: request.body.clone(),
                    });
                } else if let CentralCall::WorkspaceCollaboration(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::WorkspaceBot(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::WorkspaceMembership(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::RecordOwnerDecision(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::PersonDeleteWorkLogText(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::PersonListSchedules(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::PersonDisableSchedule(request)
                    | CentralCall::PersonEnableSchedule(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::PersonListRetiredWakes(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::PersonRetryWakeDelivery(request)
                    | CentralCall::PersonDiscardWakeDelivery(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::CreateSession(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else if let CentralCall::ListPersonSessions(request) = &*request {
                    assert_eq!(request.target.as_str(), signin.person.organization);
                } else {
                    return;
                }
                if central.send(CentralMessage::Text(text.to_string())).await.is_err() { return }
            }
            incoming = central.next() => {
                match incoming {
                    Some(Ok(CentralMessage::Text(text))) => {
                        if closes_after_allowance_reply(&signin.approval_fault, socket, &text) {
                            let code = PersonLinkCloseCode::Reconnect.code();
                            signin.evidence.lock().unwrap().closes.push(code);
                            let _ = downstream.send(Message::Close(Some(CloseFrame { code, reason: "".into() }))).await;
                            return;
                        }
                        let Some(text) = approval_reply_with_fault(&signin.approval_fault, socket, text) else {
                            signin.evidence.lock().unwrap().dropped_decisions += 1;
                            return;
                        };
                        if downstream.send(Message::Text(text.into())).await.is_err() { return }
                    }
                    Some(Ok(CentralMessage::Close { code, reason })) => {
                        let code = u16::from(code);
                        signin.evidence.lock().unwrap().closes.push(code);
                        let _ = downstream.send(Message::Close(Some(CloseFrame { code, reason: reason.into() }))).await;
                        return;
                    }
                    _ => return,
                }
            }
        }
    }
}
