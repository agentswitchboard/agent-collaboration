#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Demultiplexes Central-to-Mac `MacCall` traffic across approval endings, approval notices,
//! interactive admission wakes, schedule runs, and remote session creation without blocking
//! any lane on another. Every call it takes is answered or handed on. A lane that cannot
//! take one hands it back, and it
//! is refused `UnknownCall` on the live link instead of being dropped (which would close it).
//! So is every call that arrives once the unit was asked to stop.

use central_link_protocol::{LinkCallRefusal, MacCallKind};
use switchboard_central_link::{
    link_lane::{ConnectionAttempt, IncomingMacCall, MacCallHandle, RegisteredConnection},
    mac_call_lane::MacCallFeeder,
};
use tokio::sync::watch;

pub(crate) struct MacCallDemuxFeeders {
    pub(crate) approvals: Option<MacCallFeeder>,
    pub(crate) approval_notices: Option<MacCallFeeder>,
    pub(crate) session_admission_approved: Option<MacCallFeeder>,
    pub(crate) schedules: Option<MacCallFeeder>,
    pub(crate) harness_accounts: Option<MacCallFeeder>,
    pub(crate) remote_create: Option<MacCallFeeder>,
}

impl MacCallDemuxFeeders {
    fn each(&self) -> impl Iterator<Item = &MacCallFeeder> {
        [
            &self.approvals,
            &self.approval_notices,
            &self.session_admission_approved,
            &self.schedules,
            &self.harness_accounts,
            &self.remote_create,
        ]
        .into_iter()
        .flatten()
    }

    fn open_connection(&self, connection: &ConnectionAttempt) {
        for feeder in self.each() {
            feeder.open_connection(connection.clone());
        }
    }

    fn close_connection(&self, connection: &ConnectionAttempt) {
        for feeder in self.each() {
            feeder.close_connection(connection);
        }
    }

    /// The one lane that serves `kind`, when this Mac serves it.
    fn lane_for(&self, kind: Option<MacCallKind>) -> Option<&MacCallFeeder> {
        match kind {
            Some(MacCallKind::DeliverEnding) => self.approvals.as_ref(),
            Some(MacCallKind::ApprovalNotice) => self.approval_notices.as_ref(),
            Some(MacCallKind::SessionAdmissionApproved) => self.session_admission_approved.as_ref(),
            Some(MacCallKind::StartScheduleRun) => self.schedules.as_ref(),
            Some(
                MacCallKind::ApplyMachineProfilePolicy
                | MacCallKind::BeginMachineOnboarding
                | MacCallKind::SubmitMachineOnboardingEnvelope
                | MacCallKind::CancelMachineOnboarding
                | MacCallKind::SyncWorkspaceExtensions,
            ) => self.harness_accounts.as_ref(),
            Some(
                MacCallKind::CreateSession
                | MacCallKind::ControlSession
                | MacCallKind::PromptSession
                | MacCallKind::StagePromptPart
                | MacCallKind::ReadPromptPart
                | MacCallKind::DeliverRemotePromptOutcome,
            ) => self.remote_create.as_ref(),
            None => None,
        }
    }
}

pub(crate) async fn run_mac_call_demux(
    mut registered_rx: watch::Receiver<Option<RegisteredConnection>>,
    mac_calls: MacCallHandle,
    feeders: MacCallDemuxFeeders,
    stopping: watch::Receiver<bool>,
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
                // A stopping unit keeps its link for what it still has to report, and takes
                // nothing new.
                if *stopping.borrow() {
                    let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
                } else {
                    route(&feeders, call);
                }
            }
        }
    }
}

/// Hands `call` to its lane, or settles it.
fn route(feeders: &MacCallDemuxFeeders, call: IncomingMacCall) {
    let Some(feeder) = feeders.lane_for(call.request.announceable_kind()) else {
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
        return;
    };
    if let Err(refused) = feeder.forward(call) {
        tracing::debug!("refused MacCall because its lane could not take it");
        let _ = refused.answer.refuse(LinkCallRefusal::UnknownCall);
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
