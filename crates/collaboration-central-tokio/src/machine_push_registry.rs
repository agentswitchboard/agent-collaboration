//! The latest welcomed socket owns local routing for an organization machine.
use crate::machine_call_queue::{self, MacCallReceiver, MacCallSender, PendingMacCall};
use central_link_protocol::{
    FreshCorrelationId, MacCall, MacCallAddress, MacCallKind, MacVocabulary, MachineChangeTopic,
    MachineLinkCloseCode,
};
use collaboration_central_core::{
    CommittedMachineChangeNotice, MachineChangeTarget, TYPED_LINK_CALL_TIMEOUT,
    ValidatedMachineConnection,
};
use fleet_contracts::{EnrollmentInvalidation, MachineConnectionAttachment};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::CallFailure;
use router_clock::ClockInstant;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};
use tokio::sync::{Notify, mpsc};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::{CentralSessionId, MachineId, MessageId};

type MachineKey = (OrganizationId, MachineId);

struct PushSocket {
    vocabulary: central_link_protocol::MacVocabulary,
    enrollment: EnrollmentId,
    authority: MachineConnectionAttachment,
    sender: mpsc::Sender<MessageId>,
    calls: MacCallSender,
    claim_retired: Arc<Notify>,
    backlog_ready: Arc<Notify>,
    backlog_sessions: Arc<Mutex<BTreeSet<CentralSessionId>>>,
    replaced: CancellationToken,
    authority_close: Arc<OnceLock<MachineLinkCloseCode>>,
}

#[derive(Clone, Default)]
pub(crate) struct MachinePushRegistry(
    Arc<Mutex<HashMap<MachineKey, Vec<PushSocket>>>>,
    Arc<Mutex<Option<(TaskTracker, CancellationToken)>>>,
);

fn unique_schedule_socket(sockets: &[PushSocket]) -> Option<&PushSocket> {
    let mut capable = sockets
        .iter()
        .filter(|socket| !socket.replaced.is_cancelled() && socket.calls.supports_schedule_start());
    let first = capable.next()?;
    capable.next().is_none().then_some(first)
}

impl MachinePushRegistry {
    pub(crate) fn bind_link_tasks(&self, tasks: TaskTracker, stop: CancellationToken) {
        *self.1.lock().unwrap_or_else(PoisonError::into_inner) = Some((tasks, stop));
    }

