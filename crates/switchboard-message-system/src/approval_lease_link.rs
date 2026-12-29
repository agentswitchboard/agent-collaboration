//! The generation loop owns both countdowns and outstanding link calls.
use super::{
    APPROVAL_CALL_BUDGET, ApprovalLinkBridge, ApprovalServiceTarget, CallSettlement,
    CentralCallSubmission, IncomingMacCall, LinkCallRefusal, MacCall, MacCallReply, MacWorkRpc,
    resolve_known_connection,
};
use central_link_protocol::{
    MacWorkCall,
    approval_rpc::{
        ActivateApprovalLeaseAckRequest, ActivateApprovalLeaseAckRpc, ActivateApprovalLeaseReply,
        ClearApprovalLeaseReply, ExpireApprovalLeaseRequest, ExpireApprovalLeaseRpc,
    },
};
use futures_util::{future::BoxFuture, stream::FuturesUnordered};
use router_clock::ClockInstant;
use std::{collections::BTreeSet, time::Duration};
use switchboard_approval_custody::approval_lease_countdown::ApprovalLeaseCountdowns;
use workspace_ids::{ApprovalGrantLeaseId, RouterRunId};

type Expiry = (ApprovalGrantLeaseId, RouterRunId);

#[derive(Default)]
pub(super) struct LeaseLink {
    pub(super) countdowns: ApprovalLeaseCountdowns,
    pub(super) pending: FuturesUnordered<BoxFuture<'static, Option<Expiry>>>,
    expiring: BTreeSet<Expiry>,
}

impl LeaseLink {
    pub(super) fn next_deadline(&self) -> Option<ClockInstant> {
        self.countdowns.next_deadline()
    }

    pub(super) fn receive(&mut self, bridge: &ApprovalLinkBridge, incoming: IncomingMacCall) {
        let run = incoming.connection.router_run();
        let physical = &incoming.connection.admitted().connection;
        let valid = |target, body_run: &RouterRunId| {
            let state = bridge.lock();
            body_run == run
                && state.current.as_ref().is_some_and(|live| {
                    live.work_link.connection() == physical && &live.router_run == run
                })
                && resolve_known_connection(&state.known_connections, physical, run, target)
                    .is_some()
        };
        if let MacCall::ActivateApprovalLease(call) = incoming.request.as_ref() {
            let lease = &call.body.approval_grant_lease_id;
            let accepted = valid(&call.target, &call.body.router_run)
                && !self.expiring.contains(&(lease.clone(), run.clone()))
                && self.countdowns.arm(
                    lease.clone(),
                    run.clone(),
                    bridge.clock.monotonic_now(),
                    call.body.remaining_ms,
                )
                && self.submit(bridge, run, |target| {
                    ActivateApprovalLeaseAckRpc::work_request(
                        target,
                        ActivateApprovalLeaseAckRequest {
                            approval_grant_lease_id: lease.clone(),
                            router_run: run.clone(),
                        },
                    )
                });
            let reply = if accepted {
                ActivateApprovalLeaseReply::Accepted {}
            } else {
                ActivateApprovalLeaseReply::HolderNotReady {}
            };
            let _ = incoming
                .answer
                .answer(MacCallReply::activate_lease(call.target.clone(), reply));
        } else if let MacCall::ClearApprovalLease(call) = incoming.request.as_ref() {
            let reply = if valid(&call.target, &call.body.router_run) {
                self.countdowns
                    .clear(call.body.approval_grant_lease_id.clone(), run.clone());
                ClearApprovalLeaseReply::Cleared {}
            } else {
                ClearApprovalLeaseReply::HolderNotReady {}
            };
            let _ = incoming
                .answer
                .answer(MacCallReply::clear_lease(call.target.clone(), reply));
        } else {
            let _ = incoming.answer.refuse(LinkCallRefusal::UnknownCall);
        }
    }

    pub(super) fn expire_due(&mut self, bridge: &ApprovalLinkBridge) {
        for key in self.countdowns.take_due(bridge.clock.monotonic_now()) {
            if self.expiring.insert(key.clone()) {
                self.pending
                    .push(Box::pin(report_expiry(bridge.clone(), key)));
            }
        }
    }

    pub(super) fn settled(&mut self, key: Option<Expiry>) {
        if let Some(key) = key {
            self.expiring.remove(&key);
        }
    }

    fn submit(
        &self,
        bridge: &ApprovalLinkBridge,
        run: &RouterRunId,
        request: impl FnOnce(ApprovalServiceTarget) -> MacWorkCall,
    ) -> bool {
        let submission = {
            let state = bridge.lock();
            let Some(live) = state
                .current
                .as_ref()
                .filter(|live| &live.router_run == run)
            else {
                return false;
            };
            let target = ApprovalServiceTarget {
                organization_id: live.work_link.enrollment().organization_id.clone(),
            };
            live.central_calls.submit_on(
                &live.work_link,
                request(target),
                bridge.clock.monotonic_now().after(APPROVAL_CALL_BUDGET),
            )
        };
        let CentralCallSubmission::Accepted(call) = submission else {
            return false;
        };
        self.pending.push(Box::pin(async move {
            if !matches!(call.resolve().await, CallSettlement::Answered(_)) {
                tracing::warn!("approval lease call finished without a Central answer");
            }
            None
        }));
        true
    }
}

// The countdown has already elapsed. Only retry the fenced expiry, never the activation.
async fn report_expiry(bridge: ApprovalLinkBridge, key: Expiry) -> Option<Expiry> {
    let (lease, run) = &key;
    let mut failures = 0_u64;
    let mut backoff = Duration::from_secs(5);
    loop {
        let submission = {
            let state = bridge.lock();
            match state.current.as_ref() {
                Some(live) if live.router_run != *run => return Some(key),
                None => None,
                Some(live) => {
                    let target = ApprovalServiceTarget {
                        organization_id: live.work_link.enrollment().organization_id.clone(),
                    };
                    let call = ExpireApprovalLeaseRpc::work_request(
                        target,
                        ExpireApprovalLeaseRequest {
                            approval_grant_lease_id: lease.clone(),
                            router_run: run.clone(),
                        },
                    );
                    Some(live.central_calls.submit_on(
                        &live.work_link,
                        call,
                        bridge.clock.monotonic_now().after(APPROVAL_CALL_BUDGET),
                    ))
                }
            }
        };
        if let Some(CentralCallSubmission::Accepted(call)) = submission
            && matches!(call.resolve().await, CallSettlement::Answered(_))
        {
            return Some(key);
        }
        failures = failures.saturating_add(1);
        if failures == 3 || (failures > 3 && failures.is_power_of_two()) {
            tracing::error!(%lease, %run, failures, ?backoff, "approval lease expiry stalled, retrying");
        }
        bridge.clock.sleep_for(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

#[cfg(test)]
#[path = "approval_lease_link_test.rs"]
mod tests;
