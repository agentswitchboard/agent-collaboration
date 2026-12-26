//! Joined approval-bridge reservation proofs (T-0166): FIFO non-starvation, >30s wait with
//! zero tries, withdrawal with zero bytes sent, two-due sequential reservations, reconnect reset,
//! generation-end cleanup, retry-vs-place priority, and closing-link guard.

use std::{
    num::NonZeroU64,
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

use approval_request_protocol::{
    ApprovalRequestId, CancelReason, ProviderHolder, ProviderStopCause, Raise, RaiseReply,
    StopReceiptEnding, StopReply,
};
use central_link_protocol::{
    CentralCall, CentralCallReply, MacWorkRpc as _, session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use router_clock::{ManualClock, RuntimeClock as _};
use serde_json::json;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalCustodyService, ApprovalLinkPort as _, CallAttempt,
    CallKey, ClockApprovalIdMint, DialAttempt, LinkAttempt, LinkAttemptDisposition, LinkDispatch,
    RunAuthority,
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort as _, ApprovalScope, ApprovalTurnId, HarnessApprovalValues,
    LocalSessionBindingId, MacWaitCause, SessionBindingCustodyPort as _, approval_value_builders,
};
use switchboard_central_link::{
    central_call_lane::{AcceptedCentralCall, CentralCallHandle, CentralCallSubmission},
    lease_source::WorkLinkEnrollment,
    mac_call_lane::MacCallHandle,
};
use switchboard_message_system::ApprovalLinkBridge;
use tokio::{sync::watch, task::JoinHandle};
use workspace_ids::{CentralSessionId, MachineId, RequestId, RouterRunId};

use super::{
    FixedSessionRecord, ImmediatelyForcedWaits, NoopHarness, ObservingCallbacks,
    make_registered_connection, sample_offer, sample_raise_receipt,
};

struct JoinedHarness {
    clock: Arc<ManualClock>,
    enrollment: WorkLinkEnrollment,
    router_run: RouterRunId,
    attempt: central_link_client::ConnectionAttempt,
    registered: central_link_client::RegisteredConnection,
    central_calls: CentralCallHandle,
    bridge: ApprovalLinkBridge,
    custody: Arc<
        ApprovalCustodyService<
            NoopHarness,
            ApprovalLinkBridge,
            FixedSessionRecord,
            ClockApprovalIdMint,
        >,
    >,
    _callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>>,
    harness_values: Arc<HarnessApprovalValues>,
    binding: LocalSessionBindingId,
    reg_tx: watch::Sender<Option<central_link_client::RegisteredConnection>>,
    shutdown_tx: watch::Sender<bool>,
    bridge_task: JoinHandle<()>,
}

impl JoinedHarness {
    async fn start() -> Result<Self, &'static str> {
        let clock = Arc::new(ManualClock::new(
            "2026-12-03T12:00:00Z".parse().map_err(|_| "utc")?,
        ));
        let enrollment = WorkLinkEnrollment {
            organization_id: "019f0000-0000-7000-8000-00000000e001"
                .to_owned()
                .try_into()
                .map_err(|_| "org")?,
            machine_id: "019f0000-0000-7000-8000-00000000e002"
                .parse::<MachineId>()
                .map_err(|_| "machine")?,
            enrollment_id: "019f0000-0000-7000-8000-00000000e003"
                .to_owned()
                .try_into()
                .map_err(|_| "enrollment")?,
        };
        let router_run: RouterRunId = "019f0000-0000-7000-8000-00000000e004"
            .parse()
            .map_err(|_| "router run")?;
        let central_session: CentralSessionId = "019f0000-0000-7000-8000-00000000e005"
            .parse()
            .map_err(|_| "central session")?;

        let (attempt, registered) = make_registered_connection(&clock, &enrollment, &router_run)?;
        let central_calls = CentralCallHandle::default();
        central_calls.open_registered_for_test(clock.clone(), attempt.clone(), enrollment.clone());

        let bridge = ApprovalLinkBridge::new(clock.clone());
        let (harness_values, custody_values, owner_values) = approval_value_builders();
        let harness_values = Arc::new(harness_values);
        let wait_log = Arc::new(ImmediatelyForcedWaits::default());
        let custody = Arc::new(ApprovalCustodyService::new_awaiting_authority(
            custody_values,
            NoopHarness(Arc::clone(&harness_values)),
            bridge.clone(),
            FixedSessionRecord(central_session),
            ClockApprovalIdMint::new(clock.clone()),
            Arc::clone(&wait_log)
                as Arc<dyn switchboard_approval_custody::ApprovalWaitLogPort<String>>,
        ));
        let force_callbacks: Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks> =
            custody.clone();
        let _ = wait_log.custody.set(Arc::downgrade(&force_callbacks));
        let settled_count = Arc::new(AtomicUsize::new(0));
        let callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> =
            Arc::new(ObservingCallbacks {
                inner: custody.clone(),
                settled_count,
            });
        bridge.attach_callbacks(Arc::downgrade(&callbacks));

        let (reg_tx, reg_rx) = watch::channel(Some(registered.clone()));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let bridge_task = tokio::spawn({
            let bridge = bridge.clone();
            let central_calls = central_calls.clone();
            async move {
                bridge
                    .run_generation_for_test(
                        reg_rx,
                        central_calls,
                        MacCallHandle::idle_for_test(),
                        shutdown_rx,
                    )
                    .await;
            }
        });
        for _ in 0..64 {
            if custody.is_ready() {
                break;
            }
            tokio::task::yield_now().await;
        }
        if !custody.is_ready() {
            return Err("custody did not reach ready state");
        }

        let binding = owner_values.allocate_session_binding(
            RequestId::try_from("019f0000-0000-7000-8000-00000000e010".to_owned())
                .map_err(|_| "req")?,
        );
        custody.register_session_binding(binding.clone(), "session-res".to_owned());

        Ok(Self {
            clock,
            enrollment,
            router_run,
            attempt,
            registered,
            central_calls,
            bridge,
            custody,
            _callbacks: callbacks,
            harness_values,
            binding,
            reg_tx,
            shutdown_tx,
            bridge_task,
        })
    }

    fn make_ask(
        &self,
        idx: u16,
        label: &str,
    ) -> Result<(switchboard_approval_custody::WaitingRequestId, ApprovalAsk), &'static str> {
        let turn = ApprovalTurnId::parse(&format!("019f0000-0000-7000-8000-00000000e{idx:03x}"))
            .map_err(|_| "turn")?;
        let nonce = RequestId::try_from(format!("019f0000-0000-7000-8000-00000000f{idx:03x}"))
            .map_err(|_| "nonce")?;
        let scope = ApprovalScope::from_admitted_turn(
            self.binding.clone(),
            NonZeroU64::new(1).ok_or("run 1")?,
            turn,
        );
        let ask = self
            .harness_values
            .admitted_ask(scope, nonce, sample_offer(label)?);
        let wait_id = ask.waiting_request().clone();
        Ok((wait_id, ask))
    }

    fn submit_non_approval(
        &self,
        slot: u16,
        ttl: Duration,
    ) -> Result<AcceptedCentralCall, &'static str> {
        let work_link = self
            .central_calls
            .registered_work_link()
            .map_err(|_| "registered link")?;
        let req = RegisterFleetSessionRpc::work_request(
            self.enrollment.organization_id.clone(),
            serde_json::from_value(json!({
                "agentSessionId": format!("ordinary-session-{slot}"),
                "workspaceId": "019f0000-0000-7000-8000-00000000e020",
                "agentProgram": "claude",
                "sessionKind": {"kind": "ordinary"},
                "creator": {"kind": "routerOperator"},
                "mode": {"kind": "initial"},
            }))
            .map_err(|_| "valid register")?,
        );
        let deadline = self.clock.monotonic_now().after(ttl);
        match self.central_calls.submit_on(&work_link, req, deadline) {
            CentralCallSubmission::Accepted(accepted) => Ok(accepted),
            CentralCallSubmission::RefusedByLink(_) | CentralCallSubmission::NotReached(_) => {
                Err("ordinary call must be accepted into lane or line")
            }
        }
    }

    fn fill_eight(&self, ttl: Duration) -> Result<Vec<AcceptedCentralCall>, &'static str> {
        (1..=8).map(|s| self.submit_non_approval(s, ttl)).collect()
    }

    async fn shutdown(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.bridge_task.await;
    }
}

