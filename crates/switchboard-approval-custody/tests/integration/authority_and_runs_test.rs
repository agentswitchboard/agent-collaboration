//! V11 rows 6 & 9: RunNotRegistered retirement, AuthorityEnded fencing, and replaced holder isolation.

use approval_request_protocol::{DeliverEndingReply, RaiseReply, RunRefusal, StopReply};
use switchboard_approval_custody::{LinkAttemptDisposition, LinkCallAnswer, RunGateEvent};
use switchboard_approval_ports::{ApprovalCustodyPort as _, MacWaitCause};

use crate::harness::{TestRig, sample_decision_ending, sample_receipt};

#[test]
fn run_not_registered_retires_connection_while_keeping_waits_and_owed_stops() {
    let rig = TestRig::new(20);
    let link1 = rig.make_ready(1);

    // Wait 1: admitted & has an owed Stop.
    let (w1, ask1) = rig.make_ask(rig.binding.clone(), "Owed stop wait");
    rig.service.admit_ask(ask1);
    let raise1 = rig.link.raises()[0].clone();
    rig.service.on_attempt_settled(
        &w1,
        raise1.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise1.request),
        })),
    );
    rig.service.wait_ended(
        rig.harness_values
            .wait_ended(w1.clone(), MacWaitCause::AgentAskWithdrawn),
    );
    assert_eq!(rig.link.stops().len(), 1);
    let stop1 = rig.link.stops()[0].clone();

    // Wait 2: raising when Central replies RunNotRegistered.
    let (w2, ask2) = rig.make_ask(rig.binding.clone(), "Raising wait");
    rig.service.admit_ask(ask2);
    let raise2 = rig.link.raises()[1].clone();

    rig.service.on_attempt_settled(
        &w2,
        raise2.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::AuthorityRefused {
            refusal: RunRefusal::RunNotRegistered {},
        })),
    );

    // Readiness withdrawn, connection retired, waits & owed stop preserved!
    assert!(!rig.service.is_ready());
    assert_eq!(rig.link.retired_links(), vec![link1]);
    assert_eq!(rig.service.outstanding_count(), 2);
    assert_eq!(rig.harness.submission_count(), 0);

    // Re-register the same run on connection 2 -> BOTH owed stop and unsent raise are re-published!
    let _link2 = rig.make_ready(2);
    assert!(rig.service.is_ready());
    assert_eq!(rig.link.raises().len(), 3);
    assert_eq!(rig.link.raises()[2].waiting_request, w2);
    assert_eq!(rig.link.stops().len(), 2);
    assert_eq!(rig.link.stops()[1].waiting_request, w1);
    assert_ne!(rig.link.stops()[1].call, stop1.call);
}

#[test]
fn terminal_run_refusal_fences_every_wait_before_any_queued_write_can_start() {
    let rig = TestRig::new(21);
    let link = rig.make_ready(1);

    let (w1, ask1) = rig.make_ask(rig.binding.clone(), "Wait 1");
    let (w2, ask2) = rig.make_ask(rig.binding.clone(), "Wait 2");
    rig.service.admit_ask(ask1);
    rig.service.admit_ask(ask2);
    let raise1 = rig.link.raises()[0].clone();
    let raise2 = rig.link.raises()[1].clone();

    // Receipt on w1; then deliver ending and during ack trigger RunRetired on w2!
    rig.service.on_attempt_settled(
        &w1,
        raise1.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise1.request),
        })),
    );
    let ending1 = sample_decision_ending(&raise1.request, 1);
    let reply =
        rig.service
            .handle_deliver_ending_with_ack(rig.authority.clone(), link, ending1, |ack| {
                assert_eq!(ack, DeliverEndingReply::Received {});
                // Authority ends BEFORE w1's write starts!
                rig.service.on_attempt_settled(
                    &w2,
                    raise2.call.clone(),
                    LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(
                        RaiseReply::AuthorityRefused {
                            refusal: RunRefusal::RunRetired {},
                        },
                    )),
                );
            });
    assert_eq!(reply, Some(DeliverEndingReply::Received {}));
    // Fence won before StartWrite: ZERO submissions written to harness; both waits released!
    assert_eq!(rig.harness.submission_count(), 0);
    let releases = rig.harness.releases.lock().expect("lock").clone();
    assert!(releases.contains(&w1));
    assert!(releases.contains(&w2));
    assert_eq!(rig.service.outstanding_count(), 0);

    // Any new ask after authority ended is fenced immediately with zero writes and zero raises.
    let (w3, ask3) = rig.make_ask(rig.binding.clone(), "After authority ended");
    rig.service.admit_ask(ask3);
    assert_eq!(rig.harness.submission_count(), 0);
    assert!(rig.harness.releases.lock().expect("lock").contains(&w3));
}

