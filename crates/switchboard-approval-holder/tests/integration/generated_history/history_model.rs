//! The independent facts a generated gate and wait history must match, written from the
//! approval design rather than from the product state machines.

use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, HolderStopCause, InvalidApprovalEnding,
    ProviderStopCause, Raise, RaiseReply, RegisterRunReply, RegisterRunRequest, RunRefusal,
    StopReply, StopRequest,
};
use switchboard_approval_holder::waiting_request::{
    LocalNegative, ProviderReply, RaiseRefusal, WriterOutcome,
};
use switchboard_run_gate::{AuthorityEnd, CallAttempt, CallKey, LinkAttempt};

use super::super::fixtures::{GateEffect, GateEvent, RESPONDER, RequestEffect, authority, raise};

pub(super) const STOP: HolderStopCause = HolderStopCause::TurnStopped;
pub(super) const LOST: HolderStopCause = HolderStopCause::ProviderConnectionLost;

const fn provider_cause(cause: HolderStopCause) -> ProviderStopCause {
    match cause {
        HolderStopCause::TurnStopped => ProviderStopCause::TurnStopped,
        HolderStopCause::AskReplaced => ProviderStopCause::AskReplaced,
        HolderStopCause::AskWithdrawn => ProviderStopCause::AskWithdrawn,
        HolderStopCause::SessionClosed => ProviderStopCause::SessionClosed,
        HolderStopCause::ProviderConnectionLost => ProviderStopCause::ProviderConnectionLost,
        HolderStopCause::HolderRefusedLocally => ProviderStopCause::HolderRefusedLocally,
    }
}

pub(super) type Key = CallKey<u8>;
pub(super) type Link = LinkAttempt<u8>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Observation {
    Gate(GateEffect),
    Wait(Box<RequestEffect>),
    Refusal { key: Key, reason: RunRefusal },
}

impl Observation {
    pub(super) fn wait(effect: RequestEffect) -> Self {
        Self::Wait(Box::new(effect))
    }
}

#[derive(Default)]
pub(super) struct HistoryFacts {
    pub(super) dial: Option<Link>,
    welcomed: bool,
    pub(super) registration: Option<Key>,
    pub(super) ready: bool,
    ended: bool,
    published: bool,
    could_be_admitted: bool,
    saved: bool,
    pub(super) raise: Option<Key>,
    pub(super) stop: Option<Key>,
    owed: Option<StopRequest>,
    withdrawal_waiting_for_link: Option<HolderStopCause>,
    recorded_ending: Option<DeliverEndingRequest>,
    central_done: bool,
    refusing_locally: bool,
    pub(super) selected: Option<ProviderReply>,
    permitted: bool,
    writer_started: bool,
    handle_released: bool,
}

impl HistoryFacts {
    pub(super) fn request(&self) -> Raise {
        raise()
    }

    pub(super) fn closed(&self) -> bool {
        (self.central_done || self.refusing_locally) && self.handle_released && !self.writer_started
    }

    fn claim(&mut self, reply: ProviderReply) {
        self.selected = Some(reply);
        self.permitted = false;
    }

    fn release(&mut self, effects: &mut Vec<Observation>) {
        if !self.handle_released {
            effects.push(Observation::wait(RequestEffect::ReleaseBinding {
                responder: RESPONDER,
            }));
            self.handle_released = true;
            self.selected = None;
            self.permitted = false;
        }
    }

    fn retire(&mut self, link: &Link) {
        self.dial = None;
        self.welcomed = false;
        self.registration = None;
        self.ready = false;
        if (self.central_done || self.owed.is_some())
            && self.raise.as_ref().is_some_and(|key| &key.link == link)
        {
            self.raise = None;
        }
        if self.stop.as_ref().is_some_and(|key| &key.link == link) {
            self.stop = None;
        }
    }

    fn fence(&mut self, reason: AuthorityEnd, effects: &mut Vec<Observation>) {
        self.ended = true;
        self.ready = false;
        self.raise = None;
        self.stop = None;
        self.owed = None;
        self.withdrawal_waiting_for_link = None;
        self.central_done = true;
        self.recorded_ending = None;
        effects.push(Observation::Gate(GateEffect::FenceWaits {
            authority: authority(),
            reason,
        }));
        self.release(effects);
    }

