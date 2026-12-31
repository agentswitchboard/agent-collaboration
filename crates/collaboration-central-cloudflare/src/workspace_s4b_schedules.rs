#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Workerd's transaction loan and live socket transport for schedules.

use super::AlarmPolicy;
use super::workspace_pending_mac_calls::{PendingMacCalls, WrittenMacCall};
use super::workspace_socket_attachment::{SocketAttachment, socket_open, socket_tag};
use super::workspace_typed_link::matching_attachment;
use super::{CentralStatements, OrgRuntime, SendFuture, statement_store};
use central_link_protocol::{
    MacCall, MacCallAddress, MacCallKind, MacCallReply, MacVocabulary, TypedCallResult,
    schedule_rpc::{
        StartScheduleRun, StartScheduleRunAdmission, expect_start_schedule_run_receipt,
        start_schedule_run_envelope,
    },
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    FailedScheduleStart, RejectedS4bDue, S4bDueApplied, S4bDueWork, S4bScheduleTransactions,
    ScheduleStartWriteCheck, TYPED_LINK_CALL_TIMEOUT,
};
use fleet_engine::{CheckedDueFailure, FailureRecord};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::CallFailure;
use fleet_runtime_ports::Clock;
use futures_util::future::{BoxFuture, Either, select};
use std::{
    ops::ControlFlow,
    pin::pin,
    sync::{Arc, OnceLock, Weak},
};
use workspace_ids::MachineId;

pub(super) struct WorkerScheduleTransactions {
    grants: central_link_call_composition::ScheduleGrants,
    host: Arc<CentralStatements>,
    pending: PendingMacCalls,
    runtime: OnceLock<Weak<OrgRuntime>>,
}

impl WorkerScheduleTransactions {
    pub(super) fn new(
        grants: central_link_call_composition::ScheduleGrants,
        host: Arc<CentralStatements>,
        pending: PendingMacCalls,
    ) -> Self {
        Self {
            grants,
            host,
            pending,
            runtime: OnceLock::new(),
        }
    }

    pub(super) fn install_runtime(&self, runtime: &Arc<OrgRuntime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }
}

fn schedule_socket(state: &worker::State, machine: &MachineId) -> Option<worker::WebSocket> {
    select_schedule_socket(
        state.get_websockets_with_tag(machine.as_str()),
        socket_open,
        socket_handles_schedule_start,
    )
}

fn socket_handles_schedule_start(socket: &worker::WebSocket) -> bool {
    SocketAttachment::read(socket)
        .ok()
        .flatten()
        .is_some_and(|attachment| attachment.mac_calls.handles(MacCallKind::StartScheduleRun))
}

fn select_schedule_socket<Socket>(
    sockets: impl IntoIterator<Item = Socket>,
    open: impl Fn(&Socket) -> bool,
    capable: impl Fn(&Socket) -> bool,
) -> Option<Socket> {
    let mut capable_open = sockets
        .into_iter()
        .filter(|socket| open(socket) && capable(socket));
    let first = capable_open.next()?;
    capable_open.next().is_none().then_some(first)
}

fn is_unique_capable_socket<Socket>(
    sockets: impl IntoIterator<Item = Socket>,
    open: impl Fn(&Socket) -> bool,
    capable: impl Fn(&Socket) -> bool,
    same_socket: impl Fn(&Socket) -> bool,
) -> bool {
    select_schedule_socket(sockets, open, capable).is_some_and(|current| same_socket(&current))
}

fn is_current_schedule_socket(
    state: &worker::State,
    socket: &worker::WebSocket,
    machine: &MachineId,
) -> bool {
    let Some(physical_tag) = socket_tag(state, socket) else {
        return false;
    };
    is_unique_capable_socket(
        state.get_websockets_with_tag(machine.as_str()),
        socket_open,
        socket_handles_schedule_start,
        |candidate| socket_tag(state, candidate).is_some_and(|tag| tag == physical_tag),
    )
}

