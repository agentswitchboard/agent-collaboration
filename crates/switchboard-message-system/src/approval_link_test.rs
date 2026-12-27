use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use central_link_protocol::{
    MacWorkRpc as _,
    approval_rpc::{ApprovalHolderTarget, StopApprovalRpc},
};
use router_clock::ManualClock;
use serde_json::json;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalLinkPort, CallAttempt, CallKey, DeliverEndingReply,
    DeliverEndingRequest, DialAttempt, LinkAttempt, LinkAttemptDisposition, RouterRunId,
    RunAuthority, RunGateEvent, StopRequest, WaitingRequestId,
};
use switchboard_central_link::lease_source::WorkLinkEnrollment;

use super::{ApprovalLinkBridge, KnownApprovalConnection, resolve_known_connection};

fn sample_enrollment() -> WorkLinkEnrollment {
    WorkLinkEnrollment {
        organization_id: "01934a50-1000-7000-8000-000000000001"
            .to_owned()
            .try_into()
            .expect("org id"),
        machine_id: "01934a50-1000-7000-8000-000000000002"
            .parse()
            .expect("machine id"),
        enrollment_id: "01934a50-1000-7000-8000-000000000003"
            .to_owned()
            .try_into()
            .expect("enrollment id"),
    }
}

fn sample_run() -> RouterRunId {
    "01934a50-1000-7000-8000-000000000004"
        .parse()
        .expect("router run")
}

#[test]
fn inbound_deliver_ending_resolves_exact_receiving_attempt_never_cached_current() {
    let enrollment = sample_enrollment();
    let run = sample_run();
    let target = ApprovalHolderTarget {
        organization_id: enrollment.organization_id.clone(),
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
        router_run: run.clone(),
    };

    let mut known = VecDeque::new();
    known.push_back(KnownApprovalConnection {
        physical: "physical-conn-1",
        conn_id: 1,
        enrollment: enrollment.clone(),
        router_run: run.clone(),
    });
    known.push_back(KnownApprovalConnection {
        physical: "physical-conn-2",
        conn_id: 2,
        enrollment,
        router_run: run.clone(),
    });

    // An inbound call carrying the earlier connection attempt MUST resolve to conn_id 1 (NOT 2).
    let (_, link_1) = resolve_known_connection(&known, &"physical-conn-1", &run, &target)
        .expect("earlier connection must resolve to its own attempt");
    assert_eq!(
        link_1,
        LinkAttempt {
            connection: 1,
            dial: DialAttempt::new(1),
        }
    );

    // An inbound call carrying the newer connection attempt resolves to conn_id 2.
    let (_, link_2) = resolve_known_connection(&known, &"physical-conn-2", &run, &target)
        .expect("current connection must resolve to its own attempt");
    assert_eq!(
        link_2,
        LinkAttempt {
            connection: 2,
            dial: DialAttempt::new(2),
        }
    );

    // An unknown/unregistered connection attempt MUST NOT fall back to current conn_id 2.
    assert!(resolve_known_connection(&known, &"physical-conn-3", &run, &target).is_none());
}

struct MockCustodyHolder {
    _bridge: ApprovalLinkBridge,
}

impl ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64> for MockCustodyHolder {
    fn begin_run_authority_callback(&self, _authority: RunAuthority<WorkLinkEnrollment>) {}

    fn handle_deliver_ending_boxed(
        &self,
        _authority: RunAuthority<WorkLinkEnrollment>,
        _link: LinkAttempt<u64>,
        _request: DeliverEndingRequest,
        _on_reply: Box<dyn FnOnce(DeliverEndingReply) + Send>,
    ) -> Option<DeliverEndingReply> {
        None
    }

    fn on_attempt_settled_callback(
        &self,
        _waiting_request: &WaitingRequestId,
        _call: CallKey<u64>,
        _disposition: LinkAttemptDisposition,
    ) {
    }

    fn on_run_gate_event_callback(&self, _event: RunGateEvent<WorkLinkEnrollment, u64>) -> bool {
        false
    }