    pub(crate) fn spawn_socket_completion(
        &self,
        replaced: CancellationToken,
        completion: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        let bound = self
            .1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match bound {
            Some((tasks, stop)) => {
                tasks.spawn(async move {
                    tokio::select! {
                        biased;
                        () = stop.cancelled() => {}
                        () = replaced.cancelled() => {}
                        () = completion => {}
                    }
                });
            }
            None => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        tokio::select! {
                            biased;
                            () = replaced.cancelled() => {}
                            () = completion => {}
                        }
                    });
                }
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn register(
        &self,
        connection: &ValidatedMachineConnection,
    ) -> MachinePushRegistration {
        self.register_with_vocabulary(connection, central_link_protocol::MacVocabulary::CURRENT)
    }
    pub(crate) fn register_with_vocabulary(
        &self,
        connection: &ValidatedMachineConnection,
        vocabulary: central_link_protocol::MacVocabulary,
    ) -> MachinePushRegistration {
        let key = (
            connection.organization_id().clone(),
            connection.machine_id().clone(),
        );
        let (sender, receiver) = mpsc::channel(fleet_contracts::mail_link::WELCOME_PAGE_SIZE);
        let replaced = CancellationToken::new();
        let (calls, outbound_calls) = machine_call_queue::channel(replaced.clone());
        let authority_close = Arc::new(OnceLock::new());
        let claim_retired = Arc::new(Notify::new());
        let backlog_ready = Arc::new(Notify::new());
        let backlog_sessions = Arc::new(Mutex::new(BTreeSet::new()));
        let mut sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let active = sockets.entry(key.clone()).or_default();
        if let Some(older) = active.last() {
            older.calls.end();
        }
        active.push(PushSocket {
            vocabulary,
            enrollment: connection.enrollment_id().clone(),
            authority: connection.attachment(),
            sender: sender.clone(),
            calls,
            claim_retired: claim_retired.clone(),
            backlog_ready: backlog_ready.clone(),
            backlog_sessions: backlog_sessions.clone(),
            replaced: replaced.clone(),
            authority_close: authority_close.clone(),
        });
        MachinePushRegistration {
            registry: self.clone(),
            key,
            sender,
            replaced,
            authority_close,
            receiver,
            outbound_calls,
            claim_retired,
            backlog_ready,
            backlog_sessions,
        }
    }

    #[cfg(test)]
    pub(crate) fn register_coexisting_for_test(
        &self,
        connection: &ValidatedMachineConnection,
    ) -> MachinePushRegistration {
        // Use the production constructor in isolation so it cannot retire the other socket.
        let isolated = Self::default();
        let mut registration = isolated.register(connection);
        let socket = isolated
            .0
            .lock()
            .unwrap()
            .remove(&registration.key)
            .unwrap()
            .pop()
            .unwrap();
        self.0
            .lock()
            .unwrap()
            .entry(registration.key.clone())
            .or_default()
            .push(socket);
        registration.registry = self.clone();
        registration
    }

    pub(crate) fn lease_runs(
        &self,
    ) -> Vec<central_link_protocol::approval_rpc::ApprovalHolderTarget> {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sockets
            .iter()
            .filter_map(|((organization_id, machine_id), entries)| {
                let socket = entries.last()?;
                if socket.replaced.is_cancelled()
                    || socket.vocabulary < central_link_protocol::MacVocabulary::V7
                {
                    return None;
                }
                Some(central_link_protocol::approval_rpc::ApprovalHolderTarget {
                    organization_id: organization_id.clone(),
                    machine_id: machine_id.clone(),
                    enrollment_id: socket.enrollment.clone(),
                    router_run: socket.calls.lease_run()?,
                })
            })
            .collect()
    }

    pub(crate) fn select_approval_socket(
        &self,
        target: &central_link_protocol::approval_rpc::ApprovalHolderTarget,
    ) -> Result<
        (
            MachineConnectionAttachment,
            MacCallSender,
            CancellationToken,
        ),
        CallFailure,
    > {
        self.select_delivery_socket(
            &target.organization_id,
            &MacCallAddress::DeliverEnding(target.clone()),
        )
    }

    pub(crate) fn approval_rounds_for_machine(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Option<std::sync::Arc<central_link_call_composition::SocketApprovalRounds>> {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sockets
            .get(&(
                machine.organization_id().clone(),
                machine.machine_id().clone(),
            ))
            .and_then(|sockets| sockets.last())
            .filter(|socket| &socket.enrollment == machine.enrollment_id())
            .and_then(|socket| socket.calls.approval_rounds(None))
    }

    pub(crate) fn excluded_from_recovery_pass(
        &self,
        machine: &collaboration_central_core::ValidatedMachineConnection,
    ) -> Vec<central_link_protocol::MacCallDeliveryKey> {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sockets
            .get(&(
                machine.organization_id().clone(),
                machine.machine_id().clone(),
            ))
            .and_then(|sockets| sockets.last())
            .filter(|socket| &socket.enrollment == machine.enrollment_id())
            .map(|socket| socket.calls.excluded_from_recovery_pass())
            .unwrap_or_default()
    }

    pub(crate) fn select_delivery_socket(
        &self,
        organization: &OrganizationId,
        address: &MacCallAddress,
    ) -> Result<
        (
            MachineConnectionAttachment,
            MacCallSender,
            CancellationToken,
        ),
        CallFailure,
    > {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let machine = address.machine_id();
        sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| sockets.last())
            .filter(|socket| {
                socket
                    .calls
                    .permits(address, organization, machine, &socket.enrollment)
            })
            .map(|socket| {
                (
                    socket.authority.clone(),
                    socket.calls.clone(),
                    socket.replaced.clone(),
                )
            })
            .ok_or(CallFailure::NeverReached)
    }

    pub(crate) fn current_approval_attachment(
        &self,
        target: &central_link_protocol::approval_rpc::ApprovalHolderTarget,
        selected: &MacCallSender,
    ) -> Option<MachineConnectionAttachment> {
        self.select_approval_socket(target)
            .ok()
            .filter(|(_, current, _)| current.same_socket(selected))
            .map(|(attachment, _, _)| attachment)
    }

    pub(crate) fn session_call_socket(
        &self,
        address: &MacCallAddress,
        kind: central_link_protocol::MacCallKind,
    ) -> Result<MacCallSender, CallFailure> {
        let org = address.organization_id().ok_or(CallFailure::NeverReached)?;
        let machine = address.machine_id();
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let socket = sockets
            .get(&(org.clone(), machine.clone()))
            .and_then(|entries| entries.last())
            .filter(|socket| {
                socket
                    .calls
                    .permits(address, org, machine, &socket.enrollment)
            })
            .ok_or(CallFailure::NeverReached)?;
        if socket.vocabulary < central_link_protocol::MacVocabulary::V3
            || !socket.calls.with_delivery(|state| state.handles(kind))
        {
            return Err(CallFailure::VocabularyTooOld);
        }
        Ok(socket.calls.clone())
    }

    // Select and enqueue on the same physical socket under the registry lock.
    // The caller releases the lock before waiting for any acknowledgement.
    pub(crate) fn queue_machine_change_notice(
        &self,
        target: MachineChangeTarget,
        topic: MachineChangeTopic,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Vec<PendingMacCall> {
        let notice = CommittedMachineChangeNotice { target, topic };
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let enqueue = |socket: &PushSocket| {
            if socket.replaced.is_cancelled()
                || socket.vocabulary < MacVocabulary::V6
                || !socket
                    .calls
                    .with_delivery(|state| state.handles(MacCallKind::MachineChangeNotice))
            {
                return None;
            }
            let authority = &socket.authority;
            let call = notice.call_for(
                authority.organization_id(),
                authority.machine_id(),
                authority.enrollment_id(),
            )?;
            let address = MacCallAddress::from(&call);
            let deadline = clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
            socket
                .calls
                .enqueue(
                    FreshCorrelationId::mint_at(clock.now().unix_millis()),
                    deadline,
                    call,
                    address,
                )
                .ok()
        };
        match &notice.target {
            MachineChangeTarget::Machine {
                organization_id,
                machine_id,
                ..
            } => sockets
                .get(&(organization_id.clone(), machine_id.clone()))
                .and_then(|entries| entries.last())
                .and_then(enqueue)
                .into_iter()
                .collect(),
            MachineChangeTarget::OrganizationMachines { organization_id } => sockets
                .iter()
                .filter(|((org, _), _)| org == organization_id)
                .filter_map(|(_, entries)| entries.last().and_then(enqueue))
                .collect(),
        }
    }

    pub(crate) fn queue_call(
        &self,
        organization: &OrganizationId,
        correlation: FreshCorrelationId,
        request: MacCall,
        address: MacCallAddress,
        deadline: ClockInstant,
    ) -> Result<PendingMacCall, CallFailure> {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let organization = address.organization_id().unwrap_or(organization);
        let machine = address.machine_id();
        let socket = sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| sockets.last())
            .filter(|socket| {
                socket
                    .calls
                    .permits(&address, organization, machine, &socket.enrollment)
            })
            .ok_or(CallFailure::NeverReached)?;
        if matches!(request, MacCall::SessionAdmissionApproved(_))
            && socket.vocabulary >= MacVocabulary::V6
            && socket
                .calls
                .with_delivery(|state| state.handles(MacCallKind::MachineChangeNotice))
        {
            return Err(CallFailure::NeverReached);
        }
        if request.requires_v3() && socket.vocabulary < central_link_protocol::MacVocabulary::V3 {
            return Err(CallFailure::VocabularyTooOld);
        }
        socket
            .calls
            .enqueue(correlation, deadline, request, address)
    }

    pub(crate) fn invalidate_enrollment(
        &self,
        organization: &OrganizationId,
        invalidation: &EnrollmentInvalidation,
    ) {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (organization.clone(), invalidation.machine_id.clone());
        if let Some(registered) = sockets.get(&key) {
            for socket in registered
                .iter()
                .filter(|socket| socket.enrollment == invalidation.enrollment_id)
            {
                let _ = socket.authority_close.set(invalidation.cause);
                socket.calls.end();
            }
        }
    }

    /// Whether the organization machine's latest socket is live and not being replaced.
    pub(crate) fn is_connected(&self, organization: &OrganizationId, machine: &MachineId) -> bool {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| sockets.last())
            .is_some_and(|socket| !socket.replaced.is_cancelled())
    }

    pub(crate) fn supports_schedule_start(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
    ) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| unique_schedule_socket(sockets))
            .is_some()
    }

    pub(crate) fn queue_schedule_call(
        &self,
        organization: &OrganizationId,
        correlation: FreshCorrelationId,
        request: MacCall,
        address: MacCallAddress,
        deadline: ClockInstant,
    ) -> Result<PendingMacCall, fleet_rpc::ScheduleCallFailure> {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let machine = address.machine_id();
        let socket = sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| unique_schedule_socket(sockets))
            .filter(|socket| {
                socket
                    .calls
                    .permits(&address, organization, machine, &socket.enrollment)
            })
            .ok_or(CallFailure::NeverReached)?;
        if socket.vocabulary < MacVocabulary::V8
            && matches!(&request,MacCall::StartScheduleRun(r) if r.body.fresh_launch.is_some())
        {
            return Err(fleet_rpc::ScheduleCallFailure::UnsupportedVocabulary);
        }
        socket
            .calls
            .enqueue_schedule(correlation, deadline, request, address)
    }

    pub(crate) fn target_enrollment_for_create(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
    ) -> Result<
        (EnrollmentId, central_link_protocol::MacVocabulary),
        collaboration_central_core::RemoteCreateTransportError,
    > {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(socket) = sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| sockets.last())
            .filter(|socket| !socket.replaced.is_cancelled())
        else {
            return Err(collaboration_central_core::RemoteCreateTransportError::MachineOffline);
        };
        if !socket.calls.supports_create_session() {
            return Err(
                collaboration_central_core::RemoteCreateTransportError::MachineDoesNotHandleCreate,
            );
        }
        Ok((socket.enrollment.clone(), socket.vocabulary))
    }

    pub(crate) fn mail_claim_retired(&self, organization: &OrganizationId, machine: MachineId) {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = sockets
            .get(&(organization.clone(), machine))
            .and_then(|sockets| sockets.last())
        {
            socket.claim_retired.notify_one();
        }
    }

    pub(crate) fn mail_backlog_ready(
        &self,
        organization: &OrganizationId,
        backlog: collaboration_central_core::MovedSessionBacklog,
    ) {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = sockets
            .get(&(organization.clone(), backlog.machine_id))
            .and_then(|sockets| sockets.last())
            && !socket.replaced.is_cancelled()
        {
            socket
                .backlog_sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(backlog.central_session_id);
            socket.backlog_ready.notify_one();
        }
    }

    pub(crate) fn offer(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        message: MessageId,
    ) {
        let sockets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = sockets
            .get(&(organization.clone(), machine.clone()))
            .and_then(|sockets| sockets.last())
            && !socket.replaced.is_cancelled()
            && let Err(mpsc::error::TrySendError::Full(_)) = socket.sender.try_send(message)
        {
            // Reconnect can recover the durable queued rows after a backed-up socket closes.
            socket.calls.end();
        }
    }
}

