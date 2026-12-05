#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Host-supplied executor for incoming Central `CallMac(CreateSession)` requests.

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::ScheduleRunTarget,
    session_create_rpc::{CreateSessionTarget, ExecuteCreateSession, ExecuteCreateSessionReply},
};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use switchboard_central_link::link_lane::{IncomingMacCall, MacCallHandle};
use tokio::sync::watch;

/// Host-implemented executor that starts an admitted local ACP session for one
/// Central-authorized `CallMac(CreateSession)`.
pub trait RemoteCreateExecutionPort: Send + Sync {
    fn execute_create_session(
        &self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> BoxFuture<'static, ExecuteCreateSessionReply>;
}

/// Receives incoming `MacCall::CreateSession` calls and dispatches each onto its own
/// task so session startup and `RegisterFleetSession` never block other `CallMac` traffic.
pub(crate) async fn run_remote_create_calls(
    mac_calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn RemoteCreateExecutionPort>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopped| *stopped) => return,
            incoming = mac_calls.next_call() => {
                let Some(call) = incoming else {
                    return;
                };
                dispatch_one_create_call(call, &this_mac, Arc::clone(&executor));
            }
        }
    }
}

fn dispatch_one_create_call(
    call: IncomingMacCall,
    this_mac: &ScheduleRunTarget,
    executor: Arc<dyn RemoteCreateExecutionPort>,
) {
    let MacCall::CreateSession(envelope) = *call.request else {
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
        return;
    };
    let target = envelope.target;
    if target.machine_id != this_mac.machine_id
        || target.organization_id != this_mac.organization_id
    {
        let _ = call.answer.refuse(LinkCallRefusal::WrongTarget);
        return;
    }
    let body = envelope.body;
    let answer = call.answer;
    tokio::spawn(async move {
        let reply = executor.execute_create_session(target.clone(), body).await;
        let _ = answer.answer(MacCallReply::create_session(target, reply));
    });
}
