//! Central's three WebSocket routes on the native HTTP listener: the machine
//! `/link` and the person `/ws/web` and `/ws/cli`. Each runs central's shared
//! request checks before it touches an organization, then core admission.
use crate::{TokioWorkspaceHost, TokioWorkspaceStores, object_storage::ObjectStorage};
use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{WebSocket, close_code, rejection::WebSocketUpgradeRejection},
    },
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::any,
};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, LinkRequest, MachineLinkCloseCode, ProtocolError,
    ReceiptResult, ReplyPayload, RequestStatusAnswer, TokenRenewalRefusal, TokenRenewalResult,
    decode_text,
};
use collaboration_central_core::ValidatedMachineConnection;
use collaboration_central_core::central_link_gate::CentralLinkRoute;
use collaboration_central_core::{
    ApplyingRequestFailure, MachineLinkAdmission, MachineLinkRequestAuthority, RenewalTermination,
    WorkspaceRuntime, project_renewal_refusal,
};
use fleet_contracts::EnrollmentInvalidation;
use fleet_contracts::mail_link::MailReceiptSettlement;
use fleet_identity_protocol::OrganizationId;
use std::sync::Arc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[path = "workspace_link_gate.rs"]
mod link_gate;
#[path = "workspace_link_io.rs"]
mod link_io;
#[path = "workspace_person_socket.rs"]
mod person_socket;
#[path = "workspace_typed_link.rs"]
mod typed_link;
use link_io::{
    LinkWrites, close_link, configure_upgrade, handle_heartbeat, offer_windowed_delivery,
    receive_text, send_authority_close, send_welcome_backlog,
};
use typed_link::{offer_mac_call, reply_to_typed_call};

type Runtime = WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>;

struct LinkState {
    host: Arc<TokioWorkspaceHost>,
    stop: CancellationToken,
    tasks: TaskTracker,
}

/// The listener owner cancels links before draining HTTP, then waits before closing stores.
pub struct WorkspaceLink {
    state: Arc<LinkState>,
}

impl WorkspaceLink {
    pub fn new(host: Arc<TokioWorkspaceHost>) -> Self {
        Self {
            state: Arc::new(LinkState {
                host,
                stop: CancellationToken::new(),
                tasks: TaskTracker::new(),
            }),
        }
    }

    /// Every method reaches the handlers, so the shared checks decide the
    /// refusal status (405 or 426) in the same order as the Worker front door.
    pub fn router(&self) -> Router {
        Router::new()
            .route("/v1/organizations/{organization}/link", any(upgrade_link))
            .route(
                "/v1/organizations/{organization}/ws/web",
                any(person_socket::upgrade_web),
            )
            .route(
                "/v1/organizations/{organization}/ws/cli",
                any(person_socket::upgrade_cli),
            )
            .with_state(self.state.clone())
    }

    pub fn begin_shutdown(&self) {
        self.state.stop.cancel();
    }

    /// Call after the listener has drained HTTP admission handlers.
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        self.state.tasks.close();
        self.state.tasks.wait().await;
    }
}

impl Drop for WorkspaceLink {
    fn drop(&mut self) {
        self.begin_shutdown();
    }
}

async fn upgrade_link(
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
            serve_link(socket, state, runtime, connection, welcome).await;
        })
        .into_response()
}

