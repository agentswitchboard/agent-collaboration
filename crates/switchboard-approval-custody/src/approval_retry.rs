//! Transient calls retry at a capped interval until settled or superseded.
use router_clock::ClockInstant;
use std::time::Duration;
use switchboard_run_gate::{CallKey, LinkAttempt};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Try {
    #[default]
    First,
    Second,
    Third,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SettledTry {
    pub(crate) number: Try,
    pub(crate) waiting_for_event: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum CallRetry<C> {
    #[default]
    Ready,
    InFlight {
        call: CallKey<C>,
        attempt: Try,
        event_seen: bool,
    },
    Delayed(ClockInstant, Try),
    Due(Try),
    NextEvent,
}

impl<C: Eq> CallRetry<C> {
    pub(crate) fn start(&mut self, call: CallKey<C>) -> bool {
        let attempt = match self {
            Self::Ready => Try::First,
            Self::Due(attempt) => *attempt,
            Self::InFlight { .. } | Self::Delayed(..) | Self::NextEvent => return false,
        };
        *self = Self::InFlight {
            call,
            attempt,
            event_seen: false,
        };
        true
    }

    pub(crate) fn note_event(&mut self) {
        match self {
            Self::InFlight { event_seen, .. } => *event_seen = true,
            Self::Ready | Self::Delayed(..) | Self::Due(_) | Self::NextEvent => {
                *self = Self::Ready;
            }
        }
    }

    pub(crate) fn note_ready_link(&mut self, ready: &LinkAttempt<C>) {
        match self {
            Self::InFlight { call, .. } if &call.link != ready => {
                *self = Self::Ready;
            }
            Self::Ready
            | Self::InFlight { .. }
            | Self::Delayed(..)
            | Self::Due(_)
            | Self::NextEvent => self.note_event(),
        }
    }

    pub(crate) fn settled(
        &mut self,
        call: &CallKey<C>,
        now: ClockInstant,
        failed: bool,
        wait_for_link: bool,
    ) -> Option<SettledTry> {
        let Self::InFlight {
            call: active,
            attempt,
            event_seen,
        } = self
        else {
            return None;
        };
        if active != call {
            return None;
        }
        let number = *attempt;
        let renewed = *event_seen;
        *self = if !failed {
            Self::Ready
        } else if wait_for_link {
            Self::NextEvent
        } else if renewed {
            Self::Ready
        } else {
            match number {
                Try::First => Self::Delayed(now.after(Duration::from_secs(5)), Try::Second),
                Try::Second => Self::Delayed(now.after(Duration::from_secs(30)), Try::Third),
                Try::Third => Self::Delayed(now.after(Duration::from_secs(60)), Try::Third),
            }
        };
        Some(SettledTry {
            number,
            waiting_for_event: matches!(self, Self::NextEvent),
        })
    }

    pub(crate) fn deadline(&self) -> Option<ClockInstant> {
        match self {
            Self::Delayed(at, _) => Some(*at),
            Self::Ready | Self::Due(_) | Self::NextEvent | Self::InFlight { .. } => None,
        }
    }

    pub(crate) fn advance(&mut self, now: ClockInstant) {
        if let Self::Delayed(at, attempt) = self
            && *at <= now
        {
            *self = Self::Due(*attempt);
        }
    }
}
