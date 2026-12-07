//! Joined automatic-resume witness for REV-03:
//! Wires real 8-slot `CentralCallHandle` + real `ApprovalLinkBridge::run_generation` +
//! real `ApprovalCustodyService` on ONE continuously ready link and proves that:
//! 1. Filling all 8 lane slots with NON-approval `RegisterFleetSessionRpc` calls causes a blocked
//!    approval `Raise` and an owed `Stop` to hit `LaneFull`, rolling back atomically with ZERO
//!    phantom call attempts even across repeated capacity hits.
//! 2. Freeing 2 non-approval lane slots on that same link (so ZERO approval
//!    `on_attempt_settled_callback` ever runs) automatically publishes BOTH the owed `Stop` and
//!    the blocked `Raise` via `ApprovalLinkBridge::run_generation`'s `subscribe_capacity_freed()`
//!    watcher WITHOUT ever calling `pump_due_calls()` directly!

use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{
    ApprovalOffer, ApprovalWindow, CancelReason, CentralTime, DeliverEndingReply,
    DeliverEndingRequest, Label, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, ProviderStopCause, Raise, RaiseReceipt, RaiseReply, RegisterRunReply,
    RegisterRunRequest, StopReceiptEnding, StopReply, StopRequest, Title,
};
use central_link_client::{
    AdmittedConnection, ClientAction, LinkClient, PendingRunRegistration, RegisteredConnection,
    RunRegistrationDecision, WelcomeClockAnchor,
};
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, LinkFrame, MacWorkRpc as _,
    TypedCallResult, approval_rpc::ApprovalServiceTarget,
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use router_clock::{ManualClock, RuntimeClock as _};
use serde_json::json;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalCustodyService, ApprovalSessionRecordPort, CallKey,
    ClockApprovalIdMint, LinkAttempt, LinkAttemptDisposition, RunAuthority, RunGateEvent,
    WaitingRequestId,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort as _, ApprovalHarnessPort, ApprovalScope, ApprovalTurnId,
    HarnessApprovalValues, MacWaitCause, ProviderAskOffer, ReplySubmissionKind,
    ReplySubmissionOutcome, SessionBindingCustodyPort as _, StartedReplySubmission,
    UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind, WaitReleaseOutcome,
    approval_value_builders,
};
use switchboard_central_link::{
    central_call_lane::{CentralCallHandle, CentralCallSubmission},
    lease_source::WorkLinkEnrollment,
    mac_call_lane::MacCallHandle,
};
use switchboard_message_system::ApprovalLinkBridge;
use tokio::sync::watch;
use workspace_ids::{CentralSessionId, MachineId, RequestId, RouterRunId};

struct ObservingCallbacks {
    inner: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>>,
    settled_count: Arc<AtomicUsize>,
}

impl ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64> for ObservingCallbacks {
    fn begin_run_authority_callback(&self, authority: RunAuthority<WorkLinkEnrollment>) {
        self.inner.begin_run_authority_callback(authority);
    }

    fn handle_deliver_ending_boxed(
        &self,
        authority: RunAuthority<WorkLinkEnrollment>,
        link: LinkAttempt<u64>,
        request: DeliverEndingRequest,
        on_reply: Box<dyn FnOnce(DeliverEndingReply) + Send>,
    ) -> Option<DeliverEndingReply> {
        self.inner
            .handle_deliver_ending_boxed(authority, link, request, on_reply)
    }

    fn on_attempt_settled_callback(
        &self,
        waiting_request: &WaitingRequestId,
        call: CallKey<u64>,
        disposition: LinkAttemptDisposition,
    ) {
        self.inner
            .on_attempt_settled_callback(waiting_request, call, disposition);
        self.settled_count.fetch_add(1, Ordering::SeqCst);
    }

    fn on_run_gate_event_callback(&self, event: RunGateEvent<WorkLinkEnrollment, u64>) -> bool {
        self.inner.on_run_gate_event_callback(event)
    }

    fn pump_due_calls_callback(&self) {
        self.inner.pump_due_calls_callback();
    }
}

struct NoopHarness(Arc<HarnessApprovalValues>);

impl ApprovalHarnessPort for NoopHarness {
    fn submit_started_reply(&self, _submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        self.0
            .reply_submission_outcome(ReplySubmissionKind::SlotGoneBeforeSubmission)
    }

    fn revoke_wait_binding(&self, _revocation: WaitBindingRevocation) {}

    fn release_unstarted_wait(&self, _release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        self.0.wait_release_outcome(WaitReleaseKind::AlreadyGone)
    }
}

struct FixedSessionRecord(CentralSessionId);