async fn serve_link(
    mut socket: WebSocket,
    state: Arc<LinkState>,
    runtime: Arc<Runtime>,
    mut connection: ValidatedMachineConnection,
    welcome: LinkFrame,
) {
    // Keep Welcome queued locally until its safety attempt finishes, so observing it is a barrier.
    if let Err(failure) = runtime.recompute_alarm().await {
        tracing::warn!(failure = ?failure, "post_welcome_alarm_recompute_failed");
    }
    let registration = runtime
        .register_active_machine(&connection.attachment(), || {
            state.host.push_registry.register(&connection)
        })
        .await;
    let mut registration = match registration {
        Ok(Ok(registration)) => registration,
        Ok(Err(cause)) => {
            send_authority_close(&mut socket, state.host.link_clock(), cause).await;
            return;
        }
        Err(_) => {
            close_link(
                &mut socket,
                &state.stop,
                close_code::ERROR,
                "central unavailable",
            );
            return;
        }
    };
    let writes = LinkWrites {
        stop: &state.stop,
        replaced: &registration.replaced,
        authority_close: &registration.authority_close,
        clock: state.host.link_clock(),
        tasks: &state.tasks,
        #[cfg(feature = "test-support")]
        pauses: runtime.runtime().pause_points(),
    };
    #[cfg(feature = "test-support")]
    link_io::hold_welcome(
        &runtime,
        fleet_runtime::PausePoint::BeforeMachineLinkWelcome,
    )
    .await;
    if !writes.send(&mut socket, &welcome).await {
        return;
    }
    #[cfg(feature = "test-support")]
    link_io::hold_welcome(&runtime, fleet_runtime::PausePoint::AfterMachineLinkWelcome).await;
    let mut offers = central_link_protocol::SocketDirectMailOffers::default();
    if !send_welcome_backlog(
        &mut socket,
        &writes,
        &runtime,
        &connection,
        &mut offers,
        false,
        None,
    )
    .await
    {
        return;
    }
    let mut retirement_observed = false;
    loop {
        if (offers.has_deferred() || retirement_observed)
            && !link_io::resume_deferred_mail(
                &mut socket,
                &writes,
                &runtime,
                &connection,
                &mut offers,
                std::mem::take(&mut retirement_observed),
            )
            .await
        {
            return;
        }
        let message = tokio::select! {
            biased;
            () = state.stop.cancelled() => {
                writes.close_if_authority_cancelled(&mut socket).await;
                return;
            }
            () = registration.replaced.cancelled() => {
                writes.close(&mut socket, close_code::NORMAL, "machine link ended").await;
                return;
            }
            () = registration.claim_retired.notified() => {
                retirement_observed = true;
                continue;
            }
            () = registration.backlog_ready.notified() => {
                for session_id in registration.take_backlog_sessions() {
                    if !send_welcome_backlog(
                        &mut socket,
                        &writes,
                        &runtime,
                        &connection,
                        &mut offers,
                        false,
                        Some(&session_id),
                    )
                    .await
                    {
                        return;
                    }
                }
                continue;
            }
            message = socket.recv() => message,
            ready = registration.receiver.recv() => {
                let Some(message_id) = ready else { return; };
                let open = offer_windowed_delivery(&mut socket, &writes, &runtime, &connection, &mut offers, &message_id).await;
                #[cfg(feature = "test-support")]
                runtime.runtime().pause_points().reached_central(fleet_runtime::PausePoint::AfterMachineMailOffer).await;
                if !open { return; }
                continue;
            }
            queued = registration.outbound_calls.recv() => {
                let Some(queued) = queued else { return; };
                if !offer_mac_call(&mut socket, &writes, &runtime, &connection, &registration.outbound_calls, queued).await {
                    return;
                }
                continue;
            }
        };
        let text = match receive_text(&mut socket, &writes, message).await {
            link_io::IncomingText::Text(text) => text,
            link_io::IncomingText::Control => continue,
            link_io::IncomingText::Ended => return,
        };
        let frame = match decode_text(&text, FrameDirection::ToCentral) {
            Ok(frame) => frame,
            Err(ProtocolError::UnknownTypedCall { correlation_id }) => {
                #[cfg(feature = "test-support")]
                if runtime.fixture_link_calls_enabled()
                    && let Ok((correlation, request)) =
                        central_link_protocol::fixture_central_probe::decode_probe_call(&text)
                {
                    if !typed_link::reply_to_fixture_probe(
                        &mut socket,
                        &writes,
                        &runtime,
                        &connection,
                        correlation,
                        request,
                    )
                    .await
                    {
                        return;
                    }
                    continue;
                }
                if !reply_to_typed_call(
                    &mut socket,
                    &writes,
                    &runtime,
                    &connection,
                    &registration.outbound_calls,
                    correlation_id,
                    None,
                )
                .await
                {
                    return;
                }
                continue;
            }
            Err(ProtocolError::WrongDirection) => {
                writes
                    .close(
                        &mut socket,
                        close_code::UNSUPPORTED,
                        "unsupported link direction",
                    )
                    .await;
                return;
            }
            Err(_) => {
                writes
                    .close(&mut socket, close_code::PROTOCOL, "invalid link frame")
                    .await;
                return;
            }
        };
        match frame {
            LinkFrame::Data(DataFrame::MacCapabilities(announcement)) => {
                let recover_notices = announcement
                    .handled_calls
                    .contains(central_link_protocol::MacCallKind::ApprovalNotice);
                match registration
                    .outbound_calls
                    .announce_capabilities(announcement)
                {
                    Ok(holder_run) => {
                        if let Some(run) = holder_run
                            && let Some(recovery) =
                                runtime.recover_approval_endings(connection.clone(), run)
                        {
                            writes.schedule_completion(recovery);
                        }
                        if recover_notices
                            && let Some(recovery) =
                                runtime.recover_approval_notices(connection.clone())
                        {
                            writes.schedule_completion(recovery);
                        }
                    }
                    Err(_) => {
                        writes
                            .close(
                                &mut socket,
                                close_code::PROTOCOL,
                                "duplicate Mac capabilities",
                            )
                            .await;
                        return;
                    }
                }
            }
            LinkFrame::Data(DataFrame::CallCentral {
                correlation_id,
                request,
            }) => {
                if !reply_to_typed_call(
                    &mut socket,
                    &writes,
                    &runtime,
                    &connection,
                    &registration.outbound_calls,
                    correlation_id,
                    Some(*request),
                )
                .await
                {
                    return;
                }
            }
            LinkFrame::Data(DataFrame::MacCallReply {
                correlation_id,
                result,
            }) => {
                registration
                    .outbound_calls
                    .answer(&correlation_id, *result, writes.clock);
            }
            LinkFrame::Ping => {
                if !handle_heartbeat(&mut socket, &writes, &runtime, &connection).await {
                    return;
                }
            }
            LinkFrame::Data(DataFrame::Request { request }) => {
                match reply_to_request(&mut socket, &writes, &runtime, &connection, &request, false)
                    .await
                {
                    RequestOutcome::Replied => {}
                    RequestOutcome::AuthorityLapsed(cause) => {
                        writes.close_authority(&mut socket, cause).await;
                        return;
                    }
                    RequestOutcome::Stopped => return,
                }
            }
            LinkFrame::Data(DataFrame::Batch { requests }) => {
                // Every member is answered, as on the Worker; a lapsed authority
                // refuses each member and closes the link after the batch.
                let mut lapsed = None;
                for request in requests.into_requests() {
                    match reply_to_request(
                        &mut socket,
                        &writes,
                        &runtime,
                        &connection,
                        &request,
                        true,
                    )
                    .await
                    {
                        RequestOutcome::Replied => {}
                        RequestOutcome::AuthorityLapsed(cause) => {
                            lapsed = lapsed.or(Some(cause));
                        }
                        RequestOutcome::Stopped => return,
                    }
                }
                if let Some(cause) = lapsed {
                    writes.close_authority(&mut socket, cause).await;
                    return;
                }
            }
            LinkFrame::Data(DataFrame::RenewMachineToken {
                correlation_id,
                token,
            }) => {
                let (result, termination) = renew(&runtime, &mut connection, token.expose()).await;
                registration.update_authority(&connection);
                let answer = LinkFrame::Data(DataFrame::MachineTokenRenewal {
                    correlation_id,
                    result,
                });
                if let Some(termination) = termination {
                    #[cfg(feature = "test-support")]
                    let fail_send = matches!(termination, RenewalTermination::EndEnrollment(_))
                        && runtime.take_idle_renewal_send_failure();
                    #[cfg(not(feature = "test-support"))]
                    let fail_send = false;
                    writes
                        .send_terminal_refusal_then_close(
                            &mut socket,
                            (!fail_send).then_some(&answer),
                            termination.cause(),
                        )
                        .await;
                    if let RenewalTermination::EndEnrollment(ended) = termination {
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::BeforeIdleEnrollmentCleanup)
                            .await;
                        close_ended_enrollment(&state, connection.organization_id(), &ended);
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::AfterIdleEnrollmentCleanup)
                            .await;
                    }
                    return;
                }
                if !writes.send(&mut socket, &answer).await {
                    return;
                }
            }
            LinkFrame::Data(DataFrame::RequestStatus {
                correlation_id,
                caller,
                query,
                session_proof,
            }) => {
                let result = match runtime
                    .restore_machine_link_request(&connection.attachment())
                    .await
                {
                    Ok(MachineLinkRequestAuthority::Admitted(active)) => {
                        runtime
                            .status_for_link_caller(active, caller, &query, session_proof)
                            .await
                    }
                    Ok(MachineLinkRequestAuthority::Refused(cause)) => {
                        writes.close_authority(&mut socket, cause).await;
                        return;
                    }
                    Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) => {
                        Ok(RequestStatusAnswer::CentralUnavailable {})
                    }
                    Err(failure) => Err(failure),
                };
                let Ok(result) = result else {
                    writes
                        .close(&mut socket, close_code::ERROR, "central unavailable")
                        .await;
                    return;
                };
                let reply = LinkFrame::Data(DataFrame::RequestStatusReply {
                    correlation_id,
                    result: Box::new(result),
                });
                if !writes.send(&mut socket, &reply).await {
                    return;
                }
            }
            LinkFrame::Data(DataFrame::Receipts {
                correlation_id,
                receipts,
            }) => {
                let attachment = connection.attachment();
                let mut results = Vec::with_capacity(receipts.receipts().len());
                for receipt in receipts.receipts() {
                    match runtime
                        .apply_delivery_receipt(
                            &attachment,
                            &receipt.message_id,
                            fleet_mail::MailReceiptPayload {
                                kind: receipt.kind.clone(),
                                target_generation: receipt.target_generation,
                            },
                        )
                        .await
                    {
                        Ok(MailReceiptSettlement::Applied) => {
                            offers.release_for_generation(
                                &receipt.message_id,
                                receipt.target_generation,
                            );
                            results.push(ReceiptResult::Recorded);
                        }
                        Ok(MailReceiptSettlement::Stop(result)) => {
                            if result != ReceiptResult::NotApplicable {
                                offers.release_for_generation(
                                    &receipt.message_id,
                                    receipt.target_generation,
                                );
                            }
                            results.push(result);
                        }
                        Ok(MailReceiptSettlement::AuthorityLapsed(cause)) => {
                            writes.close_authority(&mut socket, cause).await;
                            return;
                        }
                        Err(_) => {
                            writes
                                .close(&mut socket, close_code::ERROR, "central unavailable")
                                .await;
                            return;
                        }
                    }
                }
                let reply = LinkFrame::Data(DataFrame::ReceiptResults {
                    correlation_id,
                    results,
                });
                if !writes.send(&mut socket, &reply).await {
                    return;
                }
            }
            // Direction validation also rejects server-only frames here.
            _ => {
                writes
                    .close(
                        &mut socket,
                        close_code::UNSUPPORTED,
                        "unsupported link operation",
                    )
                    .await;
                return;
            }
        }
    }
}