    fn authority_refused(&mut self, key: Key, reason: RunRefusal, effects: &mut Vec<Observation>) {
        effects.push(Observation::Refusal {
            key: key.clone(),
            reason,
        });
        if !self.ready || self.dial.as_ref() != Some(&key.link) {
            return;
        }
        match reason {
            RunRefusal::RunNotRegistered {} => {
                self.retire(&key.link);
                effects.push(Observation::Gate(GateEffect::RetireConnection {
                    link: key.link,
                }));
            }
            RunRefusal::RunRetired {} => self.fence(AuthorityEnd::RunRetired, effects),
            RunRefusal::EnrollmentEnded {} => self.fence(AuthorityEnd::EnrollmentEnded, effects),
        }
    }

    pub(super) fn gate(&mut self, event: &GateEvent) -> Option<Vec<Observation>> {
        if self.ended {
            return None;
        }
        let mut effects = Vec::new();
        match event {
            GateEvent::DialStarted { link } if self.dial.is_none() => {
                self.dial = Some(link.clone())
            }
            GateEvent::Welcome {
                authority: presented,
                link,
            } if presented == &authority()
                && self.dial.as_ref() == Some(link)
                && !self.welcomed =>
            {
                self.welcomed = true;
            }
            GateEvent::PublishRegistration { call }
                if self.welcomed
                    && self.registration.is_none()
                    && !self.ready
                    && self.dial.as_ref() == Some(&call.link) =>
            {
                self.registration = Some(call.clone());
                effects.push(Observation::Gate(GateEffect::Register {
                    call: call.clone(),
                    request: RegisterRunRequest {
                        router_run: authority().router_run,
                    },
                }));
            }
            GateEvent::RegistrationFailed { call } if self.registration.as_ref() == Some(call) => {
                self.registration = None;
            }
            GateEvent::RegistrationReply { call, reply }
                if self.registration.as_ref() == Some(call) =>
            {
                self.registration = None;
                match reply {
                    RegisterRunReply::Registered {} => self.ready = true,
                    RegisterRunReply::RunNotRegistered {} => {
                        self.retire(&call.link);
                        effects.push(Observation::Gate(GateEffect::RetireConnection {
                            link: call.link.clone(),
                        }));
                    }
                    RegisterRunReply::RunRetired {} => {
                        self.fence(AuthorityEnd::RunRetired, &mut effects)
                    }
                    RegisterRunReply::EnrollmentEnded {} => {
                        self.fence(AuthorityEnd::EnrollmentEnded, &mut effects)
                    }
                }
            }
            GateEvent::ConnectionLost { link } if self.dial.as_ref() == Some(link) => {
                self.retire(link)
            }
            GateEvent::AuthenticatedEnrollmentEnded { enrollment: 1 } => {
                self.fence(AuthorityEnd::EnrollmentEnded, &mut effects)
            }
            _ => return None,
        }
        Some(effects)
    }

    fn publish(&mut self, attempt: CallAttempt, effects: &mut Vec<Observation>) -> Option<()> {
        if !self.ready {
            return None;
        }
        let key = Key {
            link: self.dial.clone()?,
            attempt,
        };
        if let Some(request) = &self.owed {
            if self.stop.is_some() {
                return None;
            }
            self.stop = Some(key.clone());
            effects.push(Observation::wait(RequestEffect::Stop {
                call: key,
                authority: authority(),
                request: request.clone(),
            }));
        } else {
            if self.central_done || self.refusing_locally || self.raise.is_some() || self.saved {
                return None;
            }
            self.published = true;
            self.raise = Some(key.clone());
            effects.push(Observation::wait(RequestEffect::Raise {
                call: key,
                authority: authority(),
                request: self.request(),
            }));
        }
        Some(())
    }