fn try_answer_approval(call: &CentralCall) -> Result<CentralCallReply, &'static str> {
    if let CentralCall::Raise(envelope) = call {
        serde_json::from_value(json!({
            "call": "raise",
            "envelope": {
                "target": envelope.target,
                "body": RaiseReply::Receipt {
                    receipt: sample_raise_receipt(&envelope.body)?,
                },
            }
        }))
        .map_err(|_| "raise reply")
    } else if let CentralCall::Stop(envelope) = call {
        serde_json::from_value(json!({
            "call": "stop",
            "envelope": {
                "target": envelope.target,
                "body": StopReply::Stands {
                    ending: StopReceiptEnding::Cancelled {
                        reason: CancelReason::Stopped {
                            cause: ProviderStopCause::TurnStopped.holder_cause(),
                        },
                    },
                },
            }
        }))
        .map_err(|_| "stop reply")
    } else {
        Err("try_answer_approval only expects Raise or Stop")
    }
}

async fn yield_turns(n: usize) {
    for _ in 0..n {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn approval_waits_in_fifo_line_and_waiting_over_30s_counts_no_try() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    // Ordinary call #9 stands in line ahead of the approval.
    let ordinary_9 = h
        .submit_non_approval(9, Duration::from_secs(60))
        .expect("ordinary 9");

    let before = h.custody.next_call_attempt();
    let (_wait, ask) = h.make_ask(1, "Waits over 30s").expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;
    assert_eq!(h.custody.next_call_attempt(), before);

    // Waiting 35 seconds (longer than the 30s approval budget) counts ZERO tries.
    h.clock.advance(Duration::from_secs(35)).unwrap();
    yield_turns(32).await;
    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "waiting longer than 30s in line must count no approval try"
    );

    // First freed place goes to ordinary call #9 (FIFO), not the approval behind it.
    drop(blockers.remove(0));
    yield_turns(32).await;
    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "ordinary call ahead in line must receive the first freed place"
    );

    // Second freed place reaches the approval reservation and dispatches the Raise.
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(h.custody.next_call_attempt(), before + 1);

    blockers.clear();
    drop(ordinary_9);
    let mut saw_raise = false;
    while let Some(call) =
        h.central_calls
            .take_and_answer_next_for_test(&h.attempt, h.clock.clone(), |call| {
                try_answer_approval(call).expect("approval reply")
            })
    {
        if matches!(call, CentralCall::Raise(_)) {
            saw_raise = true;
        }
    }
    assert!(saw_raise, "approval Raise must go out in its FIFO turn");
    h.shutdown().await;
}

