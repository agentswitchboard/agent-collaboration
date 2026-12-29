//! Model sends from the ask, clock and link events. The scripted port records
//! even a capacity refusal, which never entered the lane or consumed a key.
use crate::harness::{
    TestRig, central_session, router_run, sample_decision_ending, sample_offer, sample_receipt,
    uuid_v7,
};
use approval_request_protocol::{ProviderHolder, ProviderStopCause};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use router_clock::ClockInstant;
use std::{collections::BTreeMap, time::Duration};
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks as _, CallKey, DeliverEndingReply, LinkAttempt,
    LinkAttemptDisposition, LinkCallAnswer, LinkDispatch, Raise, RaiseReply, RunGateEvent,
    StopReply, StopRequest, WaitingRequestId,
};
use switchboard_approval_ports::ProviderAskOffer;
use switchboard_approval_ports::{ApprovalCustodyPort as _, MacWaitCause};

type Counts = BTreeMap<&'static str, usize>;

#[derive(Clone, Copy, Debug)]
enum Outcome {
    Unsent,
    Lost,
    Fault,
    Lapsed,
    Invalid,
    Received,
    Refused,
}

#[derive(Clone, Copy, Debug)]
enum ReconnectOrder {
    BeforeReady,
    AfterReady,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Ask,
    Full,
    Free,
    Stop(usize),
    StopFull(usize),
    Answer(usize, Outcome),
    Due,
    Hour,
    Renew,
    Wrong,
    Reconnect(ReconnectOrder, Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Duty {
    Raise,
    Waiting,
    Stop,
    Closed,
}

struct Wait {
    id: WaitingRequestId,
    duty: Duty,
    exposed: bool,
    request: Raise,
    stops: Option<StopRequest>,
    open: Option<CallKey<u64>>,
    sent: u8,
    due: Option<u64>,
    next_event: bool,
    renewed: bool,
    stop_confirmed: bool,
}

impl Wait {
    fn reset(&mut self) {
        self.sent = 0;
        self.due = None;
        self.next_event = false;
        self.renewed = false;
    }

    fn note_event(&mut self) {
        if self.open.is_some() {
            self.renewed = true;
        } else {
            self.reset();
        }
    }

    fn finish_local(&mut self, cause: ProviderStopCause) {
        self.reset();
        self.duty = if self.exposed {
            self.stops = Some(StopRequest::Provider {
                request_id: self.request.request_id().clone(),
                router_run: self.request.router_run().clone(),
                contents_digest: self.request.contents_digest().expect("digest"),
                cause,
            });
            Duty::Stop
        } else {
            Duty::Closed
        };
    }

    fn settle(
        &mut self,
        outcome: Outcome,
        now: u64,
        on_ready_link: bool,
    ) -> LinkAttemptDisposition {
        use LinkAttemptDisposition as Result;
        match outcome {
            Outcome::Received if self.duty == Duty::Stop => {
                self.reset();
                self.duty = Duty::Closed;
                self.stop_confirmed = true;
                Result::Answered(LinkCallAnswer::Stop(StopReply::NotVisible {}))
            }
            Outcome::Received => {
                self.reset();
                self.exposed = true;
                self.duty = Duty::Waiting;
                Result::Answered(LinkCallAnswer::Raise(RaiseReply::Receipt {
                    receipt: sample_receipt(&self.request),
                }))
            }
            Outcome::Refused => {
                self.finish_local(ProviderStopCause::HolderRefusedLocally);
                Result::Answered(LinkCallAnswer::Raise(RaiseReply::TooManyOutstanding {}))
            }
            Outcome::Invalid if self.duty == Duty::Raise => {
                self.finish_local(ProviderStopCause::HolderRefusedLocally);
                Result::InvalidCall
            }
            Outcome::Invalid => self.failed(Result::InvalidCall, now, on_ready_link),
            Outcome::Lapsed => self.failed(Result::AuthorityLapsed, now, on_ready_link),
            Outcome::Unsent => self.failed(Result::NotReached, now, on_ready_link),
            Outcome::Lost => self.failed(Result::AnswerLost, now, on_ready_link),
            Outcome::Fault => self.failed(Result::CentralFault, now, on_ready_link),
        }
    }

    fn failed(
        &mut self,
        disposition: LinkAttemptDisposition,
        now: u64,
        on_ready_link: bool,
    ) -> LinkAttemptDisposition {
        if !matches!(disposition, LinkAttemptDisposition::NotReached) {
            self.exposed = true;
        }
        assert!(
            self.sent >= 1 && self.sent <= 3,
            "open call settled with invalid attempt count {}",
            self.sent
        );
        let renewed = std::mem::take(&mut self.renewed);
        let wait_for_link = matches!(disposition, LinkAttemptDisposition::InvalidCall)
            || (on_ready_link && matches!(disposition, LinkAttemptDisposition::AuthorityLapsed));
        if wait_for_link {
            self.next_event = true;
        } else if renewed {
            self.reset();
        } else if self.sent == 3 {
            self.next_event = true;
        } else {
            self.due = Some(now + if self.sent == 1 { 5 } else { 30 });
        }
        disposition
    }
}

struct Driver {
    rig: TestRig,
    link: LinkAttempt<u64>,
    waits: Vec<Wait>,
    used: Vec<CallKey<u64>>,
    now: u64,
    lane_full: bool,
}

impl Driver {
    fn new() -> Self {
        let rig = TestRig::new(81);
        let link = rig.make_ready(1);
        Self {
            rig,
            link,
            waits: vec![],
            used: vec![],
            now: 0,
            lane_full: false,
        }
    }

    fn compare(&mut self) {
        let raises = std::mem::take(&mut *self.rig.link.raises.lock().expect("lock"));
        let stops = std::mem::take(&mut *self.rig.link.stops.lock().expect("lock"));
        let mut expected = 0;
        for wait in &mut self.waits {
            if wait.open.is_some()
                || wait.next_event
                || wait.due.is_some()
                || matches!(wait.duty, Duty::Waiting | Duty::Closed)
            {
                continue;
            }
            expected += 1;
            let call = if wait.duty == Duty::Raise {
                let send = raises
                    .iter()
                    .find(|r| r.waiting_request == wait.id)
                    .expect("the raise was sent");
                assert_eq!(wait.request, send.request);
                &send.call
            } else {
                let send = stops
                    .iter()
                    .find(|r| r.waiting_request == wait.id)
                    .expect("the stop was sent");
                assert_eq!(wait.stops.as_ref(), Some(&send.request));
                &send.call
            };
            assert_eq!(call.link, self.link);
            if !self.lane_full {
                assert!(!self.used.contains(call), "reused call {call:?}");
                self.used.push(call.clone());
                wait.sent += 1;
                assert!(wait.sent <= 3, "more than three sends for {:?}", wait.id);
                wait.open = Some(call.clone());
            }
        }
        assert_eq!(
            raises.len() + stops.len(),
            expected,
            "unexpected sends: {raises:?} {stops:?}"
        );
        let deadline = self.waits.iter().filter_map(|w| w.due).min();
        assert_eq!(
            self.rig.service.next_retry_deadline(),
            deadline.map(|n| ClockInstant::ZERO.after(Duration::from_secs(n)))
        );
    }

    fn stale_stop_disposition(outcome: Outcome) -> LinkAttemptDisposition {
        match outcome {
            Outcome::Received => {
                LinkAttemptDisposition::Answered(LinkCallAnswer::Stop(StopReply::NotVisible {}))
            }
            Outcome::Invalid => LinkAttemptDisposition::InvalidCall,
            Outcome::Lapsed => LinkAttemptDisposition::AuthorityLapsed,
            Outcome::Unsent => LinkAttemptDisposition::NotReached,
            Outcome::Fault => LinkAttemptDisposition::CentralFault,
            Outcome::Lost | Outcome::Refused => LinkAttemptDisposition::AnswerLost,
        }
    }

    fn reconnect(&mut self, order: ReconnectOrder, outcome: Outcome, counts: &mut Counts) {
        assert!(
            self.rig
                .service
                .on_run_gate_event(RunGateEvent::ConnectionLost {
                    link: self.link.clone()
                })
        );
        match order {
            ReconnectOrder::BeforeReady => {
                let mut settled_any = false;
                for wait in &mut self.waits {
                    if let Some(call) = wait.open.take() {
                        settled_any = true;
                        let disposition = if wait.duty == Duty::Raise {
                            wait.settle(outcome, self.now, false)
                        } else {
                            Self::stale_stop_disposition(outcome)
                        };
                        self.rig
                            .service
                            .on_attempt_settled(&wait.id, call, disposition);
                    }
                    wait.reset();
                }
                self.link = self.rig.make_ready(self.link.connection + 1);
                if settled_any {
                    *counts.entry("settle before ready").or_default() += 1;
                }
            }
            ReconnectOrder::AfterReady => {
                let mut retired_stops = Vec::new();
                for wait in &mut self.waits {
                    if wait.duty == Duty::Stop {
                        if let Some(call) = wait.open.take() {
                            retired_stops.push((wait.id.clone(), call));
                        }
                        wait.reset();
                    } else {
                        wait.note_event();
                    }
                }
                self.link = self.rig.make_ready(self.link.connection + 1);
                self.compare();
                let mut settled_any = false;
                for (id, call) in retired_stops {
                    settled_any = true;
                    self.rig.service.on_attempt_settled(
                        &id,
                        call,
                        Self::stale_stop_disposition(outcome),
                    );
                }
                for wait in &mut self.waits {
                    if wait
                        .open
                        .as_ref()
                        .is_some_and(|call| call.link != self.link)
                    {
                        let call = wait.open.take().expect("open call on old link");
                        settled_any = true;
                        if matches!(outcome, Outcome::Lapsed) {
                            *counts.entry("old lapse after ready").or_default() += 1;
                        }
                        let disposition = wait.settle(outcome, self.now, false);
                        self.rig
                            .service
                            .on_attempt_settled(&wait.id, call, disposition);
                    }
                }
                if settled_any {
                    *counts.entry("settle after ready").or_default() += 1;
                }
            }
        }
    }

    fn apply(&mut self, step: Step, counts: &mut Counts) {
        if self.lane_full && !matches!(step, Step::Free) {
            return;
        }
        let label = match step {
            Step::Ask | Step::Full => {
                if self.waits.len() == 12 {
                    return;
                }
                self.lane_full = matches!(step, Step::Full);
                let attempt = self.rig.service.next_call_attempt();
                if self.lane_full {
                    *self.rig.link.next_raise_dispatch.lock().expect("lock") =
                        Some(LinkDispatch::CapacityFull);
                }
                let title = format!("ask {}", self.waits.len());
                let (id, ask) = self.rig.make_ask(self.rig.binding.clone(), &title);
                let offer = match sample_offer(&title) {
                    ProviderAskOffer::ProviderApproval { offer } => Some(offer),
                    ProviderAskOffer::ToolRequest { .. }
                    | ProviderAskOffer::ProviderQuestion { .. } => None,
                }
                .expect("scripted approval ask");
                // The fixture's sequential mint starts at run_seed * 10_000 + 1.
                let request = Raise::ProviderApproval {
                    request_id: uuid_v7(
                        810_001 + u64::try_from(self.waits.len()).expect("small count"),
                    )
                    .parse()
                    .expect("request id"),
                    holder: ProviderHolder {
                        session_id: central_session(500),
                        router_run: router_run(81),
                    },
                    offer,
                };
                self.rig.service.admit_ask(ask);
                self.waits.push(Wait {
                    id,
                    duty: Duty::Raise,
                    exposed: false,
                    request,
                    stops: None,
                    open: None,
                    sent: 0,
                    due: None,
                    next_event: false,
                    renewed: false,
                    stop_confirmed: false,
                });
                if self.lane_full {
                    assert_eq!(self.rig.service.next_call_attempt(), attempt);
                    "full"
                } else {
                    "ask"
                }
            }
            Step::Free => {
                if !self.lane_full {
                    return;
                }
                self.lane_full = false;
                self.rig.service.pump_due_calls();
                "free"
            }
            Step::Stop(index) | Step::StopFull(index) => {
                let Some(w) = self.waits.get_mut(index) else {
                    return;
                };
                if !matches!(w.duty, Duty::Raise | Duty::Waiting) || w.open.is_some() {
                    return;
                }
                let full = matches!(step, Step::StopFull(_));
                if full && !w.exposed {
                    return;
                }
                let attempt = self.rig.service.next_call_attempt();
                if full {
                    *self.rig.link.next_stop_dispatch.lock().expect("lock") =
                        Some(LinkDispatch::CapacityFull);
                    self.lane_full = true;
                }
                self.rig.service.wait_ended(
                    self.rig
                        .harness_values
                        .wait_ended(w.id.clone(), MacWaitCause::TurnStopRequested),
                );
                w.finish_local(ProviderStopCause::TurnStopped);
                if full {
                    assert_eq!(self.rig.service.next_call_attempt(), attempt);
                    "stop full"
                } else {
                    "stop"
                }
            }
            Step::Answer(index, outcome) => {
                let Some(w) = self.waits.get_mut(index) else {
                    return;
                };
                if w.duty == Duty::Stop && matches!(outcome, Outcome::Refused) {
                    return;
                }
                let Some(call) = w.open.take() else {
                    return;
                };
                let stop = w.duty == Duty::Stop;
                let was_renewed = w.renewed;
                let on_ready_link = call.link == self.link;
                let disposition = w.settle(outcome, self.now, on_ready_link);
                if was_renewed {
                    match disposition {
                        LinkAttemptDisposition::AuthorityLapsed
                        | LinkAttemptDisposition::InvalidCall => {
                            *counts.entry("renewed wait").or_default() += 1;
                        }
                        LinkAttemptDisposition::NotReached
                        | LinkAttemptDisposition::AnswerLost
                        | LinkAttemptDisposition::CentralFault => {
                            *counts.entry("renewed retry").or_default() += 1;
                        }
                        LinkAttemptDisposition::Answered(_) => {}
                    }
                }
                self.rig
                    .service
                    .on_attempt_settled(&w.id, call, disposition);
                match outcome {
                    Outcome::Unsent => "unsent",
                    Outcome::Lost => "lost",
                    Outcome::Fault => "fault",
                    Outcome::Lapsed => "lapsed",
                    Outcome::Invalid => "invalid",
                    Outcome::Refused => "refused",
                    Outcome::Received if stop => "stop confirmed",
                    Outcome::Received => "receipt",
                }
            }
            Step::Due | Step::Hour => {
                if matches!(step, Step::Due) {
                    let Some(next) = self.waits.iter().filter_map(|w| w.due).min() else {
                        return;
                    };
                    self.now = next;
                } else {
                    self.now += 3600;
                }
                for wait in &mut self.waits {
                    if wait.due.is_some_and(|n| n <= self.now) {
                        wait.due = None;
                    }
                }
                *self.rig.link.now.lock().expect("lock") =
                    ClockInstant::ZERO.after(Duration::from_secs(self.now));
                self.rig.service.pump_due_calls();
                if matches!(step, Step::Due) {
                    "due"
                } else {
                    "hour"
                }
            }
            Step::Wrong => {
                self.rig.service.accepted_renewal(&0);
                "wrong renewal"
            }
            Step::Renew => {
                if self.waits.iter().any(|wait| wait.open.is_some()) {
                    *counts.entry("renew in flight").or_default() += 1;
                }
                for wait in &mut self.waits {
                    wait.note_event();
                }
                self.rig.service.accepted_renewal(&self.link.connection);
                "renew"
            }
            Step::Reconnect(order, outcome) => {
                self.reconnect(order, outcome, counts);
                "reconnect"
            }
        };
        self.compare();
        *counts.entry(label).or_default() += 1;
    }

    fn drain(mut self, counts: &mut Counts) {
        if self.lane_full {
            self.apply(Step::Free, counts);
        }
        self.apply(
            Step::Reconnect(ReconnectOrder::BeforeReady, Outcome::Lost),
            counts,
        );
        for i in 0..self.waits.len() {
            self.apply(Step::Answer(i, Outcome::Received), counts);
        }
        for wait in &mut self.waits {
            if wait.duty == Duty::Waiting {
                let ending = sample_decision_ending(&wait.request, 1);
                assert_eq!(
                    self.rig.service.handle_deliver_ending(
                        self.rig.authority.clone(),
                        self.link.clone(),
                        ending
                    ),
                    Some(DeliverEndingReply::Received {})
                );
                wait.duty = Duty::Closed;
            }
            assert_eq!(wait.duty, Duty::Closed);
            assert_eq!(wait.stops.is_some(), wait.stop_confirmed);
        }
        self.compare();
        let replies = self.rig.harness.take_submissions();
        assert_eq!(replies.len(), self.waits.len());
        for wait in self.waits {
            assert_eq!(
                replies
                    .iter()
                    .filter(|r| r.waiting_request == wait.id)
                    .count(),
                1
            );
        }
        assert_eq!(self.rig.service.outstanding_count(), 0);
        assert_eq!(self.rig.service.next_retry_deadline(), None);
    }
}

fn script(case: &TestCase) -> Vec<Step> {
    use Outcome::{Fault, Invalid, Lapsed, Lost, Received, Refused, Unsent};
    use ReconnectOrder::{AfterReady, BeforeReady};
    use Step::{Answer, Ask, Due, Free, Full, Hour, Reconnect, Renew, Stop, StopFull, Wrong};
    let mut steps = Vec::new();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(75)) {
        let index = case.draw(gs::integers::<usize>().max_value(3));
        let result = case.draw(gs::sampled_from(vec![
            Fault, Invalid, Lapsed, Lost, Received, Received, Refused, Unsent,
        ]));
        let order = case.draw(gs::sampled_from(vec![BeforeReady, AfterReady]));
        let step = case.draw(gs::sampled_from(vec![
            Ask,
            Ask,
            Full,
            Due,
            Due,
            Hour,
            Wrong,
            Renew,
            Renew,
            Reconnect(order, result),
            Stop(index),
            Stop(index),
            StopFull(index),
            Answer(index, result),
            Answer(index, result),
            Answer(index, result),
            Answer(index, result),
        ]));
        steps.push(step);
        if matches!(step, Full | StopFull(_)) {
            steps.push(Free);
        }
    }
    steps
}

#[test]
fn scripted_approval_calls_obey_per_event_budgets_and_drain() {
    use Outcome::{Fault, Invalid, Lapsed, Lost, Received, Refused, Unsent};
    use ReconnectOrder::BeforeReady;
    use Step::{Answer, Ask, Due, Free, Full, Hour, Reconnect, Renew, Stop, StopFull, Wrong};
    let steps = vec![
        Full,
        Free,
        Answer(0, Unsent),
        Due,
        Answer(0, Lost),
        Due,
        Answer(0, Fault),
        Wrong,
        Hour,
        Renew,
        Answer(0, Received),
        StopFull(0),
        Free,
        Answer(0, Fault),
        Due,
        Answer(0, Invalid),
        Reconnect(BeforeReady, Lost),
        Answer(0, Received),
        Ask,
        Answer(1, Lapsed),
        Renew,
        Answer(1, Invalid),
        Ask,
        Answer(2, Refused),
        Ask,
        Answer(3, Received),
        Stop(3),
        Ask,
    ];
    let mut counts = Counts::new();
    let mut driver = Driver::new();
    for step in steps {
        driver.apply(step, &mut counts);
    }
    driver.drain(&mut counts);
}

#[test]
fn generated_approval_calls_obey_per_event_budgets_and_drain() {
    let mut counts = Counts::new();
    Hegel::new(|case| {
        let steps = script(&case);
        case.note(&format!("{steps:?}"));
        let mut driver = Driver::new();
        for step in steps {
            driver.apply(step, &mut counts);
        }
        driver.drain(&mut Counts::new());
    })
    .settings(Settings::new().test_cases(200).seed(Some(4801)))
    .run();
    eprintln!("custody {counts:?}");
    for label in [
        "ask",
        "stop",
        "stop full",
        "full",
        "free",
        "unsent",
        "lost",
        "fault",
        "lapsed",
        "invalid",
        "receipt",
        "refused",
        "stop confirmed",
        "due",
        "hour",
        "renew",
        "renew in flight",
        "renewed wait",
        "renewed retry",
        "wrong renewal",
        "reconnect",
        "settle before ready",
        "settle after ready",
        "old lapse after ready",
    ] {
        assert!(counts.contains_key(label), "unreached: {label}");
    }
}
