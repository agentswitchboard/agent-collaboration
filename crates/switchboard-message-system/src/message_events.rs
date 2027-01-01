#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host-supplied delivery ports for a message system.

use crate::{
    SessionAdmissionApprovedPort, approval_link::ApprovalLinkBridge,
    approval_notice_driver::ApprovalNoticeDeliveryPort,
    remote_create_port::RemoteCreateExecutionPort, schedule_run_port::ScheduleRunExecutionPort,
};
use std::sync::Arc;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_machine_enrollment::MachineId;
use switchboard_message_custody::{
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    handover_notice::ManagedNoticePort,
    session_proof::RequestSessionProofProvider,
    wake_handover::WakeDeliveryPort,
};

type ManagedNoticeForMachine = dyn Fn(&MachineId) -> Arc<dyn ManagedNoticePort> + Send + Sync;
type WakeDeliveryForMachine = dyn Fn(&MachineId) -> Arc<dyn WakeDeliveryPort> + Send + Sync;

/// The Host supplies operator events and a managed notice port factory.
pub struct MessageSystemEvents {
    pub(crate) outbox_store:
        Option<Arc<tokio::sync::Mutex<switchboard_machine_core_store::MachineLocalStore>>>,
    pub(crate) custody: Arc<dyn CustodyEventSink>,
    /// The receiver of Central's ticket authority feed (`sessions/DEL-23`). Every generation's
    /// link subscribes on each connection and fences the sink on each loss.
    pub(crate) ticket_authority: Arc<dyn TicketAuthoritySink>,
    pub(crate) notice_for_machine: Option<Box<ManagedNoticeForMachine>>,
    pub(crate) wake_delivery: Option<Box<WakeDeliveryForMachine>>,
    pub(crate) session_proofs: Option<Arc<dyn RequestSessionProofProvider>>,
    pub(crate) schedule_executor: Option<Arc<dyn ScheduleRunExecutionPort>>,
    pub(crate) approval_link: Option<ApprovalLinkBridge>,
    pub(crate) remote_create_executor: Option<Arc<dyn RemoteCreateExecutionPort>>,
    pub(crate) approval_notice_delivery: Option<Arc<dyn ApprovalNoticeDeliveryPort>>,
    pub(crate) session_admission_approved: Option<Arc<dyn SessionAdmissionApprovedPort>>,
    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) status_publication_hold: Option<crate::status::StatusPublicationHold>,
}

impl MessageSystemEvents {
    #[must_use]
    pub fn new(
        custody: Arc<dyn CustodyEventSink>,
        ticket_authority: Arc<dyn TicketAuthoritySink>,
    ) -> Self {
        Self {
            outbox_store: None,
            custody,
            ticket_authority,
            notice_for_machine: None,
            wake_delivery: None,
            session_proofs: None,
            schedule_executor: None,
            approval_link: None,
            remote_create_executor: None,
            approval_notice_delivery: None,
            session_admission_approved: None,
            #[cfg(all(feature = "test-support", debug_assertions))]
            status_publication_hold: None,
        }
    }

    #[must_use]
    pub fn with_outbox_store(
        mut self,
        store: Arc<tokio::sync::Mutex<switchboard_machine_core_store::MachineLocalStore>>,
    ) -> Self {
        self.outbox_store = Some(store);
        self
    }
    /// Replaces the ticket authority feed sink every generation's link subscribes for.
    #[must_use]
    pub fn with_ticket_authority(mut self, sink: Arc<dyn TicketAuthoritySink>) -> Self {
        self.ticket_authority = sink;
        self
    }

    #[must_use]
    pub fn with_request_session_proofs(
        mut self,
        provider: Arc<dyn RequestSessionProofProvider>,
    ) -> Self {
        self.session_proofs = Some(provider);
        self
    }

    #[must_use]
    pub fn with_managed_notice(
        mut self,
        notice_for_machine: impl Fn(&MachineId) -> Arc<dyn ManagedNoticePort> + Send + Sync + 'static,
    ) -> Self {
        self.notice_for_machine = Some(Box::new(notice_for_machine));
        self
    }