pub(crate) struct MachinePushRegistration {
    registry: MachinePushRegistry,
    key: MachineKey,
    sender: mpsc::Sender<MessageId>,
    pub(crate) replaced: CancellationToken,
    pub(crate) authority_close: Arc<OnceLock<MachineLinkCloseCode>>,
    pub(crate) receiver: mpsc::Receiver<MessageId>,
    pub(crate) outbound_calls: MacCallReceiver,
    pub(crate) claim_retired: Arc<Notify>,
    pub(crate) backlog_ready: Arc<Notify>,
    backlog_sessions: Arc<Mutex<BTreeSet<CentralSessionId>>>,
}

impl MachinePushRegistration {
    pub(crate) fn take_backlog_sessions(&self) -> Vec<CentralSessionId> {
        let mut sessions = self
            .backlog_sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *sessions).into_iter().collect()
    }
    pub(crate) fn update_authority(&self, connection: &ValidatedMachineConnection) {
        let mut registry = self
            .registry
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = registry.get_mut(&self.key).and_then(|sockets| {
            sockets
                .iter_mut()
                .find(|socket| socket.sender.same_channel(&self.sender))
        }) {
            socket.authority = connection.attachment();
        }
    }
}

impl Drop for MachinePushRegistration {
    fn drop(&mut self) {
        let mut sockets = self
            .registry
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(registered) = sockets.get_mut(&self.key) {
            registered.retain(|socket| !socket.sender.same_channel(&self.sender));
            if registered.is_empty() {
                sockets.remove(&self.key);
            }
        }
    }
}
