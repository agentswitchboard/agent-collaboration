//! Native socket wiring for a person's `/ws/web` and `/ws/cli` routes.

use super::{
    LinkState, Runtime, link_gate,
    link_io::{IncomingText, LinkWrites, configure_upgrade, receive_text},
    ticket_feeds::{SocketTicketFeeds, send_all},
};
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
    },
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use central_link_protocol::{
    CentralCall, DataFrame, FrameDirection, LinkFrame, PersonLinkCloseCode, decode_text,
};
use collaboration_central_core::{
    PersonClientType, PersonLinkAdmission, PersonLinkReply, PersonSocketAttachment,
    PersonSocketRegistration,
    central_link_gate::{CentralLinkRoute, LINK_SUBPROTOCOL},
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub(super) async fn upgrade_web(
    state: State<Arc<LinkState>>,
    organization: Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let request = UpgradeRequest {
        method,
        uri,
        headers,
        upgrade,
    };
    upgrade_person(state, organization, PersonClientType::Web, request).await
}

pub(super) async fn upgrade_cli(
    state: State<Arc<LinkState>>,
    organization: Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let request = UpgradeRequest {
        method,
        uri,
        headers,
        upgrade,
    };
    upgrade_person(state, organization, PersonClientType::Cli, request).await
}

struct UpgradeRequest {
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
}

async fn upgrade_person(
    State(state): State<Arc<LinkState>>,
    Path(organization): Path<String>,
    client: PersonClientType,
    request: UpgradeRequest,
) -> Response {
    let route = match client {
        PersonClientType::Web => CentralLinkRoute::Web,
        PersonClientType::Cli | PersonClientType::TuiGateway => CentralLinkRoute::Cli,
    };
    let (organization, token) = match link_gate::gate_upgrade(
        route,
        &request.method,
        &request.uri,
        &request.headers,
        state.host.allowed_web_origin(),
        organization,
    ) {
        Ok(admission) => admission,
        Err(status) => return status.into_response(),
    };
    // A request the shared checks accept but axum cannot upgrade (no key or
    // version) is still not a WebSocket request.
    let Ok(upgrade) = request.upgrade else {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    };
    let task = state.tasks.token();
    if state.stop.is_cancelled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let verification = match state
        .host
        .verify_public_link_bearer(route, &token, &organization)
        .await
    {
        Ok(verification) => verification,
        Err(status) => return status.into_response(),
    };
    let Ok(runtime) = state.host.central(&organization).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let attachment = match runtime
        .admit_person_link_with_verifier(client, &token, verification.as_ref())
        .await
    {
        Ok(PersonLinkAdmission::Admitted(attachment)) => attachment,
        Ok(PersonLinkAdmission::Refused) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    // The 101 names only the constant subprotocol, never the bearer entry.
    configure_upgrade(upgrade)
        .protocols([LINK_SUBPROTOCOL])
        .on_upgrade(move |socket| async move {
            let _task = task;
            serve(socket, state, runtime, attachment).await;
        })
        .into_response()
}

async fn serve(
    mut socket: WebSocket,
    state: Arc<LinkState>,
    runtime: Arc<Runtime>,
    attachment: PersonSocketAttachment,
) {
    let reconnect_requested = CancellationToken::new();
    let request_reconnect = reconnect_requested.clone();
    let registered = runtime
        .register_person_socket(&attachment, || {
            state
                .host
                .person_sockets
                .register(attachment.clone(), move || request_reconnect.cancel())
        })
        .await;
    let closed_machine = OnceLock::new();
    let writes = LinkWrites {
        stop: &state.stop,
        replaced: &reconnect_requested,
        authority_close: &closed_machine,
        clock: state.host.link_clock(),
        tasks: &state.tasks,
        reader: central_link_protocol::EgressReader::Person,
        #[cfg(feature = "test-support")]
        pauses: runtime.runtime().pause_points(),
    };
    let registered = match registered {
        Ok(PersonSocketRegistration::Registered(registered)) => registered,
        Ok(PersonSocketRegistration::Stale) => return reconnect(&mut socket, &writes).await,
        Err(_) => {
            return writes
                .close(&mut socket, close_code::ERROR, "central unavailable")
                .await;
        }
    };
    let mut deferred_tasks: JoinSet<
        fleet_engine::Answer<Result<PersonLinkReply, central_storage::StoreFailure>>,
    > = JoinSet::new();
    let mut ticket_feeds = SocketTicketFeeds::new();
    let mut live_rx = state
        .host
        .live_change_wakes
        .sender(attachment.organization())
        .subscribe();
    let mut live_topics = central_link_protocol::LiveTopicSet::default();
    let mut seen_versions = *live_rx.borrow_and_update();
    loop {
        let incoming = tokio::select! {
            biased;
            () = state.stop.cancelled() => {
                deferred_tasks.shutdown().await;
                return;
            }
            () = reconnect_requested.cancelled() => {
                deferred_tasks.shutdown().await;
                return reconnect(&mut socket, &writes).await;
            }
            Ok(()) = live_rx.changed(), if !live_topics.is_empty() => {
                if registered.current(state.host.current_time().unix_millis()).is_none() {
                    deferred_tasks.shutdown().await;
                    return reconnect(&mut socket, &writes).await;
                }
                let topics = crate::live_change_wakes::unseen(live_topics, &mut seen_versions, *live_rx.borrow_and_update());
                if !topics.is_empty() && !writes.send(&mut socket, &LinkFrame::Data(DataFrame::CentralChanged { topics })).await {
                    deferred_tasks.shutdown().await;
                    return;
                }
                continue;
            }
            () = ticket_feeds.changed() => {
                let Some(frames) = ticket_feeds.advance(&runtime).await else {
                    deferred_tasks.shutdown().await;
                    return writes.close(&mut socket, close_code::ERROR, "central unavailable").await;
                };
                if !send_all(&mut socket, &writes, frames).await {
                    deferred_tasks.shutdown().await;
                    return;
                }
                continue;
            }
            Some(joined) = deferred_tasks.join_next(), if !deferred_tasks.is_empty() => {
                let outcome = match joined {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        deferred_tasks.shutdown().await;
                        return writes
                            .close(&mut socket, close_code::ERROR, "central unavailable")
                            .await;
                    }
                };
                if !send_person_reply(
                    &mut socket,
                    &writes,
                    &state,
                    &reconnect_requested,
                    &runtime,
                    outcome,
                )
                .await
                {
                    deferred_tasks.shutdown().await;
                    return;
                }
                continue;
            }
            incoming = socket.recv() => incoming,
        };
        let text = match receive_text(&mut socket, &writes, incoming).await {
            IncomingText::Text(text) => text,
            IncomingText::Control => continue,
            IncomingText::Ended => {
                deferred_tasks.shutdown().await;
                return;
            }
        };
        let current = registered.current(state.host.current_time().unix_millis());
        let Some(attachment) = current else {
            deferred_tasks.shutdown().await;
            return reconnect(&mut socket, &writes).await;
        };
        if text == "ping" {
            if !writes.send(&mut socket, &LinkFrame::Pong).await {
                deferred_tasks.shutdown().await;
                return;
            }
            continue;
        }
        match collaboration_central_core::dispatch_person_frame(&attachment, &text) {
            collaboration_central_core::PersonFrame::SubscribeChanges { topics } => {
                live_topics = collaboration_central_core::granted_live_topics(&attachment, topics);
                seen_versions = *live_rx.borrow_and_update();
                let reply = DataFrame::ChangesSubscribed {
                    topics: live_topics.topics(),
                };
                if !writes.send(&mut socket, &LinkFrame::Data(reply)).await {
                    deferred_tasks.shutdown().await;
                    return;
                }
                continue;
            }
            collaboration_central_core::PersonFrame::ProtocolViolation { reason } => {
                deferred_tasks.shutdown().await;
                return writes.close(&mut socket, close_code::POLICY, reason).await;
            }
            _ => {}
        }
        if is_deferred_person_call(&text) {
            let rt = runtime.clone();
            deferred_tasks.spawn(async move {
                let _scope = rt.live_change_scope();
                rt.handle_person_link_text(&attachment, &text).await
            });
            continue;
        }
        let _scope = runtime.live_change_scope();
        let outcome = runtime.handle_person_link_text(&attachment, &text).await;
        if let Ok(PersonLinkReply::OpenTicketAuthority { sync_id, scope }) = outcome.answer {
            let frames = ticket_feeds
                .open(
                    &state.host.ticket_feed_wakes,
                    &runtime,
                    attachment.organization(),
                    sync_id,
                    scope,
                )
                .await;
            if !send_all(&mut socket, &writes, frames).await {
                deferred_tasks.shutdown().await;
                return;
            }
            continue;
        }
        if !send_person_reply(
            &mut socket,
            &writes,
            &state,
            &reconnect_requested,
            &runtime,
            outcome,
        )
        .await
        {
            deferred_tasks.shutdown().await;
            return;
        }
    }
}

fn is_deferred_person_call(text: &str) -> bool {
    matches!(
        decode_text(text, FrameDirection::ToCentral),
        Ok(LinkFrame::Data(DataFrame::CallCentral { request, .. }))
            if matches!(request.as_ref(), CentralCall::CreateSession(_))
    )
}

async fn send_person_reply(
    socket: &mut WebSocket,
    writes: &LinkWrites<'_>,
    state: &LinkState,
    reconnect_requested: &CancellationToken,
    runtime: &Arc<Runtime>,
    outcome: fleet_engine::Answer<Result<PersonLinkReply, central_storage::StoreFailure>>,
) -> bool {
    match outcome.answer {
        Ok(PersonLinkReply::Frames(frames)) => {
            for frame in frames {
                if !writes.send(socket, &frame).await {
                    if reconnect_requested.is_cancelled() && !state.stop.is_cancelled() {
                        reconnect(socket, writes).await;
                    }
                    return false;
                }
            }
            state.host.after_write(runtime, outcome.after_reply);
            true
        }
        Ok(PersonLinkReply::Reconnect) => {
            reconnect(socket, writes).await;
            false
        }
        Ok(PersonLinkReply::ProtocolViolation { reason }) => {
            writes.close(socket, close_code::POLICY, reason).await;
            false
        }
        // Opened by the serve loop, which owns the socket's sessions.
        Ok(PersonLinkReply::OpenTicketAuthority { .. }) => true,
        Err(_) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            false
        }
    }
}

async fn reconnect(socket: &mut WebSocket, writes: &LinkWrites<'_>) {
    const CLOSE_BUDGET: Duration = Duration::from_millis(250);
    let frame = Message::Close(Some(CloseFrame {
        code: PersonLinkCloseCode::Reconnect.code(),
        reason: "reconnect".into(),
    }));
    let _ = router_clock::timeout(writes.clock, CLOSE_BUDGET, socket.send(frame)).await;
}
