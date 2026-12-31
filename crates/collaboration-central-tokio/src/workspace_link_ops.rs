//! Machine link upgrade, token renewal, and request-dispatch helpers extracted from
//! `workspace_link.rs` to keep every file well below the repository line budget.

use super::{
    LinkState, Runtime, link_gate,
    link_io::{LinkWrites, configure_upgrade, send_authority_close},
    serve_link,
};
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{close_code, rejection::WebSocketUpgradeRejection},
    },
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use central_link_protocol::{
    DataFrame, LinkFrame, LinkRequest, MAC_VOCABULARY_HEADER, MacVocabulary, MachineLinkCloseCode,
    ReplyPayload, TokenRenewalRefusal, TokenRenewalResult,
};
use collaboration_central_core::{
    ApplyingRequestFailure, MachineLinkAdmission, MachineLinkRequestAuthority, RenewalTermination,
    ValidatedMachineConnection, central_link_gate::CentralLinkRoute, project_renewal_refusal,
};
use fleet_contracts::EnrollmentInvalidation;
use fleet_identity_protocol::OrganizationId;
use std::sync::Arc;

pub(super) async fn upgrade_link(
    State(state): State<Arc<LinkState>>,
    Path(organization): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let (organization, token) = match link_gate::gate_upgrade(
        CentralLinkRoute::Machine,
        &method,
        &uri,
        &headers,
        state.host.allowed_web_origin(),
        organization,
    ) {
        Ok(admission) => admission,
        Err(status) => return status.into_response(),
    };
    let token = token.as_str();
    let vocabulary = mac_vocabulary_from_headers(&headers);
    let Ok(upgrade) = upgrade else {
        return StatusCode::UPGRADE_REQUIRED.into_response();
    };
    let upgrade = configure_upgrade(upgrade);
    // Track admission as well as the upgraded connection, including failures.
    let task = state.tasks.token();
    if state.stop.is_cancelled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let verification = match state
        .host
        .verify_public_link_bearer(CentralLinkRoute::Machine, token, &organization)
        .await
    {
        Ok(verification) => verification,
        Err(status) => return status.into_response(),
    };
    let runtime = match state.host.central(&organization).await {
        Ok(runtime) => runtime,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let connection = match runtime
        .admit_machine_link_with_verifier(token, verification.as_ref())
        .await
    {
        Ok(MachineLinkAdmission::Admitted(connection))
            if connection.organization_id() == &organization =>
        {
            connection
        }
        Ok(MachineLinkAdmission::Ended(ended)) => {
            let failed_state = state.clone();
            let failed_org = organization.clone();
            let failed_ended = ended.clone();
            return upgrade
                .on_failed_upgrade(move |_| {
                    close_ended_enrollment(&failed_state, &failed_org, &failed_ended)
                })
                .on_upgrade(move |mut socket| async move {
                    let _task = task;
                    send_authority_close(&mut socket, state.host.link_clock(), ended.cause).await;
                    close_ended_enrollment(&state, &organization, &ended);
                })
                .into_response();
        }
        Ok(_) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    let Some(central_time) =
        chrono::DateTime::from_timestamp_millis(state.host.current_time().unix_millis())
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(effective_expires_at) =
        chrono::DateTime::from_timestamp(connection.effective_expires_at().0, 0)
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let welcome = LinkFrame::Data(DataFrame::Welcome {
        central_vocabulary: Some(central_link_protocol::MacVocabulary::CURRENT),
        machine_id: connection.machine_id().clone(),
        central_time,
        effective_expires_at,
    });
    if state.stop.is_cancelled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    upgrade
        .on_upgrade(move |socket| async move {
            let _task = task;
            serve_link(socket, state, runtime, connection, welcome, vocabulary).await;
        })
        .into_response()
}

fn mac_vocabulary_from_headers(headers: &HeaderMap) -> MacVocabulary {
    let values: Vec<&str> = headers
        .get_all(MAC_VOCABULARY_HEADER)
        .iter()
        .map(|value| value.to_str().unwrap_or("\0"))
        .collect();
    MacVocabulary::from_header_values(&values)
}

/// R40/V32 renewal on the open connection: a renewed connection replaces the
/// current one; on refusal the current connection and its expiry stand.
pub(super) async fn renew(
    runtime: &Runtime,
    connection: &mut ValidatedMachineConnection,
    token: &str,
    reply_turns: &fleet_runtime::ReplyTurns,
) -> (TokenRenewalResult, Option<RenewalTermination>) {
    let refused = |reason| (TokenRenewalResult::Refused { reason }, None);
    match runtime
        .renew_for_writer(connection.attachment_ref(), token, reply_turns)
        .await
    {
        Ok(Ok(renewed)) => {
            let Some(effective_expires_at) =
                chrono::DateTime::from_timestamp(renewed.connection.effective_expires_at().0, 0)
            else {
                return refused(TokenRenewalRefusal::CentralUnavailable);
            };
            *connection = renewed.connection;
            (
                TokenRenewalResult::Renewed {
                    effective_expires_at,
                    central_time: renewed.central_time,
                },
                None,
            )
        }
        Ok(Err(refusal)) => {
            let (reason, termination) = project_renewal_refusal(refusal);
            (TokenRenewalResult::Refused { reason }, termination)
        }
        Err(_) => refused(TokenRenewalRefusal::CentralUnavailable),
    }
}

/// Runs beside the link reader after the renewal reply has left the writer.
pub(super) async fn recover_after_renewal(
    runtime: Arc<Runtime>,
    renewed: ValidatedMachineConnection,
    inbox: crate::machine_call_queue::MacReplyInbox,
) {
    if let Some(recovery) = runtime.recover_session_controls(renewed.clone()) {
        recovery.await;
    }
    let owner = runtime.runtime();
    if !inbox.renewal_turn().await {
        return;
    }
    let scan = inbox.renewal_scan();
    let owed = scan
        .read(
            owner.statement_host(),
            renewed.attachment_ref(),
            owner.clock().now(),
        )
        .await;
    let Ok(owed) = owed else {
        tracing::warn!("approval renewal read failed");
        return;
    };
    if !owed {
        return;
    }
    let (run, notices) = inbox.reopen_missed();
    if let Some(recover) = runtime.recover_approval_round(renewed, run, notices) {
        recover.await;
    }
}

pub(super) fn close_ended_enrollment(
    state: &LinkState,
    organization: &OrganizationId,
    ended: &EnrollmentInvalidation,
) {
    state
        .host
        .push_registry
        .invalidate_enrollment(organization, ended);
}

/// What became of one request frame on the link.
pub(super) enum RequestOutcome {
    Replied(Option<fleet_engine::AfterReply>),
    /// The connection's authority expired or was revoked: the request was
    /// answered Refused(MachineRevoked) and the link must close.
    AuthorityLapsed(MachineLinkCloseCode, Option<fleet_engine::AfterReply>),
    /// The link stopped or failed; it is already closed or closing.
    Stopped,
}

pub(super) async fn reply_to_request(
    socket: &mut super::MachineWriter,
    writes: &LinkWrites<'_>,
    runtime: &Runtime,
    connection: &ValidatedMachineConnection,
    request: &LinkRequest,
    in_batch: bool,
) -> RequestOutcome {
    if writes.stop.is_cancelled() {
        return RequestOutcome::Stopped;
    }
    // Each request restores the connection against live rows first, as the
    // Worker does: after the deadline or a revocation it is refused.
    let dispatched = match runtime
        .restore_machine_link_request(&connection.attachment())
        .await
    {
        Ok(MachineLinkRequestAuthority::Admitted(active)) => {
            dispatch_request(runtime, &active, request).await
        }
        Ok(MachineLinkRequestAuthority::Refused(cause)) => {
            fleet_engine::Answer::plain(Err(ApplyingRequestFailure::Authority(cause)))
        }
        Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) if in_batch => {
            fleet_engine::Answer::plain(Ok(ReplyPayload::central_unavailable(request.payload())))
        }
        Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) | Err(_) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return RequestOutcome::Stopped;
        }
    };
    let (result, outcome) = match dispatched.answer {
        Ok(result) => (result, RequestOutcome::Replied(dispatched.after_reply)),
        Err(ApplyingRequestFailure::Authority(cause)) => (
            ReplyPayload::authority_refused(request.payload(), cause),
            RequestOutcome::AuthorityLapsed(cause, dispatched.after_reply),
        ),
        Err(ApplyingRequestFailure::Store(_)) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return RequestOutcome::Stopped;
        }
    };
    #[cfg(feature = "test-support")]
    runtime
        .runtime()
        .pause_points()
        .reached_central(fleet_runtime::PausePoint::BeforeLinkReplyWrite)
        .await;
    let sent = writes
        .send(
            socket,
            &LinkFrame::Data(DataFrame::Reply {
                correlation_id: request.correlation_id().clone(),
                result: Box::new(result),
            }),
        )
        .await;
    if sent {
        outcome
    } else {
        RequestOutcome::Stopped
    }
}

async fn dispatch_request(
    runtime: &Runtime,
    connection: &ValidatedMachineConnection,
    request: &LinkRequest,
) -> fleet_engine::Answer<Result<ReplyPayload, ApplyingRequestFailure>> {
    runtime
        .dispatch_machine_link_request(connection.clone(), request)
        .await
}