    fn arrive(
        &mut self,
        link: &Link,
        request: &DeliverEndingRequest,
        effects: &mut Vec<Observation>,
    ) {
        if self.ended || self.dial.as_ref() != Some(link) {
            return;
        }
        let reply = if !self.ready {
            DeliverEndingReply::HolderNotReady {}
        } else if self.closed() {
            DeliverEndingReply::NotHeld {}
        } else if let Some(claimed) = &self.recorded_ending {
            if claimed == request {
                DeliverEndingReply::Received {}
            } else {
                effects.push(Observation::wait(RequestEffect::EndingConflict {
                    request_id: request.request_id().clone(),
                    reason: InvalidApprovalEnding::BindingMismatch,
                }));
                DeliverEndingReply::EndingDiffers {}
            }
        } else if let Some(cause) = self.withdrawal_waiting_for_link.take() {
            self.could_be_admitted = true;
            self.record_stop(cause);
            DeliverEndingReply::StopOwed {}
        } else if self.owed.is_some() {
            DeliverEndingReply::StopOwed {}
        } else if self.central_done {
            DeliverEndingReply::NotHeld {}
        } else if !self.published || self.refusing_locally {
            DeliverEndingReply::HolderNotReady {}
        } else {
            self.recorded_ending = Some(request.clone());
            self.central_done = true;
            self.claim(ProviderReply::CentralEnding(request.ending().clone()));
            DeliverEndingReply::Received {}
        };
        effects.push(Observation::wait(RequestEffect::EndingReply {
            authority: authority(),
            link: link.clone(),
            reply,
        }));
    }

    fn stop_locally(
        &mut self,
        cause: HolderStopCause,
        effects: &mut Vec<Observation>,
    ) -> Option<()> {
        if cause == LOST {
            if self.owed.is_none()
                && self.withdrawal_waiting_for_link.is_none()
                && !self.central_done
                && !self.refusing_locally
            {
                self.record_stop(cause);
            }
            if !self.writer_started {
                self.release(effects);
            }
            return Some(());
        }
        if self.owed.is_some()
            || self.refusing_locally
            || self.withdrawal_waiting_for_link.is_some()
        {
            return None;
        }
        if self.central_done {
            self.recorded_ending.as_ref()?;
            if self.writer_started {
                return Some(());
            }
            if !matches!(self.selected, Some(ProviderReply::CentralEnding(_))) {
                return None;
            }
        } else {
            self.record_stop(cause);
        }
        self.claim(ProviderReply::LocalNegative(LocalNegative::Stopped(
            provider_cause(cause),
        )));
        Some(())
    }

    fn record_stop(&mut self, cause: HolderStopCause) {
        if self.saved || self.could_be_admitted {
            self.refusing_locally = false;
            let request = self.request();
            self.owed = Some(StopRequest::Provider {
                request_id: request.request_id().clone(),
                router_run: request.router_run().clone(),
                contents_digest: request.contents_digest().unwrap(),
                cause: provider_cause(cause),
            });
        } else if self.raise.is_some() {
            self.withdrawal_waiting_for_link = Some(cause);
        } else {
            self.refusing_locally = true;
        }
    }

    fn settle_withdrawal(&mut self) {
        if let Some(cause) = self.withdrawal_waiting_for_link.take() {
            self.record_stop(cause);
        }
    }

