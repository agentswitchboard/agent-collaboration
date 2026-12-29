//! Best-effort post-commit wake for the exact enrollment on a live machine link.
use super::{
    OrgRuntime,
    workspace_pending_mac_calls::{PendingMacCalls, WrittenMacCall},
    workspace_socket_attachment::{is_current_socket, socket_open, socket_tag},
    workspace_typed_link::matching_attachment,
};
use crate::worker_clock::WorkspaceClock;
use central_link_protocol::{MacCallAddress, MacCallKind};
use collaboration_central_core::{CommittedSessionAdmissionApproval, TYPED_LINK_CALL_TIMEOUT};
use fleet_rpc::CallFailure;
use fleet_runtime_ports::Clock;
use futures_util::future::{Either, select};
use std::{
    pin::pin,
    sync::{Arc, OnceLock, Weak},
};
use worker::{State, send::SendWrapper};

#[path = "workspace_machine_change_push.rs"]
mod machine_change;

pub(super) struct SessionAdmissionPush {
    state: Arc<SendWrapper<State>>,
    clock: WorkspaceClock,
    pending: PendingMacCalls,
    runtime: OnceLock<Weak<OrgRuntime>>,
}

impl SessionAdmissionPush {
    pub(super) fn new(
        state: Arc<SendWrapper<State>>,
        clock: WorkspaceClock,
        pending: PendingMacCalls,
    ) -> Self {
        Self {
            state,
            clock,
            pending,
            runtime: OnceLock::new(),
        }
    }

    pub(super) fn install_runtime(&self, runtime: &Arc<OrgRuntime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }

    pub(super) fn schedule(self: &Arc<Self>, approval: CommittedSessionAdmissionApproval) {
        let push = self.clone();
        self.state.wait_until(async move {
            push.send(approval).await;
        });
    }

    async fn send(&self, approval: CommittedSessionAdmissionApproval) {
        let Some(runtime) = self.runtime.get().and_then(Weak::upgrade) else {
            return;
        };
        let organization = approval.organization_id.clone();
        let call = approval.into_mac_call();
        let address = MacCallAddress::from(&call);
        let Some(socket) = self
            .state
            .get_websockets_with_tag(address.machine_id().as_str())
            .into_iter()
            .filter(socket_open)
            .find(|socket| {
                matching_attachment(socket, &address, &organization).is_ok_and(|attachment| {
                    attachment
                        .mac_calls
                        .handles(MacCallKind::SessionAdmissionApproved)
                        && !machine_change::accepts_changes(&attachment)
                })
            })
        else {
            return;
        };
        self.send_on_socket(&runtime, socket, call).await;
    }

    async fn send_on_socket(
        &self,
        runtime: &OrgRuntime,
        socket: worker::WebSocket,
        call: central_link_protocol::MacCall,
    ) {
        let address = MacCallAddress::from(&call);
        let Some(organization) = address.organization_id().cloned() else {
            return;
        };
        let deadline = self.clock.now().after(TYPED_LINK_CALL_TIMEOUT);
        let write = async {
            let _turn = runtime.runtime().take_central_turn_for_admission().await;
            if !is_current_socket(&self.state, &socket, address.machine_id()) {
                return Err(CallFailure::NeverReached);
            }
            matching_attachment(&socket, &address, &organization)?;
            let tag = socket_tag(&self.state, &socket).ok_or(CallFailure::NeverReached)?;
            self.pending.begin_mac_call(
                &self.clock,
                &socket,
                tag,
                Box::new(call),
                address,
                deadline,
            )
        };
        let timeout = pin!(self.clock.wait_for_mac_call(deadline));
        if let Either::Right((Ok(WrittenMacCall { pending, answer }), timeout)) =
            select(timeout, pin!(write)).await
        {
            // The write future released the organization turn before this wait.
            let _ = select(answer, timeout).await;
            drop(pending);
        }
    }
}
