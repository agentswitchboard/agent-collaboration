//! Restore each target from its own live attachment, including after eviction.
use super::super::workspace_socket_attachment::SocketAttachment;
use super::{SessionAdmissionPush, socket_open};
use central_link_protocol::{MacCallKind, MacVocabulary};
use collaboration_central_core::{CommittedMachineChangeNotice, MachineChangeTarget};
use std::sync::{Arc, Weak};

pub(super) fn accepts_changes(attachment: &SocketAttachment) -> bool {
    attachment.mac_vocabulary >= MacVocabulary::V6
        && attachment
            .mac_calls
            .handles(MacCallKind::MachineChangeNotice)
}

impl SessionAdmissionPush {
    pub(in super::super) fn schedule_change(
        self: &Arc<Self>,
        notice: CommittedMachineChangeNotice,
    ) {
        let sockets = match &notice.target {
            MachineChangeTarget::Machine { machine_id, .. } => {
                self.state.get_websockets_with_tag(machine_id.as_str())
            }
            MachineChangeTarget::OrganizationMachines { .. } => self.state.get_websockets(),
        };
        for socket in sockets.into_iter().filter(socket_open) {
            // Person sockets have a different closed attachment schema.
            let Ok(Some(attachment)) = SocketAttachment::read(&socket) else {
                continue;
            };
            if !accepts_changes(&attachment) {
                continue;
            }
            let authority = &attachment.authority;
            let Some(call) = notice.call_for(
                authority.organization_id(),
                authority.machine_id(),
                authority.enrollment_id(),
            ) else {
                continue;
            };
            let push = self.clone();
            self.state.wait_until(async move {
                if let Some(runtime) = push.runtime.get().and_then(Weak::upgrade) {
                    push.send_on_socket(&runtime, socket, call).await;
                }
            });
        }
    }
}
