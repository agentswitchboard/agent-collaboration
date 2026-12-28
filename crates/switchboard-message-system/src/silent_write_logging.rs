#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Logs silent (`notify_sender = 0`) outbox refusals, cutoff endings, and delivery notices at
//! the message-system boundary so `switchboard-message-custody` stays free of `tracing`.

use std::sync::Arc;
use switchboard_machine_core_store::OutboxWriteTarget;
use switchboard_message_custody::{
    custody_task::{CustodyEventSink, CustodyTaskEvent},
    outcome_digest::{SilentWriteReport, silent_write_reports},
};
use workspace_model::Caller;

/// Wraps a [`CustodyEventSink`] and writes one warning line for each silent write that was
/// refused, ended at cutoff, or received a delivery notice.
pub(crate) struct SilentWriteLogSink {
    inner: Arc<dyn CustodyEventSink>,
}

impl SilentWriteLogSink {
    pub(crate) fn wrap(inner: Arc<dyn CustodyEventSink>) -> Arc<dyn CustodyEventSink> {
        Arc::new(Self { inner })
    }
}

impl CustodyEventSink for SilentWriteLogSink {
    fn record_event(&self, event: CustodyTaskEvent) {
        if let CustodyTaskEvent::Flush(report) = &event {
            for silent in silent_write_reports(report) {
                match silent {
                    SilentWriteReport::Refused {
                        helper,
                        parent,
                        request_id,
                        reason,
                    } => {
                        tracing::warn!(
                            helper = %caller_label(&helper),
                            parent = %target_label(parent.as_ref()),
                            %request_id,
                            ?reason,
                            "router-authored outbox message refused"
                        );
                    }
                    SilentWriteReport::Ended {
                        helper,
                        parent,
                        request_id,
                        reason,
                    } => {
                        tracing::warn!(
                            helper = %caller_label(&helper),
                            parent = %target_label(Some(&parent)),
                            %request_id,
                            ?reason,
                            "router-authored outbox message ended without delivery"
                        );
                    }
                    SilentWriteReport::DeliveryNotice {
                        helper,
                        request_id,
                        outcome,
                    } => {
                        tracing::warn!(
                            helper = %caller_label(&helper),
                            %request_id,
                            ?outcome,
                            "router-authored outbox message delivery notice"
                        );
                    }
                }
            }
        }
        self.inner.record_event(event);
    }
}

fn caller_label(caller: &Caller) -> String {
    match caller {
        Caller::Session(session) => {
            format!("{}/{}", session.machine_id, session.session_id.as_str())
        }
        Caller::Person {
            machine_id,
            person_id,
        } => format!("{machine_id}/person:{person_id}"),
    }
}

fn target_label(target: Option<&OutboxWriteTarget>) -> String {
    match target {
        Some(OutboxWriteTarget::Session { to }) => {
            format!("{}/{}", to.machine_id, to.session_id.as_str())
        }
        Some(OutboxWriteTarget::Thread { thread_id, .. }) => format!("thread:{thread_id}"),
        None => "unknown".to_owned(),
    }
}