/// The session log as this case's custody sees it: every wait's record is forced at once.
#[derive(Default)]
struct ImmediatelyForcedWaits {
    custody: std::sync::OnceLock<
        std::sync::Weak<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>,
    >,
}

impl switchboard_approval_custody::ApprovalWaitLogPort<String> for ImmediatelyForcedWaits {
    fn force_wait_open(&self, open: switchboard_approval_custody::WaitLogOpen<String>) {
        if let Some(custody) = self.custody.get().and_then(std::sync::Weak::upgrade) {
            custody.on_wait_forced(
                &open.waiting_request,
                switchboard_approval_custody::WaitForceOutcome::Forced {
                    durable_ref: open.private_ref.to_string(),
                },
            );
        }
    }

    fn record_wait_closed(&self, _close: switchboard_approval_custody::WaitLogClose) {}
}

impl ApprovalSessionRecordPort for FixedSessionRecord {
    type ManagedAssociation = String;

    fn central_session_id(
        &self,
        _association: &Self::ManagedAssociation,
    ) -> Option<CentralSessionId> {
        Some(self.0.clone())
    }
}

fn make_registered_connection(
    clock: &Arc<ManualClock>,
    enrollment: &WorkLinkEnrollment,
    router_run: &RouterRunId,
) -> Result<(central_link_client::ConnectionAttempt, RegisteredConnection), &'static str> {
    let mut client = LinkClient::new(enrollment.machine_id.clone(), clock.clone());
    let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
        return Err("new LinkClient must emit initial Connect attempt");
    };
    let now = clock.monotonic_now();
    let admitted = AdmittedConnection {
        connection: attempt.clone(),
        clock_anchor: WelcomeClockAnchor {
            central_time: clock.utc_now(),
            observed_at: now,
        },
    };
    let target = ApprovalServiceTarget {
        organization_id: enrollment.organization_id.clone(),
    };
    let correlation: CorrelationId = "019f0000-0000-7000-8000-00000000a001"
        .to_owned()
        .try_into()
        .map_err(|_| "valid correlation id")?;
    let register_call: CentralCall = serde_json::from_value(json!({
        "call": "registerRun",
        "envelope": {
            "target": target,
            "body": RegisterRunRequest {
                router_run: router_run.clone(),
            },
        }
    }))
    .map_err(|_| "registerRun call")?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(register_call),
    });
    let mut pending = PendingRunRegistration::from_sent_frame(
        admitted,
        &frame,
        now.after(std::time::Duration::from_secs(30)),
    )
    .ok_or("pending registration from RegisterRun frame")?;
    let register_reply: CentralCallReply = serde_json::from_value(json!({
        "call": "registerRun",
        "envelope": {
            "target": target,
            "body": RegisterRunReply::Registered {},
        }
    }))
    .map_err(|_| "registerRun reply")?;
    let reply = TypedCallResult::Answered {
        reply: register_reply,
    };
    let RunRegistrationDecision::Registered(evidence) =
        pending.observe_reply(&attempt, &correlation, &reply, now)
    else {
        return Err("registration reply must produce Registered evidence");
    };
    Ok((attempt, RegisteredConnection::from_registration(evidence)))
}

fn sample_offer(label: &str) -> Result<ProviderAskOffer, &'static str> {
    let options = OfferedOptions::new(vec![
        OfferedOption {
            id: OfferedOptionId::new(1).map_err(|_| "ordinal 1")?,
            label: Label::new("Allow once").map_err(|_| "label")?,
            effect: OptionEffect::Allow,
            lasts: OptionLifetime::ThisRequest {},
        },
        OfferedOption {
            id: OfferedOptionId::new(2).map_err(|_| "ordinal 2")?,
            label: Label::new("Reject once").map_err(|_| "label")?,
            effect: OptionEffect::Decline,
            lasts: OptionLifetime::ThisRequest {},
        },
    ])
    .map_err(|_| "options")?;
    Ok(ProviderAskOffer::ProviderApproval {
        offer: ApprovalOffer {
            title: Title::new(label).map_err(|_| "title")?,
            description: None,
            subject: None,
            options,
        },
    })
}

fn sample_raise_receipt(request: &Raise) -> Result<RaiseReceipt, &'static str> {
    let raised_at: CentralTime = "2026-12-03T12:00:00Z".parse().map_err(|_| "utc time")?;
    Ok(RaiseReceipt {
        request_id: request.request_id().clone(),
        window: ApprovalWindow::from_first_save(raised_at).map_err(|_| "window")?,
    })
}

