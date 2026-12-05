#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Demultiplexes Central-to-Mac `MacCall` traffic across approval endings, schedule runs,
//! and remote session creation without blocking any lane on another.

use central_link_protocol::{LinkCallRefusal, MacCallKind};
use switchboard_central_link::{
    link_lane::{ConnectionAttempt, MacCallHandle, RegisteredConnection},
    mac_call_lane::MacCallFeeder,
};
use tokio::sync::watch;

pub(crate) struct MacCallDemuxFeeders {
    pub(crate) approvals: Option<MacCallFeeder>,
    pub(crate) schedules: Option<MacCallFeeder>,
    pub(crate) remote_create: Option<MacCallFeeder>,
}

impl MacCallDemuxFeeders {
    fn open_connection(&self, connection: &ConnectionAttempt) {
        if let Some(feeder) = &self.approvals {
            feeder.open_connection(connection.clone());
        }
        if let Some(feeder) = &self.schedules {
            feeder.open_connection(connection.clone());
        }
        if let Some(feeder) = &self.remote_create {
            feeder.open_connection(connection.clone());
        }
    }

    fn close_connection(&self, connection: &ConnectionAttempt) {
        if let Some(feeder) = &self.approvals {
            feeder.close_connection(connection);
        }
        if let Some(feeder) = &self.schedules {
            feeder.close_connection(connection);
        }
        if let Some(feeder) = &self.remote_create {
            feeder.close_connection(connection);
        }
    }
}

pub(crate) async fn run_mac_call_demux(
    mut registered_rx: watch::Receiver<Option<RegisteredConnection>>,
    mac_calls: MacCallHandle,
    feeders: MacCallDemuxFeeders,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut active_physical: Option<ConnectionAttempt> = None;
    sync_connection(
        registered_rx.borrow_and_update().clone(),
        &feeders,
        &mut active_physical,
    );

    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopped| *stopped) => {
                if let Some(prev) = active_physical.take() {
                    feeders.close_connection(&prev);
                }
                return;
            }
            changed = registered_rx.changed() => {
                if changed.is_err() {
                    if let Some(prev) = active_physical.take() {
                        feeders.close_connection(&prev);
                    }
                    return;
                }
                sync_connection(
                    registered_rx.borrow_and_update().clone(),
                    &feeders,
                    &mut active_physical,
                );
            }
            incoming = mac_calls.next_call() => {
                let Some(call) = incoming else {
                    if let Some(prev) = active_physical.take() {
                        feeders.close_connection(&prev);
                    }
                    return;
                };
                let target_feeder = match call.request.announceable_kind() {
                    Some(MacCallKind::DeliverEnding) => feeders.approvals.as_ref(),
                    Some(MacCallKind::StartScheduleRun) => feeders.schedules.as_ref(),
                    Some(MacCallKind::CreateSession) => feeders.remote_create.as_ref(),
                    Some(MacCallKind::ApprovalNotice) | None => None,
                };
                match target_feeder {
                    Some(feeder) => {
                        if !feeder.forward(call) {
                            tracing::debug!("dropped MacCall because downstream feeder closed");
                        }
                    }
                    None => {
                        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
                    }
                }
            }
        }
    }
}

fn sync_connection(
    snapshot: Option<RegisteredConnection>,
    feeders: &MacCallDemuxFeeders,
    active_physical: &mut Option<ConnectionAttempt>,
) {
    match snapshot {
        Some(registered) => {
            let physical = registered.admitted().connection.clone();
            if active_physical.as_ref() == Some(&physical) {
                return;
            }
            if let Some(prev) = active_physical.take() {
                feeders.close_connection(&prev);
            }
            feeders.open_connection(&physical);
            *active_physical = Some(physical);
        }
        None => {
            if let Some(prev) = active_physical.take() {
                feeders.close_connection(&prev);
            }
        }
    }
}
