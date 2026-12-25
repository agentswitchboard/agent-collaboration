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
use collaboration_central_core::MailReceiptBatchSettlement;
use collaboration_central_core::{
    MachineLinkRequestAuthority, RenewalTermination, ValidatedMachineConnection, WorkspaceRuntime,
};
use std::sync::Arc;
use tokio::{sync::mpsc, task::JoinSet};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[path = "workspace_link_gate.rs"]
mod link_gate;
#[path = "workspace_link_io.rs"]
mod link_io;
#[path = "workspace_link_reader.rs"]
mod link_reader;
use futures_util::StreamExt;
use link_reader::MachineWriter;
#[path = "workspace_link_ops.rs"]
mod link_ops;
#[path = "workspace_link_welcome.rs"]
mod link_welcome;
#[path = "workspace_person_socket.rs"]
mod person_socket;
#[path = "workspace_ticket_feeds.rs"]
mod ticket_feeds;
#[path = "workspace_typed_link.rs"]
mod typed_link;
use link_io::{
    LinkWrites, close_link, handle_heartbeat, offer_windowed_delivery, receive_text,
    send_authority_close,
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
    connection: ValidatedMachineConnection,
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
    let registration = match registration {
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
    let (writer, reader) = socket.split();
    let (tx, rx) = mpsc::channel(link_reader::MAX_DEFERRED_FRAMES);
    let replies = registration.outbound_calls.reply_inbox();
    let read = link_reader::read_machine_frames(reader, tx, replies, state.host.link_clock());
    let read_closed = CancellationToken::new();
    let dispatch = dispatch_machine_frames(
        writer,
        rx,
        &state,
        runtime,
        connection,
        welcome,
        registration,
        read_closed.clone(),
    );
    tokio::pin!(dispatch);
    // Poll the same dispatch future throughout each turn wait. A stream of replies
    // cannot restart that wait or submit a second request beside the first.
    tokio::select! {
        biased;
        () = &mut dispatch => {}
        () = read => {
            read_closed.cancel();
            dispatch.await;
        }
    }
}

async fn dispatch_machine_frames(
    mut socket: MachineWriter,
    mut incoming: mpsc::Receiver<link_reader::Incoming>,
    state: &Arc<LinkState>,
    runtime: Arc<Runtime>,
    mut connection: ValidatedMachineConnection,
    welcome: LinkFrame,
    mut registration: crate::machine_push_registry::MachinePushRegistration,
    read_closed: CancellationToken,
) {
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
    let mut pending = link_welcome::PendingWelcomeDrains::default();
    if !pending
        .start(
            &mut socket,
            &writes,
            &runtime,
            &connection,
            &mut offers,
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
                &mut pending,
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
                if !ticket_feeds::send_all(&mut socket, &writes, frames).await { return; }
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
                    if !pending.start(&mut socket, &writes, &runtime, &connection, &mut offers, Some(session_id)).await {
                        return;
                    }
                }
                continue;
            }
            ready = registration.receiver.recv() => {
                let Some(message_id) = ready else { return; };
                let open = offer_windowed_delivery(&mut socket, &writes, &runtime, &connection, &mut offers, &message_id).await;
                #[cfg(feature = "test-support")]
                runtime.runtime().pause_points().reached_central(fleet_runtime::PausePoint::AfterMachineMailOffer).await;
                if !pending.live(open, message_id, runtime.runtime().clock().now().unix_millis()) { return; }
                continue;
            }
            queued = registration.outbound_calls.recv(), if !read_closed.is_cancelled() => {
                let Some(queued) = queued else { return; };
                if !offer_mac_call(&mut socket, &writes, &runtime, &connection, &registration.outbound_calls, queued, &read_closed).await {
                    return;
                }
                continue;
            }
            message = incoming.recv() => message,
            () = std::future::ready(()), if pending.has_runnable_work() => {
                if pending.step_one_page(&mut socket, &writes, &runtime, &connection, &mut offers).await.is_err() {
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
        if matches!(frame, LinkFrame::Data(_)) {
            pending.on_frame(runtime.runtime().clock().now().unix_millis());
        }
        match frame {
            LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) => {
                let frames = ticket_feeds
                    .subscribe_machine(
                        &state.host.ticket_feed_wakes,
                        &runtime,
                        &connection,
                        subscribe,
                    )
                    .await;
                if !ticket_feeds::send_all(&mut socket, &writes, frames).await {
                    return;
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
                let accepted = matches!(
                    result,
                    central_link_protocol::TokenRenewalResult::Renewed { .. }
                );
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
                        close_ended_enrollment(state, connection.organization_id(), &ended);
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
                if accepted {
                    let inbox = registration.outbound_calls.reply_inbox();
                    let renewed = connection.clone();
                    let runtime = runtime.clone();
                    writes.schedule_completion(Box::pin(async move {
                        let owner = runtime.runtime();
                        if !inbox.renewal_turn().await {
                            return;
                        }
                        let scan = inbox.renewal_scan();
                        let page = scan
                            .read(
                                owner.statement_host(),
                                renewed.attachment_ref(),
                                owner.clock().now(),
                            )
                            .await;
                        let Ok(page) = page else {
                            tracing::warn!("approval renewal read failed");
                            return;
                        };
                        if !page {
                            return;
                        }
                        let (run, notices) = inbox.reopen_missed();
                        if let Some(run) = run
                            && let Some(recover) =
                                runtime.recover_approval_endings(renewed.clone(), run)
                        {
                            recover.await;
                        }
                        if notices && let Some(recover) = runtime.recover_approval_notices(renewed)
                        {
                            recover.await;
                        }
                    }));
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
                let requests = receipts.receipts();
                let settled = match runtime.apply_delivery_receipts(&attachment, requests).await {
                    Ok(MailReceiptBatchSettlement::Settled(items)) => items,
                    Ok(MailReceiptBatchSettlement::AuthorityLapsed(cause)) => {
                        writes.close_authority(&mut socket, cause).await;
                        return;
                    }
                    Err(_) => {
                        writes
                            .close(&mut socket, close_code::ERROR, "central unavailable")
                            .await;
                        return;
                    }
                };
                #[cfg(feature = "test-support")]
                runtime.seed_receipt_claim(&mut offers, requests);
                let mut results = Vec::with_capacity(requests.len());

                for (receipt, item) in requests.iter().zip(settled) {
                    let result = item.outcome.result();
                    if result != ReceiptResult::NotApplicable {
                        offers.release_for_generation(&item.message_id, receipt.target_generation);
                    }
                    results.push(result);
                }

                #[cfg(feature = "test-support")]
                runtime.observe_receipt_claim(&offers);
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