    pub(super) fn wait(&mut self, action: &WaitInput) -> Option<Vec<Observation>> {
        let mut effects = Vec::new();
        match action {
            WaitInput::Ending { link, request } => {
                if self.closed() && (self.raise.is_some() || self.stop.is_some()) {
                    return None;
                }
                self.arrive(link, request, &mut effects);
            }
            WaitInput::Raise { key, reply } if self.raise.as_ref() == Some(key) => {
                self.raise = None;
                match reply {
                    RaiseReply::AuthorityRefused { refusal } => {
                        self.settle_withdrawal();
                        self.authority_refused(key.clone(), *refusal, &mut effects)
                    }
                    RaiseReply::Receipt { .. } if self.owed.is_none() && !self.central_done => {
                        self.saved = true;
                        self.settle_withdrawal();
                    }
                    RaiseReply::AlreadyEnded { marker }
                        if self.owed.is_none() && !self.central_done =>
                    {
                        self.refusing_locally = true;
                        if self.withdrawal_waiting_for_link.take().is_none() {
                            self.claim(ProviderReply::LocalNegative(LocalNegative::RaiseRefused(
                                RaiseRefusal::AlreadyEnded(marker.ending),
                            )));
                        }
                    }
                    RaiseReply::TooManyOutstanding {}
                        if self.owed.is_none() && !self.central_done =>
                    {
                        if self.withdrawal_waiting_for_link.is_some() {
                            self.settle_withdrawal();
                        } else {
                            self.record_stop(HolderStopCause::HolderRefusedLocally);
                            self.claim(ProviderReply::LocalNegative(LocalNegative::RaiseRefused(
                                RaiseRefusal::TooManyOutstanding,
                            )));
                        }
                    }
                    RaiseReply::Receipt { .. }
                    | RaiseReply::AlreadyStopped {}
                    | RaiseReply::AlreadyEnded { .. }
                    | RaiseReply::SessionEnded {}
                    | RaiseReply::ContentsDiffer {}
                    | RaiseReply::TooManyOutstanding {} => {}
                }
            }
            WaitInput::Stop { key, reply } if self.stop.as_ref() == Some(key) => {
                self.stop = None;
                match reply {
                    StopReply::Stands { ending } => {
                        self.central_done = true;
                        self.owed = None;
                        effects.push(Observation::wait(RequestEffect::StopReconciled(*ending)));
                    }
                    StopReply::NotVisible {} => {
                        self.central_done = true;
                        self.owed = None;
                        effects.push(Observation::wait(RequestEffect::StopNotVisible {
                            request_id: self.request().request_id().clone(),
                            contents_digest: self.request().contents_digest().unwrap(),
                        }));
                    }
                    StopReply::AuthorityRefused { refusal } => {
                        self.authority_refused(key.clone(), *refusal, &mut effects)
                    }
                }
            }
            WaitInput::AnswerLost(key) | WaitInput::NotReached(key)
                if self.raise.as_ref() == Some(key) || self.stop.as_ref() == Some(key) =>
            {
                if self.raise.as_ref() == Some(key) {
                    self.raise = None;
                    if matches!(action, WaitInput::AnswerLost(_)) {
                        self.could_be_admitted = true;
                    }
                    self.settle_withdrawal();
                }
                if self.stop.as_ref() == Some(key) {
                    self.stop = None;
                }
            }
            WaitInput::Finish(outcome) if self.writer_started => {
                self.writer_started = false;
                self.release(&mut effects);
                effects.push(Observation::wait(RequestEffect::WriterResolved {
                    responder: RESPONDER,
                    outcome: *outcome,
                }));
            }
            _ if self.closed() || self.ended => return None,
            WaitInput::Publish(attempt) => self.publish(*attempt, &mut effects)?,
            WaitInput::LocalStop(cause) => self.stop_locally(*cause, &mut effects)?,
            WaitInput::Permit { responder, reply }
                if *responder == RESPONDER
                    && !self.permitted
                    && self.selected.as_ref() == Some(reply) =>
            {
                self.permitted = true;
            }
            WaitInput::Start { responder, reply }
                if *responder == RESPONDER
                    && self.permitted
                    && self.selected.as_ref() == Some(reply) =>
            {
                self.writer_started = true;
                self.selected = None;
                self.permitted = false;
                effects.push(Observation::wait(RequestEffect::Submit {
                    responder: *responder,
                    reply: reply.clone(),
                }));
            }
            WaitInput::ProviderWithdrew(responder)
                if *responder == RESPONDER && !self.handle_released =>
            {
                if !self.writer_started {
                    if self.owed.is_none()
                        && self.withdrawal_waiting_for_link.is_none()
                        && !self.central_done
                        && !self.refusing_locally
                    {
                        self.record_stop(HolderStopCause::AskWithdrawn);
                    }
                    self.release(&mut effects);
                }
            }
            WaitInput::Withdraw if self.selected.is_some() => self.release(&mut effects),
            _ => return None,
        }
        if self.closed() {
            self.recorded_ending = None;
        }
        Some(effects)
    }
}

#[derive(Debug)]
pub(super) enum WaitInput {
    Publish(CallAttempt),
    Raise {
        key: Key,
        reply: RaiseReply,
    },
    Stop {
        key: Key,
        reply: StopReply,
    },
    AnswerLost(Key),
    NotReached(Key),
    Ending {
        link: Link,
        request: DeliverEndingRequest,
    },
    LocalStop(HolderStopCause),
    Permit {
        responder: u8,
        reply: ProviderReply,
    },
    Start {
        responder: u8,
        reply: ProviderReply,
    },
    ProviderWithdrew(u8),
    Withdraw,
    Finish(WriterOutcome),
}