#[tokio::test]
async fn joined_bridge_auto_resumes_ninth_raise_and_owed_stop_without_manual_pump() {
    let clock = Arc::new(ManualClock::new(
        "2026-12-03T12:00:00Z".parse().expect("utc"),
    ));
    let enrollment = WorkLinkEnrollment {
        organization_id: "019f0000-0000-7000-8000-00000000b001"
            .to_owned()
            .try_into()
            .expect("org"),
        machine_id: "019f0000-0000-7000-8000-00000000b002"
            .parse::<MachineId>()
            .expect("machine"),
        enrollment_id: "019f0000-0000-7000-8000-00000000b003"
            .to_owned()
            .try_into()
            .expect("enrollment"),
    };
    let router_run: RouterRunId = "019f0000-0000-7000-8000-00000000b004"
        .parse()
        .expect("router run");
    let central_session: CentralSessionId = "019f0000-0000-7000-8000-00000000b005"
        .parse()
        .expect("central session");

    let (attempt, registered) =
        make_registered_connection(&clock, &enrollment, &router_run).expect("registered");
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
        Arc::clone(&wait_log) as Arc<dyn switchboard_approval_custody::ApprovalWaitLogPort<String>>,
    ));
    let force_callbacks: Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks> =
        custody.clone();
    let _attached = wait_log.custody.set(Arc::downgrade(&force_callbacks));
    let settled_count = Arc::new(AtomicUsize::new(0));
    let callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> =
        Arc::new(ObservingCallbacks {
            inner: custody.clone(),
            settled_count: Arc::clone(&settled_count),
        });
    bridge.attach_callbacks(Arc::downgrade(&callbacks));

    let (_reg_tx, reg_rx) = watch::channel(Some(registered));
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
    assert!(custody.is_ready(), "bridge must drive custody to Ready");

    let binding = owner_values.allocate_session_binding(
        RequestId::try_from("019f0000-0000-7000-8000-00000000b010".to_owned()).expect("req"),
    );
    custody.register_session_binding(binding.clone(), "session-resume".to_owned());

    let make_ask = |idx: u16, label: &str| {
        let turn = ApprovalTurnId::parse(&format!("019f0000-0000-7000-8000-00000000c{idx:03x}"))
            .expect("turn");
        let nonce = RequestId::try_from(format!("019f0000-0000-7000-8000-00000000d{idx:03x}"))
            .expect("nonce");
        let scope = ApprovalScope::from_admitted_turn(
            binding.clone(),
            NonZeroU64::new(1).expect("run 1"),
            turn,
        );
        let ask = harness_values.admitted_ask(
            scope,
            nonce,
            sample_offer(label).expect("valid sample offer"),
        );
        let wait_id = ask.waiting_request().clone();
        (wait_id, ask)
    };

    let answer_call = |call: &CentralCall| -> CentralCallReply {
        let reply = if let CentralCall::Raise(envelope) = call {
            serde_json::from_value(json!({
                "call": "raise",
                "envelope": {
                    "target": envelope.target,
                    "body": RaiseReply::Receipt {
                        receipt: sample_raise_receipt(&envelope.body).expect("receipt"),
                    },
                }
            }))
            .ok()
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
            .ok()
        } else {
            None
        };
        reply.expect("only Raise and Stop calls are emitted in lane resume test")
    };

    // 1. Admit wait #0 and answer its Raise immediately so it is live on Central (0 lane slots used).
    let (wait0, ask0) = make_ask(0, "Wait 0 will stop");
    custody.admit_ask(ask0);
    let raised0 = central_calls
        .take_and_answer_next_for_test(&attempt, clock.clone(), answer_call)
        .expect("wait 0 Raise enqueued");
    let wait0_request_id = if let CentralCall::Raise(wait0_envelope) = raised0 {
        Some(wait0_envelope.body.request_id().clone())
    } else {
        None
    }
    .expect("expected Raise for wait 0");
    for _ in 0..128 {
        if settled_count.load(Ordering::SeqCst) >= 1
            && central_calls.in_flight_count_for_test() == 0
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        settled_count.load(Ordering::SeqCst),
        1,
        "wait #0 Raise settlement callback MUST finish inside custody before filling non-approval slots"
    );

    // 2. Fill ALL 8 slots of CentralCallHandle with 8 NON-approval `RegisterFleetSessionRpc`
    // calls submitted directly on the lane so freeing slots NEVER triggers approval
    // `on_attempt_settled_callback`; waking custody proves `subscribe_capacity_freed()` alone.
    let work_link = central_calls
        .registered_work_link()
        .expect("registered work link");
    let non_approval_deadline = clock
        .monotonic_now()
        .after(std::time::Duration::from_secs(30));
    let mut non_approval_calls = Vec::with_capacity(8);
    for slot in 1u16..=8u16 {
        let non_approval_call = RegisterFleetSessionRpc::work_request(
            enrollment.organization_id.clone(),
            serde_json::from_value(json!({
                "agentSessionId": format!("non-approval-session-{slot}"),
                "workspaceId": "019f0000-0000-7000-8000-00000000b020",
                "agentProgram": "claude",
                "sessionKind": {"kind": "ordinary"},
                "creator": {"kind": "routerOperator"},
                "mode": {"kind": "initial"},
            }))
            .expect("valid RegisterFleetSession payload"),
        );
        let accepted =
            match central_calls.submit_on(&work_link, non_approval_call, non_approval_deadline) {
                CentralCallSubmission::Accepted(accepted) => Some(accepted),
                CentralCallSubmission::RefusedByLink(_) | CentralCallSubmission::NotReached(_) => {
                    None
                }
            }
            .expect("non-approval call must occupy lane slot");
        non_approval_calls.push(accepted);
    }
    assert_eq!(
        central_calls.in_flight_count_for_test(),
        8,
        "all 8 DEL-13 lane slots must be occupied by non-approval calls"
    );
    let attempt_while_full = custody.next_call_attempt();

    // 3. Submit BOTH a blocked Raise AND an owed Stop for wait #0 while all 8 non-approval slots
    // occupy the lane. Because `settled_count == 1` already proved wait #0's Raise settlement task
    // completed before step 2, ZERO approval settlement tasks remain in flight!
    let (_wait9, ask9) = make_ask(9, "Wait 9 blocked by full lane");
    custody.admit_ask(ask9);
    custody.wait_ended(harness_values.wait_ended(wait0, MacWaitCause::TurnStopRequested));
    assert_eq!(
        custody.next_call_attempt(),
        attempt_while_full,
        "LaneFull on blocked Raise and owed Stop must roll back with ZERO phantom call attempts"
    );
    // Repeated capacity probes while still full must not accumulate any phantom attempts.
    for _ in 0..8 {
        custody.pump_due_calls();
        assert_eq!(custody.next_call_attempt(), attempt_while_full);
    }

    // 4. Free 2 NON-approval slots on the SAME continuously ready link (ZERO approval
    // `on_attempt_settled_callback`, ZERO manual `pump_due_calls()` calls!).
    // `ApprovalLinkBridge::run_generation` MUST wake exclusively from `subscribe_capacity_freed()`
    // and automatically publish BOTH wait #0's owed Stop AND wait #9's blocked Raise!
    drop(non_approval_calls.remove(0));
    drop(non_approval_calls.remove(0));

    for _ in 0..128 {
        if custody.next_call_attempt() == attempt_while_full + 2
            && central_calls.in_flight_count_for_test() == 8
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        settled_count.load(Ordering::SeqCst),
        1,
        "ZERO approval on_attempt_settled_callback may run while freeing non-approval slots"
    );
    assert_eq!(
        custody.next_call_attempt(),
        attempt_while_full + 2,
        "ApprovalLinkBridge::run_generation must wake solely from subscribe_capacity_freed() and resume BOTH owed Stop and blocked Raise with exact contiguous attempts"
    );

    // Drop the remaining 6 non-approval slots so only the 2 automatically-published approval calls
    // remain queued on CentralCallHandle, then verify BOTH wait #0's Stop AND wait #9's Raise!
    non_approval_calls.clear();
    assert_eq!(
        central_calls.in_flight_count_for_test(),
        2,
        "exactly the 2 automatically-resumed approval calls must remain in the lane"
    );
    let mut saw_wait0_stop = false;
    let mut saw_wait9_raise = false;
    while let Some(call) =
        central_calls.take_and_answer_next_for_test(&attempt, clock.clone(), answer_call)
    {
        if let CentralCall::Stop(envelope) = &call {
            let stop_req_id = match &envelope.body {
                StopRequest::Provider { request_id, .. }
                | StopRequest::UnprovenCall { request_id, .. } => request_id,
            };
            if stop_req_id == &wait0_request_id {
                saw_wait0_stop = true;
            }
        } else if let CentralCall::Raise(envelope) = &call
            && matches!(
                &envelope.body,
                Raise::ProviderApproval { offer, .. }
                    if offer.title.as_str() == "Wait 9 blocked by full lane"
            )
        {
            saw_wait9_raise = true;
        }
    }
    assert!(
        saw_wait0_stop,
        "owed Stop for wait 0 must publish automatically via ApprovalLinkBridge::run_generation"
    );
    assert!(
        saw_wait9_raise,
        "9th Raise must publish automatically via ApprovalLinkBridge::run_generation"
    );

    let _ = shutdown_tx.send(true);
    bridge_task.await.expect("bridge task clean shutdown");
}
