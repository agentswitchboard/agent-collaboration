//! Typed calls over the active Tokio socket, using the owning link's send and close paths.
use super::MachineWriter;
use super::{LinkWrites, Runtime, link_io::write_central_text};
use crate::machine_call_queue::{MacCallReceiver, QueuedMacCall};
use axum::extract::ws::close_code;
use central_link_protocol::{
    CentralCall, CorrelationId, DataFrame, LinkFrame, MachineLinkCloseCode, TypedCallResult,
    encode_central_egress,
};
use collaboration_central_core::{
    TypedCallCarrier, TypedCentralCallDispatch, ValidatedMachineConnection,
    approval_holder_call_binds_socket, is_approval_holder_call,
};
use std::{
    future::{Future, poll_fn},
    sync::Arc,
    task::{Context, Poll},
};
use tokio::{sync::mpsc, task::JoinSet};

pub(super) struct DeferredTypedCallOutcome {
    pub(super) correlation_id: CorrelationId,
    pub(super) outcome: Result<TypedCentralCallDispatch, central_storage::StoreFailure>,
}

/// Spawns a long-running session-carrier typed call (`CentralCall::CreateSession`) onto
/// `tasks` so the machine WebSocket loop stays responsive to `EndFleetSession`,
/// `RegisterFleetSession`, `MacCallReply`, and heartbeats while Central awaits `CallMac`.
pub(super) fn spawn_deferred_typed_call(
    tasks: &mut JoinSet<()>,
    tx: mpsc::UnboundedSender<DeferredTypedCallOutcome>,
    writes: &LinkWrites<'_>,
    runtime: Arc<Runtime>,
    connection: ValidatedMachineConnection,
    correlation_id: CorrelationId,
    request: CentralCall,
) {
    let stop = writes.stop.clone();
    let replaced = writes.replaced.clone();
    let vocabulary = writes.mac_vocabulary();
    tasks.spawn(async move {
        let _scope = runtime.live_change_scope();
        let outcome = runtime
            .dispatch_typed_central_call(
                connection.attachment_ref(),
                Some(request),
                TypedCallCarrier::Session { vocabulary },
                || !replaced.is_cancelled() && !stop.is_cancelled(),
            )
            .await;
        let _ = tx.send(DeferredTypedCallOutcome {
            correlation_id,
            outcome,
        });
    });
}

pub(super) async fn finish_deferred_typed_call(
    socket: &mut MachineWriter,
    writes: &LinkWrites<'_>,
    calls: &MacCallReceiver,
    deferred: DeferredTypedCallOutcome,
) -> bool {
    let dispatched = match deferred.outcome {
        Ok(TypedCentralCallDispatch::Reply(dispatched)) => dispatched,
        Ok(TypedCentralCallDispatch::RetiredCarrier) => return false,
        Err(_) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return false;
        }
    };
    if let Some(run) = dispatched.registered_run {
        calls.bind_run(run);
    }
    if !send_central_call_result(socket, writes, deferred.correlation_id, dispatched.result).await {
        return false;
    }
    if let Some(completion) = dispatched.completion {
        writes.schedule_completion(completion);
    }
    true
}

pub(super) async fn reply_to_typed_call(
    socket: &mut MachineWriter,
    writes: &LinkWrites<'_>,
    runtime: &Runtime,
    connection: &ValidatedMachineConnection,
    calls: &MacCallReceiver,
    correlation_id: CorrelationId,
    request: Option<CentralCall>,
) -> bool {
    let (carrier, turn) = if is_approval_holder_call(request.as_ref()) {
        #[cfg(feature = "test-support")]
        runtime
            .runtime()
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeApprovalCarrierTurn)
            .await;
        let turn = if approval_holder_call_binds_socket(request.as_ref()) {
            Some(runtime.runtime().take_central_turn_for_admission().await)
        } else {
            None
        };
        if writes.stop.is_cancelled() || writes.replaced.is_cancelled() {
            return false;
        }
        (
            TypedCallCarrier::Approval {
                vocabulary: writes.mac_vocabulary(),
                registered_run: calls.registered_run(),
                recover_after_registration: calls.should_recover_after_registration(),
            },
            turn,
        )
    } else {
        (
            TypedCallCarrier::Session {
                vocabulary: writes.mac_vocabulary(),
            },
            None,
        )
    };
    let dispatched = match runtime
        .dispatch_typed_central_call(connection.attachment_ref(), request, carrier, || {
            !writes.replaced.is_cancelled() && !writes.stop.is_cancelled()
        })
        .await
    {
        Ok(TypedCentralCallDispatch::Reply(dispatched)) => dispatched,
        Ok(TypedCentralCallDispatch::RetiredCarrier) => return false,
        Err(_) => {
            drop(turn);
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            return false;
        }
    };
    let registered = dispatched.registered_run.is_some();
    if let Some(run) = dispatched.registered_run {
        calls.bind_run(run);
    }
    drop(turn);
    if !send_central_call_result(socket, writes, correlation_id, dispatched.result).await {
        return false;
    }
    if registered && let Some(recovery) = runtime.recover_session_controls(connection.clone()) {
        writes.schedule_completion(recovery);
    }
    if let Some(completion) = dispatched.completion {
        writes.schedule_completion(completion);
    }
    true
}