#[test]
fn replaced_holder_gets_fresh_run_and_old_runs_ending_reaches_nothing() {
    let old_rig = TestRig::new(30);
    let _old_link = old_rig.make_ready(1);
    let (old_wait, old_ask) = old_rig.make_ask(old_rig.binding.clone(), "Old run ask");
    old_rig.service.admit_ask(old_ask);
    let old_raise = old_rig.link.raises()[0].clone();
    old_rig.service.on_attempt_settled(
        &old_wait,
        old_raise.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&old_raise.request),
        })),
    );

    // Holder is replaced: new service gets a fresh RouterRunId and starts with empty in-memory state.
    let new_rig = TestRig::new(31);
    let new_link = new_rig.make_ready(1);
    assert_ne!(old_rig.authority.router_run, new_rig.authority.router_run);
    assert_eq!(new_rig.service.outstanding_count(), 0);

    // An ending addressed to the old run is discarded (ignored) by the new holder.
    let old_ending = sample_decision_ending(&old_raise.request, 1);
    assert_eq!(
        new_rig.service.handle_deliver_ending(
            old_rig.authority.clone(),
            new_link.clone(),
            old_ending.clone(),
        ),
        None
    );
    // Even if addressed to the new run's authority, the old request ID is NotHeld.
    assert_eq!(
        new_rig
            .service
            .handle_deliver_ending(new_rig.authority.clone(), new_link, old_ending),
        Some(DeliverEndingReply::NotHeld {})
    );
    assert_eq!(new_rig.harness.submission_count(), 0);

    // AuthenticatedEnrollmentEnded on old holder fences its wait cleanly.
    assert!(
        old_rig
            .service
            .on_run_gate_event(RunGateEvent::AuthenticatedEnrollmentEnded {
                enrollment: old_rig.authority.enrollment.clone(),
            })
    );
    assert_eq!(old_rig.service.outstanding_count(), 0);
    assert_eq!(old_rig.harness.submission_count(), 0);

    // Verify StopReply::AuthorityRefused(EnrollmentEnded) also fences cleanly on a fresh rig.
    let rig_stop = TestRig::new(32);
    let _link_s = rig_stop.make_ready(1);
    let (w_s, ask_s) = rig_stop.make_ask(rig_stop.binding.clone(), "Stop refusal");
    rig_stop.service.admit_ask(ask_s);
    let raise_s = rig_stop.link.raises()[0].clone();
    rig_stop.service.on_attempt_settled(
        &w_s,
        raise_s.call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
            receipt: sample_receipt(&raise_s.request),
        })),
    );
    rig_stop.service.wait_ended(
        rig_stop
            .harness_values
            .wait_ended(w_s.clone(), MacWaitCause::AgentAskWithdrawn),
    );
    let stop_call = rig_stop.link.stops()[0].call.clone();
    rig_stop.service.on_attempt_settled(
        &w_s,
        stop_call,
        LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(StopReply::AuthorityRefused {
            refusal: RunRefusal::EnrollmentEnded {},
        })),
    );
    assert!(!rig_stop.service.is_ready());
    assert_eq!(rig_stop.service.outstanding_count(), 0);
}

