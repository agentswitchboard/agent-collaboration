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

#[derive(Default)]
struct EventCapture(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

struct FieldLine(String);

impl tracing::field::Visit for FieldLine {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for EventCapture {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = FieldLine(format!("{} ", event.metadata().level()));
        event.record(&mut line);
        self.0.lock().expect("captured lines").push(line.0);
    }
    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

#[test]
fn renewal_during_in_flight_call_preserves_logs_and_next_event_rules() {
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let subscriber = EventCapture(lines.clone());
    tracing::subscriber::with_default(subscriber, || {
        // 1. AuthorityLapsed after renewal while in flight waits for NextEvent and logs.
        let rig = TestRig::new(73);
        let link = rig.make_ready(1);
        let (wait, ask) = rig.make_ask(rig.binding.clone(), "lapsed after renew");
        rig.service.admit_ask(ask);
        let first = rig.link.raises()[0].call.clone();
        rig.service.accepted_renewal(&link.connection);
        assert_eq!(rig.link.raises().len(), 1);
        rig.service
            .on_attempt_settled(&wait, first, LinkAttemptDisposition::AuthorityLapsed);
        assert_eq!(rig.link.raises().len(), 1);
        assert_eq!(rig.service.next_retry_deadline(), None);
        {
            let recorded = lines.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("approval call missed")
                        && line.contains("number=First")),
                "missing missed log with attempt number: {recorded:?}"
            );
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("waiting for the next renewal or connection")),
                "missing wait-for-event log: {recorded:?}"
            );
        }
        lines.lock().unwrap().clear();

        // 2. Third attempt failing with a transient error after renewal grants three fresh tries
        //    and logs the try number without claiming to wait for the next event.
        rig.service.accepted_renewal(&link.connection);
        for expected_delay in [5_u64, 30] {
            let call = rig.link.raises().last().unwrap().call.clone();
            rig.service
                .on_attempt_settled(&wait, call, LinkAttemptDisposition::CentralFault);
            let due = rig.service.next_retry_deadline().unwrap();
            assert_eq!(
                due,
                rig.link
                    .now
                    .lock()
                    .unwrap()
                    .after(Duration::from_secs(expected_delay))
            );
            *rig.link.now.lock().unwrap() = due;
            rig.service.pump_due_calls();
        }
        lines.lock().unwrap().clear();
        let third = rig.link.raises().last().unwrap().call.clone();
        let count_before = rig.link.raises().len();
        rig.service.accepted_renewal(&link.connection);
        rig.service
            .on_attempt_settled(&wait, third, LinkAttemptDisposition::CentralFault);
        assert_eq!(rig.link.raises().len(), count_before + 1);
        {
            let recorded = lines.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("approval call missed")
                        && line.contains("number=Third")),
                "missing third-try missed log: {recorded:?}"
            );
            assert!(
                !recorded
                    .iter()
                    .any(|line| line.contains("waiting for the next renewal or connection")),
                "unexpected wait-for-event log after renewal granted fresh tries: {recorded:?}"
            );
        }
        lines.lock().unwrap().clear();

        // 3. InvalidCall on an in-flight Stop after renewal enters NextEvent and logs error.
        let latest = rig.link.raises().last().unwrap().clone();
        rig.service.on_attempt_settled(
            &wait,
            latest.call,
            LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
                receipt: sample_receipt(&latest.request),
            })),
        );
        rig.service.wait_ended(
            rig.harness_values
                .wait_ended(wait.clone(), MacWaitCause::TurnStopRequested),
        );
        let stop = rig.link.stops()[0].call.clone();
        rig.service.accepted_renewal(&link.connection);
        rig.service
            .on_attempt_settled(&wait, stop, LinkAttemptDisposition::InvalidCall);
        assert_eq!(rig.link.stops().len(), 1);
        assert_eq!(rig.service.next_retry_deadline(), None);
        {
            let recorded = lines.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("invalid approval call")
                        && line.contains("number=First")),
                "missing invalid call error log: {recorded:?}"
            );
        }
    });
}

