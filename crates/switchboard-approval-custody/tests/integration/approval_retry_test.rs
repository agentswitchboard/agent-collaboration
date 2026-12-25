use super::*;

#[test]
fn invalid_raise_cancels_once_and_retains_cleanup_after_uncertain_exposure() {
    for exposed in [false, true] {
        let rig = TestRig::new(71);
        let link = rig.make_ready(1);
        let (wait, ask) = rig.make_ask(rig.binding.clone(), "invalid call");
        rig.service.admit_ask(ask);
        if exposed {
            rig.service.on_attempt_settled(
                &wait,
                rig.link.raises()[0].call.clone(),
                LinkAttemptDisposition::AnswerLost,
            );
            *rig.link.now.lock().unwrap() = rig.service.next_retry_deadline().unwrap();
            rig.service.pump_due_calls();
        }
        let call = rig.link.raises().last().unwrap().call.clone();
        rig.service
            .on_attempt_settled(&wait, call, LinkAttemptDisposition::InvalidCall);
        let answers = rig.harness.take_submissions();
        assert_eq!(answers.len(), 1);
        assert_eq!(
            answers[0].reply,
            ReplyKind::LocalRefusal(LocalApprovalRefusal::RaiseRefused(
                TerminalRaiseRefusal::InvalidCall
            ))
        );
        assert_eq!(rig.link.stops().len(), usize::from(exposed));
        if exposed {
            rig.service.on_attempt_settled(
                &wait,
                rig.link.stops()[0].call.clone(),
                LinkAttemptDisposition::InvalidCall,
            );
            assert_eq!(rig.link.stops().len(), 1);
        }
        assert_eq!(rig.service.next_retry_deadline(), None);
        rig.service.accepted_renewal(&link.connection);
        assert_eq!(rig.link.raises().len(), 1 + usize::from(exposed));
        assert_eq!(rig.link.stops().len(), 2 * usize::from(exposed));
        assert_eq!(rig.harness.submission_count(), 0);
    }
}

#[test]
fn five_failed_events_and_a_quiet_hour_do_not_lose_a_raise_or_stop() {
    let rig = TestRig::new(72);
    let link = rig.make_ready(1);
    let (wait, ask) = rig.make_ask(rig.binding.clone(), "renewal");
    rig.service.admit_ask(ask);
    let original = rig.link.raises()[0].request.clone();
    for stop in [false, true] {
        let count = || {
            if stop {
                rig.link.stops().len()
            } else {
                rig.link.raises().len()
            }
        };
        for event in 0..5 {
            for (index, delay) in [5, 30, 0].into_iter().enumerate() {
                let call = if stop {
                    rig.link.stops().last().unwrap().call.clone()
                } else {
                    rig.link.raises().last().unwrap().call.clone()
                };
                let before = count();
                assert_eq!(before, event * 3 + index + 1);
                rig.service
                    .on_attempt_settled(&wait, call, LinkAttemptDisposition::CentralFault);
                rig.service.pump_due_calls();
                assert_eq!(count(), before);
                let now = *rig.link.now.lock().unwrap();
                if delay > 0 {
                    let due = now.after(Duration::from_secs(delay));
                    assert_eq!(rig.service.next_retry_deadline(), Some(due));
                    *rig.link.now.lock().unwrap() = due;
                    rig.service.pump_due_calls();
                } else {
                    assert_eq!(rig.service.next_retry_deadline(), None);
                    *rig.link.now.lock().unwrap() = now.after(Duration::from_secs(3600));
                    rig.service.pump_due_calls();
                    rig.service.accepted_renewal(&99);
                    assert_eq!(count(), before);
                    rig.service.accepted_renewal(&link.connection);
                }
            }
        }
        assert_eq!(count(), 16);
        if stop {
            let calls = rig.link.stops();
            assert!(
                calls
                    .windows(2)
                    .all(|pair| pair[0].request == pair[1].request && pair[0].call != pair[1].call)
            );
            rig.service.on_attempt_settled(
                &wait,
                calls[15].call.clone(),
                LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(StopReply::NotVisible {})),
            );
        } else {
            let calls = rig.link.raises();
            assert!(calls.iter().all(|call| call.request == original));
            assert!(calls.windows(2).all(|pair| pair[0].call != pair[1].call));
            rig.service.on_attempt_settled(
                &wait,
                calls[15].call.clone(),
                LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
                    receipt: sample_receipt(&original),
                })),
            );
            rig.service.wait_ended(
                rig.harness_values
                    .wait_ended(wait.clone(), MacWaitCause::TurnStopRequested),
            );
            assert_eq!(rig.harness.submission_count(), 1);
        }
    }
    assert_eq!(rig.service.outstanding_count(), 0);
    assert_eq!(rig.service.next_retry_deadline(), None);
}

#[path = "generated_approval_retry_test.rs"]
mod generated_approval_retry_test;