#[cfg(feature = "test-support")]
pub(super) async fn reply_to_fixture_probe(
    socket: &mut MachineWriter,
    writes: &LinkWrites<'_>,
    runtime: &Runtime,
    connection: &ValidatedMachineConnection,
    correlation_id: CorrelationId,
    request: central_link_protocol::fixture_central_probe::ProbeRequestEnvelope,
) -> bool {
    match runtime
        .dispatch_fixture_central_probe(connection.attachment_ref(), request)
        .await
    {
        Ok(answer @ TypedCallResult::Answered { .. }) => {
            let Ok(text) = central_link_protocol::fixture_central_probe::encode_probe_reply(
                correlation_id,
                answer,
            ) else {
                return false;
            };
            let Ok(encoded) = central_link_protocol::CentralEgress::from_fixture_text(text) else {
                return false;
            };
            writes.send_prepared_text(socket, encoded).await
        }
        Ok(TypedCallResult::Refused { reason }) => {
            send_central_call_result(
                socket,
                writes,
                correlation_id,
                Box::new(TypedCallResult::Refused { reason }),
            )
            .await
        }
        Err(_) => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            false
        }
    }
}

async fn send_central_call_result(
    socket: &mut MachineWriter,
    writes: &LinkWrites<'_>,
    correlation_id: CorrelationId,
    result: Box<TypedCallResult<central_link_protocol::CentralCallReply>>,
) -> bool {
    let lapsed = match result.as_ref() {
        TypedCallResult::Refused { reason } => reason.authority_close(),
        TypedCallResult::Answered { .. } => None,
    };
    let reply = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    });
    if let Some(cause) = lapsed {
        writes
            .send_terminal_refusal_then_close(socket, Some(&reply), cause, None)
            .await;
        return false;
    }
    writes.send(socket, &reply).await
}