#[test]
fn queued_raise_cannot_cross_terminal_authority_fence() {
    use std::sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    };
    use switchboard_approval_custody::{
        ApprovalCustodyService, CallAttempt, CallKey, CustodyObserver, DialAttempt, LinkAttempt,
        RegisterRunReply, RunAuthority,
    };
    use switchboard_approval_ports::{
        ApprovalScope, SessionBindingCustodyPort as _, approval_value_builders,
    };

    type Service = ApprovalCustodyService<
        crate::harness::ScriptedHarness,
        crate::harness::ScriptedLink,
        crate::harness::ScriptedSessionRecord,
        crate::harness::SequentialIdMint,
    >;

    struct FenceBeforeDispatchObserver {
        enrollment: String,
        service: OnceLock<Arc<Service>>,
        fired: AtomicBool,
    }

    impl CustodyObserver for FenceBeforeDispatchObserver {
        fn before_wire_dispatch(&self) {
            if !self.fired.swap(true, Ordering::SeqCst)
                && let Some(service) = self.service.get()
            {
                let _ = service.on_run_gate_event(RunGateEvent::AuthenticatedEnrollmentEnded {
                    enrollment: self.enrollment.clone(),
                });
            }
        }
    }

    let (harness_values, custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = crate::harness::ScriptedHarness::new(Arc::clone(&harness_values));
    let link = crate::harness::ScriptedLink::default();
    let sessions = crate::harness::ScriptedSessionRecord::default();
    let authority = RunAuthority {
        enrollment: "enr-fence".to_owned(),
        router_run: crate::harness::router_run(40),
    };
    let observer = Arc::new(FenceBeforeDispatchObserver {
        enrollment: authority.enrollment.clone(),
        service: OnceLock::new(),
        fired: AtomicBool::new(false),
    });
    let wait_log = crate::harness::ForcingWaitLog::default();
    let service = Arc::new(ApprovalCustodyService::with_observer(
        authority.clone(),
        custody_values,
        harness.clone(),
        link.clone(),
        sessions.clone(),
        crate::harness::SequentialIdMint::starting_at(40_000),
        Arc::clone(&observer) as Arc<dyn CustodyObserver>,
        Arc::new(wait_log.clone()),
    ));
    wait_log.attach(
        &(Arc::clone(&service)
            as Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>),
    );
    assert!(observer.service.set(Arc::clone(&service)).is_ok());

    let binding = owner_values.allocate_session_binding(crate::harness::request_nonce(401));
    sessions.set("session-fence", Some(crate::harness::central_session(540)));
    service.register_session_binding(binding.clone(), "session-fence".to_owned());

    let link_attempt = LinkAttempt {
        connection: 1,
        dial: DialAttempt::new(1),
    };
    let reg_call = CallKey {
        link: link_attempt.clone(),
        attempt: CallAttempt::new(1),
    };
    assert!(service.on_run_gate_event(RunGateEvent::DialStarted {
        link: link_attempt.clone(),
    }));
    assert!(service.on_run_gate_event(RunGateEvent::Welcome {
        authority,
        link: link_attempt,
    }));
    assert!(
        service.on_run_gate_event(RunGateEvent::PublishRegistration {
            call: reg_call.clone(),
        })
    );
    assert!(service.on_run_gate_event(RunGateEvent::RegistrationReply {
        call: reg_call,
        reply: RegisterRunReply::Registered {},
    }));

    let scope = ApprovalScope::from_admitted_turn(
        binding,
        std::num::NonZeroU64::new(1).expect("run 1"),
        crate::harness::turn_id(402),
    );
    let ask = harness_values.admitted_ask(
        scope,
        crate::harness::request_nonce(40_402),
        crate::harness::sample_offer("Must not cross terminal fence"),
    );
    let wait_id = ask.waiting_request().clone();
    service.admit_ask(ask);

    assert!(observer.fired.load(Ordering::SeqCst));
    assert!(
        link.raises().is_empty(),
        "planned Raise must be blocked at the locked gate check after a terminal fence"
    );
    assert_eq!(harness.submission_count(), 0);
    assert!(harness.releases.lock().expect("lock").contains(&wait_id));
    assert_eq!(service.outstanding_count(), 0);
}