    /// Install the Host's delivery port on each generation of the message unit.
    #[must_use]
    pub fn with_wake_delivery_port(self, port: Arc<dyn WakeDeliveryPort>) -> Self {
        self.with_wake_delivery(move |_| port.clone())
    }

    #[must_use]
    pub fn with_wake_delivery(
        mut self,
        wake_for_machine: impl Fn(&MachineId) -> Arc<dyn WakeDeliveryPort> + Send + Sync + 'static,
    ) -> Self {
        self.wake_delivery = Some(Box::new(wake_for_machine));
        self
    }
    #[must_use]
    pub fn with_schedule_run_executor(
        mut self,
        executor: Arc<dyn ScheduleRunExecutionPort>,
    ) -> Self {
        self.schedule_executor = Some(executor);
        self
    }

    /// Connect Mac approval custody to each generation's live DEL-13 Central link.
    #[must_use]
    pub fn with_approval_link(mut self, bridge: ApprovalLinkBridge) -> Self {
        self.approval_link = Some(bridge);
        self
    }

    /// Connect remote session creation (`CallMac(CreateSession)`) to each generation's live link.
    #[must_use]
    pub fn with_remote_create_executor(
        mut self,
        executor: Arc<dyn RemoteCreateExecutionPort>,
    ) -> Self {
        self.remote_create_executor = Some(executor);
        self
    }

    /// Serve Central's `ApprovalNotice` calls on each generation's link: the Mac announces the
    /// kind and hands each fenced notice to `port` (`approvals/R51`).
    #[must_use]
    pub fn with_approval_notice_delivery(
        mut self,
        port: Arc<dyn ApprovalNoticeDeliveryPort>,
    ) -> Self {
        self.approval_notice_delivery = Some(port);
        self
    }

    /// Announce approval wake support and forward fenced calls to the local claimer.
    #[must_use]
    pub fn with_session_admission_approved(
        mut self,
        port: Arc<dyn SessionAdmissionApprovedPort>,
    ) -> Self {
        self.session_admission_approved = Some(port);
        self
    }
}

/// Reports custody failures without exposing raw record keys.
pub struct CustodyEventLog;

impl CustodyEventSink for CustodyEventLog {
    fn record_event(&self, event: CustodyTaskEvent) {
        match event {
            CustodyTaskEvent::Flush(report) if !report.issues.is_empty() => {
                for issue in &report.issues {
                    tracing::warn!(count=report.issues.len(), %issue, "Mac message custody flush issue");
                }
            }
            CustodyTaskEvent::Failed(error) => {
                tracing::error!(%error, "Mac message custody task failed")
            }
            CustodyTaskEvent::Operator(event) => {
                use switchboard_message_custody::custody_operator::CustodyOperatorEvent as Operator;
                match event {
                    Operator::LinkFaulted { connection, cause } => tracing::warn!(
                        event = "link_faulted",
                        ?connection,
                        ?cause,
                        "Mac message custody link fault"
                    ),
                    Operator::CorruptInboxRow(row) => tracing::warn!(
                        event = "corrupt_inbox_row",
                        field = row.field,
                        "Mac message custody found an unreadable inbox row"
                    ),
                    Operator::CorruptOutboxRow(row) => tracing::warn!(
                        event = "corrupt_outbox_row",
                        field = row.field,
                        "Mac message custody found an unreadable outbox row"
                    ),
                    Operator::CorruptOutboxPoint { field, .. } => tracing::warn!(
                        event = "corrupt_outbox_point",
                        field,
                        "Mac message custody found an unreadable outbox entry"
                    ),
                    Operator::UntouchedBatchFault(cause) => tracing::warn!(
                        event = "untouched_batch",
                        ?cause,
                        "Mac message custody batch was not sent"
                    ),
                    Operator::TerminalProbeReapDeferred { process_id } => tracing::warn!(
                        event = "terminal_probe_reap_deferred",
                        process_id,
                        "Mac message custody deferred probe cleanup"
                    ),
                }
            }
            CustodyTaskEvent::Flush(_) | CustodyTaskEvent::Receipt(_) => {}
        }
    }
}
