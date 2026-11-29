//! Native socket wiring for a person's `/ws/web` and `/ws/cli` routes.

use super::{
    LinkState, Runtime, link_gate,
    link_io::{IncomingText, LinkWrites, configure_upgrade, receive_text},
};
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
    },
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use central_link_protocol::PersonLinkCloseCode;
use collaboration_central_core::{
    PersonClientType, PersonLinkAdmission, PersonLinkReply, PersonSocketAttachment,
    PersonSocketRegistration,
    central_link_gate::{CentralLinkRoute, LINK_SUBPROTOCOL},
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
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
        PersonClientType::Cli => CentralLinkRoute::Cli,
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
    loop {
        let incoming = tokio::select! {
            biased;
            () = state.stop.cancelled() => return,
            () = reconnect_requested.cancelled() => return reconnect(&mut socket, &writes).await,
            incoming = socket.recv() => incoming,
        };
        let text = match receive_text(&mut socket, &writes, incoming).await {
            IncomingText::Text(text) => text,
            IncomingText::Control => continue,
            IncomingText::Ended => return,
        };
        let current = registered.current(state.host.current_time().unix_millis());
        let Some(attachment) = current else {
            return reconnect(&mut socket, &writes).await;
        };
        match runtime.handle_person_link_text(&attachment, &text).await {
            Ok(PersonLinkReply::Frames(frames)) => {
                for frame in frames {
                    if !writes.send(&mut socket, &frame).await {
                        if reconnect_requested.is_cancelled() && !state.stop.is_cancelled() {
                            reconnect(&mut socket, &writes).await;
                        }
                        return;
                    }
                }
            }
            Ok(PersonLinkReply::Reconnect) => return reconnect(&mut socket, &writes).await,
            Ok(PersonLinkReply::ProtocolViolation) => {
                return writes
                    .close(&mut socket, close_code::POLICY, "unsupported person frame")
                    .await;
            }
            Err(_) => {
                return writes
                    .close(&mut socket, close_code::ERROR, "central unavailable")
                    .await;
            }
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