    fn pump_due_calls_callback(&self) {}
}

#[test]
fn weak_callback_breaks_custody_and_bridge_reference_cycle_on_drop() {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let bridge = ApprovalLinkBridge::new(clock);
    let holder = Arc::new(MockCustodyHolder {
        _bridge: bridge.clone(),
    });
    let callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> = holder.clone();
    bridge.attach_callbacks(Arc::downgrade(&callbacks));
    let probe = Arc::downgrade(&holder);

    drop(callbacks);
    drop(holder);
    // Even while `bridge` is still alive, it holds only a Weak reference so `holder` drops!
    assert!(
        probe.upgrade().is_none(),
        "ApprovalLinkBridge must not retain ApprovalCustodyService in an Arc cycle"
    );
    drop(bridge);
}

struct ReenteringEndGenerationCallbacks {
    bridge: ApprovalLinkBridge,
    observed_ended: AtomicBool,
    reentered_bridge: AtomicBool,
}

impl ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64> for ReenteringEndGenerationCallbacks {
    fn begin_run_authority_callback(&self, _authority: RunAuthority<WorkLinkEnrollment>) {}

    fn handle_deliver_ending_boxed(
        &self,
        _authority: RunAuthority<WorkLinkEnrollment>,
        _link: LinkAttempt<u64>,
        _request: DeliverEndingRequest,
        _on_reply: Box<dyn FnOnce(DeliverEndingReply) + Send>,
    ) -> Option<DeliverEndingReply> {
        None
    }

    fn on_attempt_settled_callback(
        &self,
        _waiting_request: &WaitingRequestId,
        _call: CallKey<u64>,
        _disposition: LinkAttemptDisposition,
    ) {
    }

    fn on_run_gate_event_callback(&self, event: RunGateEvent<WorkLinkEnrollment, u64>) -> bool {
        if let RunGateEvent::AuthenticatedEnrollmentEnded { enrollment } = event {
            self.observed_ended.store(true, Ordering::SeqCst);
            let authority = RunAuthority {
                enrollment,
                router_run: sample_run(),
            };
            let call = CallKey {
                link: LinkAttempt {
                    connection: 1,
                    dial: DialAttempt::new(1),
                },
                attempt: CallAttempt::new(1),
            };
            // Re-acquiring `bridge.state` synchronously through the real submission check deadlocks
            // if `end_generation` held its `MutexGuard` across the custody callback.
            let stop: StopRequest = serde_json::from_value(json!({
                "kind": "provider",
                "requestId": "01934a50-1000-7000-8000-000000000099",
                "routerRun": authority.router_run,
                "contentsDigest": "A".repeat(43),
                "cause": "turnStopped"
            }))
            .expect("valid stop request");
            assert!(
                self.bridge
                    .try_submit_live_call(&authority, &call, |target| {
                        StopApprovalRpc::work_request(target, stop)
                    })
                    .is_none()
            );
            assert!(self.bridge.current_router_run().is_none());
            self.bridge.retire_connection(call.link);
            self.reentered_bridge.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    fn pump_due_calls_callback(&self) {}
}

#[test]
fn end_generation_drops_bridge_lock_before_invoking_custody_callback() {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let bridge = ApprovalLinkBridge::new(clock);
    let holder = Arc::new(ReenteringEndGenerationCallbacks {
        bridge: bridge.clone(),
        observed_ended: AtomicBool::new(false),
        reentered_bridge: AtomicBool::new(false),
    });
    let callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> = holder.clone();
    bridge.attach_callbacks(Arc::downgrade(&callbacks));

    let mut active = None;
    let mut last_enrollment = Some(sample_enrollment());
    bridge.end_generation(&mut active, &mut last_enrollment, None);

    assert!(last_enrollment.is_none());
    assert!(holder.observed_ended.load(Ordering::SeqCst));
    assert!(holder.reentered_bridge.load(Ordering::SeqCst));
}
