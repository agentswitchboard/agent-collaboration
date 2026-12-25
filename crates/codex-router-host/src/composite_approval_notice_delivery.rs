//! Route the id-only prompt. Only a real control route can report receipt.
use crate::{
    codex_app_server_notice_delivery::CodexAppServerNoticeAdapter,
    external_provider_supervisor::{NoticeCredentials, single_notice_prompt},
    host_push_delivery::HostPushDelivery,
};
use futures_util::future::BoxFuture;
use router_clock::{RuntimeClock, timeout};
use std::{sync::Arc, time::Duration};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalNoticeDeliveryPort, ApprovalRequestId,
    CentralSessionId,
};
use workspace_ids::{MachineId, SessionRef};

#[path = "approval_notice_book.rs"]
mod approval_notice_book;
pub(crate) use approval_notice_book::{NoticeBook, Submission};

const APPROVAL_TIER_WRITE_BUDGET: Duration = Duration::from_secs(5);
type Lookup = Arc<
    dyn Fn(CentralSessionId) -> BoxFuture<'static, Result<Option<SessionRef>, ()>> + Send + Sync,
>;
type Tier = Arc<dyn Fn(&MachineId, SessionRef, String) -> BoxFuture<'static, Answer> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct CompositeApprovalNoticeDeliveryPort {
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    managed: Option<Arc<dyn ApprovalNoticeDeliveryPort>>,
    codex: Tier,
    claude: Tier,
    fallback: Option<Arc<dyn FallbackNudgePort>>,
    clock: Arc<dyn RuntimeClock>,
}
impl CompositeApprovalNoticeDeliveryPort {
    pub(crate) fn new(
        machine: Option<MachineId>,
        credentials: NoticeCredentials,
        push: Arc<HostPushDelivery>,
    ) -> Self {
        let book = NoticeBook::default();
        let managed = push
            .provider_supervisor
            .as_ref()
            .map(|s| s.approval_notice_delivery_port(credentials.clone(), book.clone()));
        let native = push.clone();
        let peer = push.clone();
        Self {
            book,
            machine,
            lookup: Arc::new(move |session| {
                let slot = credentials.clone();
                Box::pin(async move {
                    let store = slot.get().ok_or(())?;
                    let row = store
                        .lock()
                        .await
                        .lookup_session_credential_by_central_id(&session)
                        .await
                        .map_err(|_| ())?;
                    Ok(row.map(|r| SessionRef {
                        machine_id: r.machine_id,
                        session_id: r.agent_session_id,
                    }))
                })
            }),
            managed,
            codex: Arc::new(move |machine, target, prompt| {
                let adapter = CodexAppServerNoticeAdapter::new(
                    native.codex_route(),
                    native.routes.codex_endpoint.clone(),
                    machine.clone(),
                    native.clock.clone(),
                );
                Box::pin(async move { adapter.approval(&target, prompt).await })
            }),
            claude: Arc::new(move |machine, target, prompt| {
                let terminals = peer.claude_terminals(machine);
                let enabled = peer.fallback.is_some();
                Box::pin(async move { terminals.approval(&target, &prompt, enabled).await })
            }),
            fallback: push.fallback.clone(),
            clock: push.clock.clone(),
        }
    }
}
impl ApprovalNoticeDeliveryPort for CompositeApprovalNoticeDeliveryPort {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, Answer> {
        let routes = self.clone();
        Box::pin(async move {
            let target = match (routes.lookup)(session.clone()).await {
                Ok(Some(target)) => target,
                Ok(None) => return Answer::NotHere,
                Err(()) => return Answer::Failed,
            };
            let Some(machine) = routes.machine.as_ref() else {
                return Answer::NotHere;
            };
            if &target.machine_id != machine {
                return Answer::NotHere;
            }
            if let Some(managed) = routes.managed {
                let result = managed
                    .deliver_notice(session.clone(), request_id.clone())
                    .await;
                if result != Answer::NotHere {
                    return result;
                }
            }
            let mut submission = match routes
                .book
                .claim(&session, &request_id, routes.clock.as_ref())
                .await
            {
                Ok(submission) => submission,
                Err(answer) => return answer,
            };
            for tier in [routes.codex, routes.claude] {
                submission.submitting();
                let write = tier(machine, target.clone(), single_notice_prompt(&request_id));
                let answer = timeout(routes.clock.as_ref(), APPROVAL_TIER_WRITE_BUDGET, write)
                    .await
                    .unwrap_or(Answer::NotKnown);
                if answer != Answer::NotHere {
                    return submission.finish(answer);
                }
            }
            if let Some(port) = routes.fallback {
                port.enqueue_waiting(WaitingFallbackBatch {
                    target,
                    payload: WaitingFallbackPayload::ApprovalNotice {
                        approval_ids: vec![request_id],
                    },
                });
            }
            submission.finish(Answer::NotHere)
        })
    }
}

#[cfg(test)]
#[path = "composite_approval_notice_delivery_test.rs"]
mod tests;