/// R40/V32 renewal on the open connection: a renewed connection replaces the
/// current one; on refusal the current connection and its expiry stand.
async fn renew(
    runtime: &Runtime,
    connection: &mut ValidatedMachineConnection,
    token: &str,
) -> (TokenRenewalResult, Option<RenewalTermination>) {
    let refused = |reason| (TokenRenewalResult::Refused { reason }, None);
    match runtime
        .renew_machine_connection(connection.attachment_ref(), token)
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

fn close_ended_enrollment(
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
enum RequestOutcome {
    Replied,
    /// The connection's authority expired or was revoked: the request was
    /// answered Refused(MachineRevoked) and the link must close.
    AuthorityLapsed(MachineLinkCloseCode),
    /// The link stopped or failed; it is already closed or closing.
    Stopped,
}

async fn reply_to_request(
    socket: &mut WebSocket,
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
            Err(ApplyingRequestFailure::Authority(cause))
        }
        Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) if in_batch => {
            Ok(ReplyPayload::central_unavailable(request.payload()))
        }
        Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) | Err(_) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return RequestOutcome::Stopped;
        }
    };
    let (result, outcome) = match dispatched {
        Ok(result) => (result, RequestOutcome::Replied),
        Err(ApplyingRequestFailure::Authority(cause)) => (
            ReplyPayload::authority_refused(request.payload(), cause),
            RequestOutcome::AuthorityLapsed(cause),
        ),
        Err(ApplyingRequestFailure::Store(_)) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return RequestOutcome::Stopped;
        }
    };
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
) -> Result<ReplyPayload, ApplyingRequestFailure> {
    runtime
        .dispatch_machine_link_request(connection.clone(), request)
        .await
}