pub(super) async fn offer_mac_call(
    socket: &mut MachineWriter,
    writes: &LinkWrites<'_>,
    runtime: &Runtime,
    connection: &ValidatedMachineConnection,
    calls: &MacCallReceiver,
    mut queued: QueuedMacCall,
    read_closed: &tokio_util::sync::CancellationToken,
) -> bool {
    #[cfg(feature = "test-support")]
    if queued.is_approval_ending() {
        runtime
            .runtime()
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeApprovalEndingWrite)
            .await;
    }
    #[cfg(feature = "test-support")]
    if queued.schedule_start().is_some() {
        runtime
            .runtime()
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeScheduleStartWrite)
            .await;
    }
    #[cfg(feature = "test-support")]
    let is_notice = queued.approval_notice().is_some();
    let initial_deadline = queued.deadline();
    let waits_for_write = queued.waits_for_write();
    let mut deadline = initial_deadline;
    let prevented = queued.prewrite_cancellation();
    let attachment = connection.attachment();
    let waker = poll_fn(|context| Poll::Ready(context.waker().clone())).await;
    let outcome = 'write: {
        let mut pending_send: Option<futures_util::future::BoxFuture<'_, Result<(), axum::Error>>> =
            None;
        // Keep the organization turn through the first poll. Backpressure after that
        // poll belongs to the socket, so subsequent polls do not hold the turn.
        let first = tokio::select! {
            biased;
            () = writes.stop.cancelled() => break 'write WriteOutcome::LinkEnded,
            () = writes.replaced.cancelled() => break 'write WriteOutcome::LinkEnded,
            () = prevented.cancelled() => break 'write WriteOutcome::Skipped,
            () = read_closed.cancelled() => break 'write WriteOutcome::Skipped,
            () = tokio::task::unconstrained(writes.clock.sleep_until(initial_deadline)), if !waits_for_write => break 'write WriteOutcome::Skipped,
            first = async {
                let _turn = runtime.runtime().take_central_turn_for_admission().await;
                if let Err(cause) = runtime.restore_machine_in_held_turn(&attachment).await? {
                    return Ok::<_, central_storage::StoreFailure>(Err(cause));
                }
                if let Some((holder, request)) = queued.committed_ending()
                    && !runtime.approval_ending_is_owed_in_held_turn(holder, request).await?
                {
                    queued.mark_settled();
                    return Ok(Ok(None));
                }
                if let Some(notice) = queued.approval_notice() {
                    match runtime.approval_notice_deadline_in_held_turn(notice).await {
                        Ok(Some(deadline)) if writes.clock.now().unix_millis() < deadline.timestamp_millis() => {}
                        Ok(_) => {
                            queued.mark_settled();
                            return Ok(Ok(None));
                        }
                        Err(failure) => {
                            tracing::warn!(?failure, "could not validate queued approval notice");
                            return Ok(Ok(None));
                        }
                    }
                }
                if let Some(start) = queued.schedule_start()
                    && !runtime
                        .schedule_start_is_owed_in_held_turn(&attachment, start)
                        .await?
                {
                    return Ok(Ok(None));
                }
                if writes.stop.is_cancelled() || writes.replaced.is_cancelled() || prevented.is_cancelled() {
                    return Ok(Ok(None));
                }
                if writes.clock.now().unix_millis().div_euclid(1_000) >= connection.effective_expires_at().0 {
                    return Ok(Err(MachineLinkCloseCode::Expired));
                }
                let Ok(encoded) = encode_central_egress(
                    &queued.frame_at(writes.clock.monotonic_now()),
                    writes.reader,
                ) else {
                    return Ok(Ok(None));
                };
                let mut send = Box::pin(write_central_text(socket, encoded));
                let mut context = Context::from_waker(&waker);
                deadline = queued.start_reply_budget(writes.clock);
                let started = calls.start_write(queued, writes.clock, connection, || {
                    send.as_mut().poll(&mut context).map(|result| result.is_ok())
                });
                if matches!(started, Some(Poll::Pending)) {
                    pending_send = Some(send);
                }
                Ok(Ok(started))
            } => first,
        };
        match first {
            Ok(Ok(None)) => WriteOutcome::Skipped,
            Ok(Ok(Some(Poll::Ready(sent)))) => WriteOutcome::Finished(sent),
            Ok(Ok(Some(Poll::Pending))) => {
                let Some(send) = pending_send else {
                    break 'write WriteOutcome::Skipped;
                };
                let send = writes.send_until_stopped(async { send.await.is_ok() });
                let sent = router_clock::timeout_at(writes.clock, deadline, send)
                    .await
                    .unwrap_or(false);
                WriteOutcome::Finished(sent)
            }
            Ok(Err(cause)) => WriteOutcome::AuthorityLapsed(cause),
            Err(_) => WriteOutcome::Unavailable,
        }
    };
    #[cfg(feature = "test-support")]
    if is_notice {
        runtime
            .runtime()
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterApprovalNoticeAttempt)
            .await;
    }
    match outcome {
        WriteOutcome::Skipped | WriteOutcome::Finished(true) => true,
        WriteOutcome::Finished(false) => {
            writes.close_if_authority_cancelled(socket).await;
            false
        }
        WriteOutcome::LinkEnded => {
            writes
                .close(socket, close_code::NORMAL, "machine link ended")
                .await;
            false
        }
        WriteOutcome::AuthorityLapsed(cause) => {
            writes.close_authority(socket, cause).await;
            false
        }
        WriteOutcome::Unavailable => {
            writes
                .close(socket, close_code::ERROR, "central unavailable")
                .await;
            false
        }
    }
}

enum WriteOutcome {
    Skipped,
    Finished(bool),
    LinkEnded,
    AuthorityLapsed(MachineLinkCloseCode),
    Unavailable,
}
