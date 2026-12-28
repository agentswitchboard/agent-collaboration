#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Workerd Durable Object `RemoteCreateMacTransport` over live Machine WebSockets.

use super::workspace_pending_mac_calls::{PendingMacCalls, WrittenMacCall};
use super::workspace_socket_attachment::{
    SocketAttachment, is_current_socket, socket_open, socket_tag,
};
use super::workspace_typed_link::matching_attachment;
use super::{CentralStatements, OrgRuntime, SendFuture};
use central_link_protocol::{
    MacCallAddress, MacCallReply, MacLinkRpc, TypedCallResult,
    session_create_rpc::{CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionRpc},
};
use collaboration_central_core::{
    REMOTE_CREATE_CALL_TIMEOUT, RemoteCreateExecuteFuture, RemoteCreateLookupFuture,
    RemoteCreateMacTransport, RemoteCreateTransportError,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::{CallFailure, Envelope};
use fleet_runtime_ports::Clock;
use futures_util::future::{Either, select};
use std::{
    pin::pin,
    sync::{Arc, OnceLock, Weak},
};
use workspace_ids::MachineId;

pub(super) struct WorkerRemoteCreateTransport {
    host: Arc<CentralStatements>,
    pending: PendingMacCalls,
    runtime: OnceLock<Weak<OrgRuntime>>,
}

impl WorkerRemoteCreateTransport {
    pub(super) fn new(host: Arc<CentralStatements>, pending: PendingMacCalls) -> Self {
        Self {
            host,
            pending,
            runtime: OnceLock::new(),
        }
    }

    pub(super) fn install_runtime(&self, runtime: &Arc<OrgRuntime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }
}

fn find_create_socket(
    state: &worker::State,
    organization: &OrganizationId,
    machine: &MachineId,
) -> Result<
    (
        worker::WebSocket,
        EnrollmentId,
        central_link_protocol::MacVocabulary,
    ),
    RemoteCreateTransportError,
> {
    let mut found_without_capability = false;
    for socket in state
        .get_websockets_with_tag(machine.as_str())
        .into_iter()
        .filter(socket_open)
    {
        let Ok(Some(attachment)) = SocketAttachment::read(&socket) else {
            continue;
        };
        if attachment.authority.organization_id() != organization
            || attachment.authority.machine_id() != machine
        {
            continue;
        }
        if attachment
            .mac_calls
            .handles(central_link_protocol::MacCallKind::CreateSession)
        {
            return Ok((
                socket,
                attachment.authority.enrollment_id().clone(),
                attachment.mac_vocabulary,
            ));
        }
        found_without_capability = true;
    }
    if found_without_capability {
        Err(RemoteCreateTransportError::MachineDoesNotHandleCreate)
    } else {
        Err(RemoteCreateTransportError::MachineOffline)
    }
}

impl RemoteCreateMacTransport for WorkerRemoteCreateTransport {
    fn execute_session_call(
        &self,
        call: central_link_protocol::MacCall,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<MacCallReply, CallFailure>> + Send + '_>>
    {
        use central_link_protocol::{
            MacCall, MacVocabulary,
            session_remote_ops_rpc::{ControlSessionReply, ControlSessionScope},
        };
        Box::pin(SendFuture::new(async move {
            let runtime = self
                .runtime
                .get()
                .and_then(Weak::upgrade)
                .ok_or(CallFailure::NeverReached)?;
            let clock = &self.host.clock;
            let state = &self.host.state;
            let address = MacCallAddress::from(&call);
            let organization = address.organization_id().ok_or(CallFailure::NeverReached)?;
            let machine = address.machine_id();
            let socket = state
                .get_websockets_with_tag(machine.as_str())
                .into_iter()
                .find(|socket| socket_open(socket) && is_current_socket(state, socket, machine))
                .ok_or(CallFailure::NeverReached)?;
            let mut single = None;
            let mut full = None;
            let mut retries = 0;
            let mut first = true;
            loop {
                let deadline = clock.now().after(REMOTE_CREATE_CALL_TIMEOUT);
                let write = async {
                    let _turn = runtime.runtime().take_central_turn_for_admission().await;
                    if !is_current_socket(state, &socket, machine) {
                        return Err(CallFailure::NeverReached);
                    }
                    let authority = matching_attachment(&socket, &address, organization)?.authority;
                    if !matches!(
                        runtime.restore_machine_in_held_turn(&authority).await,
                        Ok(Ok(_))
                    ) {
                        return Err(CallFailure::NeverReached);
                    }
                    let mut current = matching_attachment(&socket, &address, organization)?;
                    if current.authority != authority || !is_current_socket(state, &socket, machine)
                    {
                        return Err(CallFailure::NeverReached);
                    }
                    if current.mac_vocabulary < MacVocabulary::V3
                        || current.mac_calls.check_request(&call).is_err()
                    {
                        return Err(CallFailure::VocabularyTooOld);
                    }
                    if first && let MacCall::ControlSession(control) = &call {
                        match control.body.scope {
                            ControlSessionScope::Single { .. } => {
                                single = Some(current.mac_calls.mark_control_sync_pending());
                                current
                                    .save(&socket)
                                    .map_err(|_| CallFailure::NeverReached)?;
                                retries = 2;
                            }
                            ControlSessionScope::FullSync {} => {
                                full = Some(
                                    current
                                        .mac_calls
                                        .pending_control_sync_epoch()
                                        .ok_or(CallFailure::NeverReached)?,
                                );
                            }
                        }
                    }
                    first = false;
                    let tag = socket_tag(state, &socket).ok_or(CallFailure::NeverReached)?;
                    self.pending.begin_mac_call(
                        clock,
                        &socket,
                        tag,
                        Box::new(call.clone()),
                        address.clone(),
                        deadline,
                    )
                };
                let response =
                    match select(pin!(clock.wait_for_mac_call(deadline)), pin!(write)).await {
                        Either::Left(_) => Err(CallFailure::NeverReached),
                        Either::Right((Ok(written), _)) => {
                            written.wait_for_authorized_reply(clock).await
                        }
                        Either::Right((Err(error), _)) => Err(error),
                    };
                match response {
                    Ok(TypedCallResult::Answered { reply }) => {
                        if let MacCallReply::ControlSession(answer) = &reply {
                            if matches!(answer.body, ControlSessionReply::Synced {}) {
                                let mut current =
                                    matching_attachment(&socket, &address, organization)?;
                                if let Some((epoch, clean)) = single {
                                    current
                                        .mac_calls
                                        .mark_single_control_sync_clean_if_epoch(epoch, clean);
                                }
                                if let Some(epoch) = full {
                                    current
                                        .mac_calls
                                        .mark_full_control_sync_clean_if_epoch(epoch);
                                }
                                current.save(&socket).map_err(|_| CallFailure::AnswerLost)?;
                            } else if retries > 0 {
                                retries -= 1;
                                continue;
                            }
                        }
                        return Ok(reply);
                    }
                    Ok(TypedCallResult::Refused { .. }) => return Err(CallFailure::NeverReached),
                    Err(error) if retries == 0 || error == CallFailure::VocabularyTooOld => {
                        return Err(error);
                    }
                    Err(_) => {
                        retries -= 1;
                    }
                }
            }
        }))
    }

    fn target_enrollment_for_create<'call>(
        &'call self,
        organization_id: &'call OrganizationId,
        target_machine_id: &'call MachineId,
    ) -> RemoteCreateLookupFuture<'call> {
        Box::pin(SendFuture::new(async move {
            find_create_socket(&self.host.state, organization_id, target_machine_id)
                .map(|(_, enrollment_id, vocabulary)| (enrollment_id, vocabulary))
        }))
    }

    fn execute_create_session<'call>(
        &'call self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> RemoteCreateExecuteFuture<'call> {
        Box::pin(SendFuture::new(async move {
            let runtime = self
                .runtime
                .get()
                .and_then(Weak::upgrade)
                .ok_or(RemoteCreateTransportError::MachineOffline)?;
            let clock = &self.host.clock;
            let state = &self.host.state;
            let (socket, _, _) =
                find_create_socket(state, &target.organization_id, &target.machine_id)?;
            let call = ExecuteCreateSessionRpc::request(Envelope {
                target: target.clone(),
                body: request,
            });
            let address = MacCallAddress::from(&call);
            let deadline = clock.now().after(REMOTE_CREATE_CALL_TIMEOUT);
            let write = async {
                let _turn = runtime.runtime().take_central_turn_for_admission().await;
                if !is_current_socket(state, &socket, address.machine_id()) {
                    return Err(CallFailure::NeverReached);
                }
                let attachment = matching_attachment(&socket, &address, &target.organization_id)?;
                match runtime
                    .restore_machine_in_held_turn(&attachment.authority)
                    .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(cause)) => {
                        let _ = self.pending.close(state, &socket, cause.code(), None);
                        return Err(CallFailure::NeverReached);
                    }
                    Err(_) => return Err(CallFailure::NeverReached),
                }
                if clock.now().unix_millis() >= deadline.unix_millis() {
                    return Err(CallFailure::NeverReached);
                }
                let tag = socket_tag(state, &socket).ok_or(CallFailure::NeverReached)?;
                self.pending
                    .begin_mac_call(clock, &socket, tag, Box::new(call), address, deadline)
            };
            let WrittenMacCall { pending, answer } =
                match select(pin!(clock.wait_for_mac_call(deadline)), pin!(write)).await {
                    Either::Left(_) => return Err(RemoteCreateTransportError::MachineOffline),
                    Either::Right((written, _)) => written.map_err(|error| match error {
                        CallFailure::VocabularyTooOld => {
                            RemoteCreateTransportError::TargetRequiresUpdate
                        }
                        CallFailure::NeverReached => RemoteCreateTransportError::MachineOffline,
                        CallFailure::AnswerLost => RemoteCreateTransportError::CallFailed(
                            "createSession write failed: answer lost".to_owned(),
                        ),
                    })?,
                };
            let result = match select(pin!(clock.wait_for_mac_call(deadline)), answer).await {
                Either::Right((
                    Ok(TypedCallResult::Answered {
                        reply: MacCallReply::CreateSession(envelope),
                    }),
                    _,
                )) if envelope.target == target => Ok(envelope.body),
                Either::Right((Ok(TypedCallResult::Refused { reason }), _)) => {
                    Err(RemoteCreateTransportError::CallFailed(format!(
                        "target Mac refused createSession: {reason:?}"
                    )))
                }
                Either::Left(_) | Either::Right(_) => Err(RemoteCreateTransportError::CallFailed(
                    "createSession timed out or answer lost".to_owned(),
                )),
            };
            drop(pending);
            result
        }))
    }
}