impl S4bScheduleTransactions for WorkerScheduleTransactions {
    fn reconnect(
        &self,
        command: collaboration_central_core::ReconnectSchedules,
    ) -> BoxFuture<'_, Result<(), StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            statement_store::write_direct_with_engine_alarm(
                &self.host.connection,
                AlarmPolicy::Engine(
                    self.host.state.storage(),
                    self.host.clock.clone(),
                    self.host.direct_write_decider(),
                ),
                async move |transaction| {
                    command
                        .apply(
                            &mut statement_store::WorkerExecutorLender::from_storage_executor(
                                transaction,
                            ),
                        )
                        .await
                },
            )
            .await
            .map_err(StoreFailure::from)
        }))
    }
    fn apply_due(
        &self,
        work: S4bDueWork,
    ) -> BoxFuture<'_, Result<S4bDueApplied, CheckedDueFailure>> {
        let state = self.host.state.clone();
        let grants = self.grants.clone();
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(
                &self.host.connection,
                async move |transaction| {
                    let connected = |machine: &workspace_ids::MachineId| {
                        schedule_socket(&state, machine).is_some()
                    };
                    work.apply(
                        &mut statement_store::WorkerExecutorLender::from_storage_executor(
                            transaction,
                        ),
                        &connected,
                        &grants,
                    )
                    .await
                },
            )
            .await?
            {
                ControlFlow::Continue(applied) => {
                    if let Some(session_id) = &applied.missing_live_attachment {
                        worker::console_warn!(
                            "schedule_dispatch reason=no_live_session_attachment central_session_id={}",
                            session_id.as_str()
                        );
                    }
                    Ok(applied)
                }
                ControlFlow::Break(rollback) => rollback.after_rollback(),
            }
        }))
    }

    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4bDue>,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>> {
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(
                &self.host.connection,
                async move |transaction| {
                    rejected
                        .charge(
                            &mut statement_store::WorkerExecutorLender::from_storage_executor(
                                transaction,
                            ),
                        )
                        .await
                },
            )
            .await?
            {
                ControlFlow::Continue(charged) => Ok(charged),
                ControlFlow::Break(failure) => Err(failure),
            }
        }))
    }

    fn record_start_dispatch_failed(
        &self,
        work: FailedScheduleStart,
    ) -> BoxFuture<'_, Result<(), StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            match statement_store::write_checked_due(
                &self.host.connection,
                async move |transaction| {
                    work.apply(
                        &mut statement_store::WorkerExecutorLender::from_storage_executor(
                            transaction,
                        ),
                    )
                    .await
                },
            )
            .await
            .map_err(|_| StoreFailure::Unavailable)?
            {
                ControlFlow::Continue(()) => Ok(()),
                ControlFlow::Break(failure) => Err(failure),
            }
        }))
    }

    fn schedule_start_is_owed(
        &self,
        check: ScheduleStartWriteCheck,
    ) -> BoxFuture<'_, Result<bool, StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            check
                .check(
                    &mut statement_store::WorkerExecutorLender::from_storage_executor(
                        &**self.host.connection,
                    ),
                )
                .await
        }))
    }

    fn is_machine_connected_for_schedules(&self, machine: &MachineId) -> bool {
        schedule_socket(&self.host.state, machine).is_some()
    }

    fn dispatch_run_start(
        &self,
        organization: OrganizationId,
        start: StartScheduleRun,
    ) -> BoxFuture<'_, Result<StartScheduleRunAdmission, fleet_rpc::ScheduleCallFailure>> {
        Box::pin(SendFuture::new(async move {
            let machine_id = start.machine_id.clone();
            let run_id = start.run_id.clone();
            let warn = |reason: &'static str| {
                worker::console_warn!(
                    "schedule_start_failed reason={} machine_id={} run_id={}",
                    reason,
                    machine_id.as_str(),
                    run_id.as_str()
                );
            };
            let unreachable = |reason| {
                warn(reason);
                fleet_rpc::ScheduleCallFailure::Transport(CallFailure::NeverReached)
            };
            let runtime = self
                .runtime
                .get()
                .and_then(Weak::upgrade)
                .ok_or_else(|| unreachable("runtime_unavailable"))?;
            let clock = &self.host.clock;
            let state = &self.host.state;
            let socket = schedule_socket(state, &start.machine_id)
                .ok_or_else(|| unreachable("no_capable_socket"))?;
            if start.fresh_launch.is_some()
                && SocketAttachment::read(&socket)
                    .ok()
                    .flatten()
                    .is_none_or(|s| s.mac_vocabulary < MacVocabulary::V7)
            {
                return Err(fleet_rpc::ScheduleCallFailure::UnsupportedVocabulary);
            }
            let expectation = expect_start_schedule_run_receipt(organization.clone(), &start);
            let mut request =
                MacCall::StartScheduleRun(start_schedule_run_envelope(organization.clone(), start));
            let address = MacCallAddress::from(&request);
            let deadline = clock.now().after(TYPED_LINK_CALL_TIMEOUT);
            #[cfg(feature = "test-support")]
            runtime
                .runtime()
                .pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeScheduleStartWrite)
                .await;
            let write = async {
                let _turn = runtime.runtime().take_central_turn_for_admission().await;
                if !is_current_schedule_socket(state, &socket, address.machine_id()) {
                    return Err(unreachable("socket_not_current"));
                }
                let attachment = matching_attachment(&socket, &address, &organization)
                    .inspect_err(|_| warn("attachment_mismatch"))?;
                match runtime
                    .restore_machine_in_held_turn(&attachment.authority)
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(cause)) => {
                        let _ = self.pending.close(state, &socket, cause.code(), None);
                        return Err(unreachable("restore_machine_refused"));
                    }
                    Err(_) => return Err(unreachable("restore_machine_failed")),
                }
                if let MacCall::StartScheduleRun(envelope) = &request {
                    match runtime
                        .schedule_start_is_owed_in_held_turn(&attachment.authority, &envelope.body)
                        .await
                    {
                        Ok(true) => {}
                        Ok(false) => return Err(unreachable("start_not_owed")),
                        Err(_) => return Err(unreachable("start_check_failed")),
                    }
                }
                let remaining_ms = deadline
                    .unix_millis()
                    .saturating_sub(clock.now().unix_millis());
                if remaining_ms <= 0 {
                    return Err(unreachable("admission_budget_exhausted"));
                }
                if let MacCall::StartScheduleRun(envelope) = &mut request {
                    envelope.body.reply_budget_ms =
                        Some(u32::try_from(remaining_ms).unwrap_or(u32::MAX));
                }
                let tag =
                    socket_tag(state, &socket).ok_or_else(|| unreachable("socket_tag_missing"))?;
                self.pending
                    .begin_approval_mac_call(
                        clock,
                        &socket,
                        tag,
                        Box::new(request),
                        address,
                        deadline,
                    )
                    .map_err(|failure| match failure {
                        super::workspace_pending_mac_calls::BeginMacCallError::CapacityFull => {
                            fleet_rpc::ScheduleCallFailure::CentralBusy
                        }
                        super::workspace_pending_mac_calls::BeginMacCallError::Failed(error) => {
                            error.into()
                        }
                    })
                    .inspect_err(|_| warn("begin_mac_call_failed"))
            };
            let WrittenMacCall { pending, answer } =
                match select(pin!(clock.wait_for_mac_call(deadline)), pin!(write)).await {
                    Either::Left(_) => return Err(unreachable("write_timeout")),
                    Either::Right((written, _)) => written?,
                };
            let result = match select(pin!(clock.wait_for_mac_call(deadline)), answer).await {
                Either::Right((
                    Ok(TypedCallResult::Answered {
                        reply: MacCallReply::StartScheduleRun(receipt),
                    }),
                    _,
                )) => expectation
                    .check_reply(receipt)
                    .map(|receipt| receipt.admission)
                    .map_err(|_| {
                        warn("invalid_receipt");
                        fleet_rpc::ScheduleCallFailure::Transport(CallFailure::AnswerLost)
                    }),
                Either::Left(_) => {
                    warn("reply_timeout");
                    Err(fleet_rpc::ScheduleCallFailure::Transport(
                        CallFailure::AnswerLost,
                    ))
                }
                Either::Right(_) => {
                    warn("reply_unavailable");
                    Err(fleet_rpc::ScheduleCallFailure::Transport(
                        CallFailure::AnswerLost,
                    ))
                }
            };
            drop(pending);
            result
        }))
    }

    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: collaboration_central_core::S4bScheduleCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4b_schedule_wire::ScheduleCommandReply, StoreFailure>>
    {
        Box::pin(SendFuture::new(async move {
            statement_store::write_direct_with_engine_alarm(
                &self.host.connection,
                AlarmPolicy::Engine(
                    self.host.state.storage(),
                    self.host.clock.clone(),
                    self.host.direct_write_decider(),
                ),
                async move |transaction| {
                    command
                        .apply(
                            &mut statement_store::WorkerExecutorLender::from_storage_executor(
                                transaction,
                            ),
                        )
                        .await
                },
            )
            .await
            .map_err(StoreFailure::from)
        }))
    }
}

#[cfg(test)]
#[path = "workspace_s4b_schedules_test.rs"]
mod tests;