#[tokio::test]
async fn withdrawn_approval_while_waiting_sends_zero_bytes_and_passes_place_on() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (wait_id, ask) = h.make_ask(2, "Withdrawn while waiting").expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    // Ordinary call #10 stands behind the approval's reservation.
    let ordinary_10 = h
        .submit_non_approval(10, Duration::from_secs(60))
        .expect("ordinary 10");

    // Withdraw the ask before its reservation arrives.
    h.custody.wait_ended(
        h.harness_values
            .wait_ended(wait_id, MacWaitCause::AgentAskWithdrawn),
    );
    yield_turns(32).await;

    // Free 1 place: bridge receives the place, custody sends nothing, unused place passes to #10!
    drop(blockers.remove(0));
    yield_turns(64).await;
    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "withdrawn approval must not consume a call attempt"
    );
    assert_eq!(
        h.central_calls.in_flight_count_for_test(),
        8,
        "unused reserved place must pass immediately to ordinary call #10"
    );

    blockers.clear();
    let mut saw_ordinary_10 = false;
    while let Some(call) = h
        .central_calls
        .refuse_unknown_call_for_test(&h.attempt, h.clock.clone())
    {
        assert!(
            !matches!(call, CentralCall::Raise(_) | CentralCall::Stop(_)),
            "withdrawn approval must write ZERO bytes to Central"
        );
        if matches!(call, CentralCall::RegisterFleetSession(_)) {
            saw_ordinary_10 = true;
        }
    }
    assert!(saw_ordinary_10);
    drop(ordinary_10);
    h.shutdown().await;
}