#[test]
fn reconnect_during_in_flight_calls_preserves_logs_and_retries() {
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let subscriber = EventCapture(lines.clone());
    tracing::subscriber::with_default(subscriber, || {
        // 1. Old Raise settles with AnswerLost AFTER the new connection is ready: logs with
        //    attempt number and immediately sends on the new connection.
        let rig = TestRig::new(74);
        let link1 = rig.make_ready(1);
        let (wait, ask) = rig.make_ask(rig.binding.clone(), "reconnect raise");
        rig.service.admit_ask(ask);
        let call1 = rig.link.raises()[0].call.clone();
        assert!(
            rig.service
                .on_run_gate_event(RunGateEvent::ConnectionLost { link: link1 })
        );
        let link2 = rig.make_ready(2);
        assert_eq!(rig.link.raises().len(), 1);
        rig.service
            .on_attempt_settled(&wait, call1, LinkAttemptDisposition::AnswerLost);
        assert_eq!(rig.link.raises().len(), 2);
        assert_eq!(rig.link.raises()[1].call.link, link2);
        {
            let recorded = lines.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("approval call missed")
                        && line.contains("number=First")),
                "missing post-reconnect missed log: {recorded:?}"
            );
        }
        lines.lock().unwrap().clear();

        // 2. Old Raise settles with AuthorityLapsed BEFORE the new connection is ready: logs,
        //    then the new connection becoming ready clears NextEvent and sends immediately.
        let call2 = rig.link.raises()[1].call.clone();
        assert!(
            rig.service
                .on_run_gate_event(RunGateEvent::ConnectionLost { link: link2 })
        );
        rig.service
            .on_attempt_settled(&wait, call2, LinkAttemptDisposition::AuthorityLapsed);
        assert_eq!(rig.link.raises().len(), 2);
        let link3 = rig.make_ready(3);
        assert_eq!(rig.link.raises().len(), 3);
        assert_eq!(rig.link.raises()[2].call.link, link3);

        // 3. Old Raise settles with AuthorityLapsed AFTER the new connection is ready: logs
        //    and sends on the new connection at once. The lapse was the old connection's.
        let call3 = rig.link.raises()[2].call.clone();
        assert!(
            rig.service
                .on_run_gate_event(RunGateEvent::ConnectionLost { link: link3 })
        );
        let link4 = rig.make_ready(4);
        lines.lock().unwrap().clear();
        rig.service
            .on_attempt_settled(&wait, call3, LinkAttemptDisposition::AuthorityLapsed);
        assert_eq!(rig.link.raises().len(), 4);
        assert_eq!(rig.link.raises()[3].call.link, link4);
        {
            let recorded = lines.lock().unwrap();
            assert!(
                recorded
                    .iter()
                    .any(|line| line.contains("approval call missed")),
                "missing log of the old connection's lapse: {recorded:?}"
            );
            assert!(
                recorded
                    .iter()
                    .all(|line| !line.contains("waiting for the next renewal or connection")),
                "the call does not wait on a healthy connection: {recorded:?}"
            );
        }

        // 4. Old Stop still in flight across reconnect does not block the new connection's Stop.
        let call4 = rig.link.raises()[3].clone();
        rig.service.on_attempt_settled(
            &wait,
            call4.call,
            LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
                receipt: sample_receipt(&call4.request),
            })),
        );
        rig.service.wait_ended(
            rig.harness_values
                .wait_ended(wait, MacWaitCause::TurnStopRequested),
        );
        assert_eq!(rig.link.stops().len(), 1);
        assert!(
            rig.service
                .on_run_gate_event(RunGateEvent::ConnectionLost { link: link4 })
        );
        let link5 = rig.make_ready(5);
        assert_eq!(rig.link.stops().len(), 2);
        assert_eq!(rig.link.stops()[1].call.link, link5);
    });
}

#[path = "generated_approval_retry_test.rs"]
mod generated_approval_retry_test;
