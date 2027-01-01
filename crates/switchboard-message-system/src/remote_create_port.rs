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
    fn session_operations(
        &self,
    ) -> Option<Arc<dyn crate::remote_session_ops_port::RemoteSessionOpsPort>> {
        None
    }

    fn execute_create_session(
        &self,
        target: CreateSessionTarget,
        request: ExecuteCreateSession,
    ) -> BoxFuture<'static, ExecuteCreateSessionReply>;
}

/// Receives incoming `MacCall::CreateSession` calls and dispatches each onto its own
/// tracked task so session startup and `RegisterFleetSession` never block other `CallMac`
/// traffic, completed task handles are reaped promptly, and shutdown aborts in-flight work.
pub(crate) async fn run_remote_create_calls(
    mac_calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    central: switchboard_central_link::central_call_lane::CentralCallHandle,
    executor: Arc<dyn RemoteCreateExecutionPort>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut tasks: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopped| *stopped) => {
                tasks.abort_all();
                return;
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            incoming = mac_calls.next_call() => {
                let Some(call) = incoming else {
                    tasks.abort_all();
                    return;
                };
                while tasks.try_join_next().is_some() {}
                dispatch_one_create_call(&mut tasks, call, &this_mac, &central, Arc::clone(&executor));
            }
        }
    }
}

fn dispatch_one_create_call(
    tasks: &mut tokio::task::JoinSet<()>,
    call: IncomingMacCall,
    this_mac: &ScheduleRunTarget,
    central: &switchboard_central_link::central_call_lane::CentralCallHandle,
    executor: Arc<dyn RemoteCreateExecutionPort>,
) {
    let MacCall::CreateSession(envelope) = *call.request else {
        let Some(operations) = executor.session_operations() else {
            let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
            return;
        };
        let permit = crate::CatchUpPermit::for_control(central, &call);
        if matches!(*call.request, MacCall::ControlSession(_)) && permit.is_none() {
            let _ = call.answer.refuse(LinkCallRefusal::WrongTarget);
            return;
        }
        let answer = call.answer;
        tasks.spawn(async move {
            match operations.execute(*call.request, permit).await {
                Ok(reply) => {
                    let _ = answer.answer(reply);
                }
                Err(reason) => {
                    let _ = answer.refuse(reason);
                }
            }
        });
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
    tasks.spawn(async move {
        let reply = executor.execute_create_session(target.clone(), body).await;
        let _ = answer.answer(MacCallReply::create_session(target, reply));
    });
}