#[tokio::test]
async fn two_approvals_due_at_once_second_gets_its_own_reservation_and_goes_out_in_turn() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (_w1, ask1) = h.make_ask(3, "First due").expect("ask1");
    let (_w2, ask2) = h.make_ask(4, "Second due").expect("ask2");
    h.custody.admit_ask(ask1);
    h.custody.admit_ask(ask2);
    yield_turns(32).await;
    assert_eq!(h.custody.next_call_attempt(), before);

    // Free ONLY 1 place: ask1 takes `held`, ask2 hits LaneFull and sets a fresh `waiting` slot.
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(h.custody.next_call_attempt(), before + 1);
    assert_eq!(h.central_calls.in_flight_count_for_test(), 8);

    // Free a 2nd place: ask2's own reservation (not wiped by ask1's cleanup) wakes and sends ask2.
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 2 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(h.custody.next_call_attempt(), before + 2);

    blockers.clear();
    let mut raised_titles = Vec::new();
    while let Some(call) =
        h.central_calls
            .take_and_answer_next_for_test(&h.attempt, h.clock.clone(), |call| {
                try_answer_approval(call).expect("approval reply")
            })
    {
        if let CentralCall::Raise(env) = call
            && let Raise::ProviderApproval { offer, .. } = env.body
        {
            raised_titles.push(offer.title.as_str().to_owned());
        }
    }
    assert_eq!(raised_titles.len(), 2);
    h.shutdown().await;
}

