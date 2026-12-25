//! Only the driver holds credentials. The reducer sees timing and classified outcomes.
#![deny(clippy::wildcard_enum_match_arm)]

use std::time::Duration;

use router_clock::ClockInstant;
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};

use crate::{FleetCredentialError, TokenExchangeError};

pub(crate) const MAX_AUTHORIZATION_BUDGET: Duration = Duration::from_secs(900);
pub(crate) const MAX_START_INTERVAL: Duration = Duration::from_secs(60);
const SLOW_DOWN_INCREMENT: Duration = Duration::from_secs(5);
const FINAL_POLL_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DevicePollWindow {
    interval: Duration,
    next_poll: ClockInstant,
    pub(crate) deadline: ClockInstant,
}

impl DevicePollWindow {
    pub(crate) fn wake_at(self) -> ClockInstant {
        self.next_poll.min(self.deadline)
    }

    pub(crate) fn reply_deadline(self) -> ClockInstant {
        self.deadline.after(FINAL_POLL_GRACE)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeviceLoginState {
    Starting,
    Waiting(DevicePollWindow),
    Polling(DevicePollWindow),
    Saving,
    LoggedIn,
    Ended(DeviceLoginEnd),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeviceLoginEnd {
    Denied,
    Refused(&'static str),
    Expired,
    TokenError(TokenExchangeError),
    SaveFailed(FleetCredentialError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DevicePollOutcome {
    Approved,
    Pending,
    SlowDown,
    Unavailable { retry_after: Option<Duration> },
    Denied,
    Refused(&'static str),
    Expired,
    TokenError(TokenExchangeError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeviceLoginEffect {
    ShowInstructions,
    PollToken,
    SaveCredential,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DeviceLoginEvent {
    Started {
        dispatched: ClockInstant,
        arrived: ClockInstant,
        interval: Duration,
        expires_in: Duration,
    },
    Woke(ClockInstant),
    PollSettled {
        now: ClockInstant,
        outcome: DevicePollOutcome,
    },
    SaveSettled(Result<(), FleetCredentialError>),
}

impl StateTag for DeviceLoginState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Waiting(_) => "waiting",
            Self::Polling(_) => "polling",
            Self::Saving => "saving",
            Self::LoggedIn => "loggedIn",
            Self::Ended(_) => "ended",
        }
    }

    fn is_terminal(&self) -> bool {
        matches!(self, Self::LoggedIn | Self::Ended(_))
    }
}

impl EventTag for DeviceLoginEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::Started { .. } => "started",
            Self::Woke(_) => "woke",
            Self::PollSettled { .. } => "pollSettled",
            Self::SaveSettled(_) => "saveSettled",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoDomainRefusal {}

impl RefusalTag for NoDomainRefusal {
    fn refusal_tag(&self) -> &'static str {
        match *self {}
    }
}

pub(crate) struct DeviceLoginMachine;

const fn edge(
    from: &'static str,
    event: &'static str,
    to: &'static str,
    terminal: bool,
) -> Transition {
    Transition {
        from,
        event,
        to,
        terminal,
    }
}

const TRANSITIONS: &[Transition] = &[
    edge("starting", "started", "waiting", false),
    edge("starting", "started", "ended", true),
    edge("waiting", "woke", "waiting", false),
    edge("waiting", "woke", "polling", false),
    edge("waiting", "woke", "ended", true),
    edge("polling", "pollSettled", "waiting", false),
    edge("polling", "pollSettled", "saving", false),
    edge("polling", "pollSettled", "ended", true),
    edge("saving", "saveSettled", "loggedIn", true),
    edge("saving", "saveSettled", "ended", true),
];

type Step = (DeviceLoginState, Vec<DeviceLoginEffect>);

fn ended(reason: DeviceLoginEnd) -> Step {
    (DeviceLoginState::Ended(reason), vec![])
}

fn settle_poll(
    mut window: DevicePollWindow,
    now: ClockInstant,
    outcome: DevicePollOutcome,
) -> Step {
    use DeviceLoginEnd as End;
    use DevicePollOutcome as Poll;
    let retry_after = match outcome {
        Poll::Approved if now <= window.reply_deadline() => {
            return (
                DeviceLoginState::Saving,
                vec![DeviceLoginEffect::SaveCredential],
            );
        }
        Poll::Approved | Poll::Expired => return ended(End::Expired),
        Poll::Denied => return ended(End::Denied),
        Poll::Refused(reason) => return ended(End::Refused(reason)),
        Poll::TokenError(error) => return ended(End::TokenError(error)),
        Poll::Pending => None,
        Poll::SlowDown => {
            window.interval = window.interval.saturating_add(SLOW_DOWN_INCREMENT);
            None
        }
        Poll::Unavailable { retry_after } => retry_after,
    };
    if now >= window.deadline {
        return ended(End::Expired);
    }
    let delay = retry_after.unwrap_or_default().max(window.interval);
    window.next_poll = now.after(delay);
    (DeviceLoginState::Waiting(window), vec![])
}

impl StateMachine for DeviceLoginMachine {
    type State = DeviceLoginState;
    type Event = DeviceLoginEvent;
    type Effect = DeviceLoginEffect;
    type Error = NoDomainRefusal;

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn transition(state: &Self::State, event: Self::Event) -> StateMachineResult<Self> {
        use DeviceLoginEvent as Event;
        use DeviceLoginState as State;
        match (*state, event) {
            (
                State::Starting,
                Event::Started {
                    dispatched,
                    arrived,
                    interval,
                    expires_in,
                },
            ) => {
                let deadline = dispatched.after(expires_in.min(MAX_AUTHORIZATION_BUDGET));
                if arrived >= deadline {
                    return Ok(ended(DeviceLoginEnd::Expired));
                }
                Ok((
                    State::Waiting(DevicePollWindow {
                        interval,
                        next_poll: arrived.after(interval),
                        deadline,
                    }),
                    vec![DeviceLoginEffect::ShowInstructions],
                ))
            }
            (State::Waiting(window), Event::Woke(now)) => {
                if now >= window.deadline {
                    Ok(ended(DeviceLoginEnd::Expired))
                } else if now >= window.next_poll {
                    Ok((State::Polling(window), vec![DeviceLoginEffect::PollToken]))
                } else {
                    Ok((*state, vec![]))
                }
            }
            (State::Polling(window), Event::PollSettled { now, outcome }) => {
                Ok(settle_poll(window, now, outcome))
            }
            (State::Saving, Event::SaveSettled(Ok(()))) => Ok((State::LoggedIn, vec![])),
            (State::Saving, Event::SaveSettled(Err(error))) => {
                Ok(ended(DeviceLoginEnd::SaveFailed(error)))
            }
            (State::LoggedIn | State::Ended(_), _) => Err(TransitionError::Stale),
            (
                State::Starting,
                Event::Woke(_) | Event::PollSettled { .. } | Event::SaveSettled(_),
            )
            | (
                State::Waiting(_),
                Event::Started { .. } | Event::PollSettled { .. } | Event::SaveSettled(_),
            )
            | (State::Polling(_), Event::Started { .. } | Event::Woke(_) | Event::SaveSettled(_))
            | (State::Saving, Event::Started { .. } | Event::Woke(_) | Event::PollSettled { .. }) => {
                Err(TransitionError::NotAllowed {
                    state: state.state_tag(),
                    event: event.event_tag(),
                })
            }
        }
    }
}

#[cfg(test)]
#[path = "device_login_machine_test.rs"]
mod tests;
