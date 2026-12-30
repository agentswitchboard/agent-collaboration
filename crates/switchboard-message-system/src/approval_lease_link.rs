//! The generation loop owns both countdowns and outstanding link calls.
use super::{
    APPROVAL_CALL_BUDGET, ApprovalLinkBridge, ApprovalServiceTarget, CallSettlement,
    CentralCallSubmission, IncomingMacCall, LinkCallRefusal, MacCall, MacCallReply, MacWorkRpc,
    resolve_known_connection,
};
use central_link_protocol::approval_rpc::{
    ActivateApprovalLeaseAckRequest, ActivateApprovalLeaseAckRpc, ActivateApprovalLeaseReply,
    ClearApprovalLeaseReply, ExpireApprovalLeaseRequest, ExpireApprovalLeaseRpc,
};
use futures_util::{future::BoxFuture, stream::FuturesUnordered};
use router_clock::ClockInstant;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use switchboard_approval_custody::approval_lease_countdown::ApprovalLeaseCountdowns;
use workspace_ids::{ApprovalGrantLeaseId, RouterRunId};

type Expiry = (ApprovalGrantLeaseId, RouterRunId);

#[derive(Default)]
pub(super) struct LeaseLink {
    pub(super) countdowns: ApprovalLeaseCountdowns,
    pub(super) pending: FuturesUnordered<BoxFuture<'static, Option<Expiry>>>,
    expiring: BTreeSet<Expiry>,
    acknowledging: BTreeMap<Expiry, tokio::sync::oneshot::Sender<()>>,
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
                );
            if accepted {
                self.acknowledge(bridge, (lease.clone(), run.clone()));
            }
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
                self.acknowledging
                    .remove(&(call.body.approval_grant_lease_id.clone(), run.clone()));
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
            self.acknowledging.remove(&key);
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

    pub(super) fn retain_run(&mut self, run: &RouterRunId) {
        self.countdowns.retain_run(run);
        self.acknowledging.retain(|(_, current), _| current == run);
    }

    fn acknowledge(&mut self, bridge: &ApprovalLinkBridge, key: Expiry) {
        if self
            .acknowledging
            .get(&key)
            .is_some_and(|cancel| !cancel.is_closed())
        {
            return;
        }
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        self.acknowledging.insert(key.clone(), cancel);
        let bridge = bridge.clone();
        self.pending.push(Box::pin(async move {
            tokio::select! {
                biased;
                _ = cancelled => {},
                () = report_countdown(bridge, &key, CountdownReport::Armed) => {},
            }
            None
        }));
    }
}

#[derive(Clone, Copy, Debug)]
enum CountdownReport {
    Armed,
    Expired,
}

async fn report_expiry(bridge: ApprovalLinkBridge, key: Expiry) -> Option<Expiry> {
    report_countdown(bridge, &key, CountdownReport::Expired).await;
    Some(key)
}

async fn report_countdown(bridge: ApprovalLinkBridge, key: &Expiry, report: CountdownReport) {
    let (lease, run) = key;
    // D203/D205: a failed report waits for the next event after this bounded burst.
    for delay in [0, 5, 30] {
        if delay != 0 {
            bridge.clock.sleep_for(Duration::from_secs(delay)).await;
        }
        let submission = {
            let state = bridge.lock();
            match state.current.as_ref() {
                Some(live) if live.router_run != *run => return,
                None => None,
                Some(live) => {
                    let target = ApprovalServiceTarget {
                        organization_id: live.work_link.enrollment().organization_id.clone(),
                    };
                    let call = match report {
                        CountdownReport::Armed => ActivateApprovalLeaseAckRpc::work_request(
                            target,
                            ActivateApprovalLeaseAckRequest {
                                approval_grant_lease_id: lease.clone(),
                                router_run: run.clone(),
                            },
                        ),
                        CountdownReport::Expired => ExpireApprovalLeaseRpc::work_request(
                            target,
                            ExpireApprovalLeaseRequest {
                                approval_grant_lease_id: lease.clone(),
                                router_run: run.clone(),
                            },
                        ),
                    };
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
            return;
        }
    }
    tracing::error!(%lease, %run, attempts = 3, ?report,
        "approval lease countdown report circuit-broken after 3 tries; waiting for next event or Central deadline");
}

#[cfg(test)]
#[path = "approval_lease_link_test.rs"]
mod tests;