#[tokio::test]
async fn reconnect_while_waiting_resets_reservation_cleanly_and_dispatches_on_new_connection() {
    let h = JoinedHarness::start().await.expect("harness");
    let blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let before = h.custody.next_call_attempt();

    let (_w, ask) = h
        .make_ask(5, "Survives reconnect while waiting")
        .expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;
    assert_eq!(h.custody.next_call_attempt(), before);

    // Retire conn 1 and install conn 2 on the same bridge generation.
    h.central_calls.retire_for_test(&h.attempt);
    let (attempt_2, registered_2) =
        make_registered_connection(&h.clock, &h.enrollment, &h.router_run).expect("conn 2");
    h.central_calls.open_registered_for_test(
        h.clock.clone(),
        attempt_2.clone(),
        h.enrollment.clone(),
    );
    h.reg_tx.send_replace(Some(registered_2));

    for _ in 0..128 {
        if h.custody.next_call_attempt() == before + 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(h.custody.next_call_attempt(), before + 1);
    let call = h
        .central_calls
        .take_and_answer_next_for_test(&attempt_2, h.clock.clone(), |call| {
            try_answer_approval(call).expect("approval reply")
        });
    assert!(
        matches!(call, Some(CentralCall::Raise(_))),
        "approval must dispatch cleanly on the new connection"
    );
    drop(blockers);
    h.shutdown().await;
}

#[tokio::test]
async fn generation_end_during_send_leaves_no_place_taken() {
    let h = JoinedHarness::start().await.expect("harness");
    let blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let (wait_id, ask) = h.make_ask(6, "End generation race").expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    let authority = RunAuthority {
        enrollment: h.enrollment.clone(),
        router_run: h.router_run.clone(),
    };
    let stale_call = CallKey {
        link: LinkAttempt {
            connection: 1,
            dial: DialAttempt::new(1),
        },
        attempt: CallAttempt::new(99),
    };
    let central_calls = h.central_calls.clone();
    let bridge = h.bridge.clone();
    let router_run = h.router_run.clone();
    h.shutdown().await;

    // A stale send_raise after generation end returns NotReached and takes no reservation.
    let request_id: ApprovalRequestId = "019f0000-0000-7000-8000-00000000e998".parse().unwrap();
    let session_id: CentralSessionId = "019f0000-0000-7000-8000-00000000e005".parse().unwrap();
    let switchboard_approval_ports::ProviderAskOffer::ProviderApproval { offer, .. } =
        sample_offer("Stale raise").unwrap()
    else {
        panic!("expected ProviderApproval offer");
    };
    let stale_raise = Raise::ProviderApproval {
        request_id,
        holder: ProviderHolder {
            session_id,
            router_run,
        },
        offer,
    };
    assert_eq!(
        bridge.send_raise(wait_id, authority, stale_call, stale_raise),
        LinkDispatch::Immediate(LinkAttemptDisposition::NotReached)
    );

    drop(blockers);
    assert_eq!(
        central_calls.in_flight_count_for_test(),
        0,
        "ending generation must drop held/waiting reservations and leak zero places"
    );
}

#[tokio::test]
async fn link_about_to_close_gives_no_place_to_waiting_approval_and_counts_no_try() {
    let h = JoinedHarness::start().await.expect("harness");
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let work_link = h.central_calls.registered_work_link().unwrap();
    let before = h.custody.next_call_attempt();

    let (_w, ask) = h.make_ask(7, "Closing link").expect("ask");
    h.custody.admit_ask(ask);
    yield_turns(32).await;

    // Mark the link as about to close, then free a place.
    h.central_calls.request_retirement(&work_link);
    drop(blockers.remove(0));
    yield_turns(64).await;

    assert_eq!(
        h.custody.next_call_attempt(),
        before,
        "a link that is about to close must not wake the approval or count a try"
    );
    assert_eq!(h.central_calls.in_flight_count_for_test(), 7);
    drop(blockers);
    h.shutdown().await;
}

#[tokio::test]
async fn retry_timer_and_arrived_place_at_same_instant_prefers_arrived_place() {
    let h = JoinedHarness::start().await.expect("harness");
    // Admit ask1 and fail its first attempt with CentralFault so custody schedules a 5s retry.
    let (_w1, ask1) = h.make_ask(8, "Delayed retry").expect("ask1");
    h.custody.admit_ask(ask1);
    let refused = h
        .central_calls
        .refuse_central_fault_for_test(&h.attempt, h.clock.clone());
    assert!(refused.is_some());
    yield_turns(32).await;

    // Now fill all 8 slots and admit ask2 so a `waiting` reservation is active on the bridge.
    let mut blockers = h.fill_eight(Duration::from_secs(60)).expect("fill eight");
    let (_w2, ask2) = h.make_ask(9, "Waiting alongside retry").expect("ask2");
    h.custody.admit_ask(ask2);
    yield_turns(32).await;
    let before = h.custody.next_call_attempt();

    // Make BOTH the retry timer (advance 5s) AND the reserved place (drop blocker 0) ready
    // before yielding to run_generation.
    h.clock.advance(Duration::from_secs(5)).unwrap();
    drop(blockers.remove(0));
    for _ in 0..128 {
        if h.custody.next_call_attempt() > before {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        h.custody.next_call_attempt(),
        before + 1,
        "arrived place must be consumed immediately before the retry timer"
    );
    assert_eq!(h.central_calls.in_flight_count_for_test(), 8);
    drop(blockers);
    h.shutdown().await;
}

#[path = "lane_reservation_early_return_cases.rs"]
mod early_return_cases;
