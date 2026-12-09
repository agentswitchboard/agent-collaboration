//! Central's three WebSocket routes on the native HTTP listener: the machine
//! `/link` and the person `/ws/web` and `/ws/cli`. Each runs central's shared
//! request checks before it touches an organization, then core admission.
use crate::{TokioWorkspaceHost, TokioWorkspaceStores, object_storage::ObjectStorage};
use axum::{
    Router,
    extract::ws::{WebSocket, close_code},
    routing::any,
};
use central_link_protocol::{
    CentralCall, DataFrame, FrameDirection, LinkFrame, ProtocolError, ReceiptResult,
    RequestStatusAnswer, decode_text,
};
use collaboration_central_core::{
    MachineLinkRequestAuthority, RenewalTermination, ValidatedMachineConnection, WorkspaceRuntime,
};
use fleet_contracts::mail_link::MailReceiptSettlement;
use std::sync::Arc;
use tokio::{sync::mpsc, task::JoinSet};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[path = "workspace_link_gate.rs"]
mod link_gate;
#[path = "workspace_link_io.rs"]
mod link_io;
#[path = "workspace_link_ops.rs"]
mod link_ops;
#[path = "workspace_person_socket.rs"]
mod person_socket;
#[path = "workspace_ticket_feeds.rs"]
mod ticket_feeds;
#[path = "workspace_typed_link.rs"]
mod typed_link;
use link_io::{
    LinkWrites, close_link, handle_heartbeat, offer_windowed_delivery, receive_text,
    send_authority_close, send_welcome_backlog,
};
use link_ops::{RequestOutcome, close_ended_enrollment, renew, reply_to_request, upgrade_link};
use typed_link::{
    finish_deferred_typed_call, offer_mac_call, reply_to_typed_call, spawn_deferred_typed_call,
};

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
    let (deferred_typed_tx, mut deferred_typed_rx) = mpsc::unbounded_channel();
    let mut deferred_typed_tasks: JoinSet<()> = JoinSet::new();
    let mut ticket_feeds = ticket_feeds::SocketTicketFeeds::new();
    loop {
        while deferred_typed_tasks.try_join_next().is_some() {}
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
            () = ticket_feeds.changed() => {
                let Some(frames) = ticket_feeds.advance(&runtime).await else {
                    writes.close(&mut socket, close_code::ERROR, "central unavailable").await;
                    return;
                };
                for frame in frames {
                    if !writes.send(&mut socket, &frame).await {
                        return;
                    }
                }
                continue;
            }
            Some(deferred) = deferred_typed_rx.recv() => {
                if !finish_deferred_typed_call(
                    &mut socket,
                    &writes,
                    &registration.outbound_calls,
                    deferred,
                )
                .await
                {
                    return;
                }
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
            // A Router subscribes for its own machine only (`sessions/DEL-23`).
            LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) => {
                let frames = if &subscribe.target_machine_id == connection.machine_id() {
                    ticket_feeds
                        .open(
                            &state.host.ticket_feed_wakes,
                            &runtime,
                            connection.organization_id(),
                            subscribe.sync_id,
                            collaboration_central_core::ticket_authority_feed::TicketAuthorityScope::Machine {
                                machine: subscribe.target_machine_id,
                            },
                        )
                        .await
                } else {
                    ticket_feeds::refused_not_permitted(subscribe.sync_id)
                };
                for frame in frames {
                    if !writes.send(&mut socket, &frame).await {
                        return;
                    }
                }
            }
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
                let request = *request;
                if matches!(request, CentralCall::CreateSession(_)) {
                    while deferred_typed_tasks.try_join_next().is_some() {}
                    spawn_deferred_typed_call(
                        &mut deferred_typed_tasks,
                        deferred_typed_tx.clone(),
                        &writes,
                        runtime.clone(),
                        connection.clone(),
                        correlation_id,
                        request,
                    );
                } else if !reply_to_typed_call(
                    &mut socket,
                    &writes,
                    &runtime,
                    &connection,
                    &registration.outbound_calls,
                    correlation_id,
                    Some(request),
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
