//! One event grants three calls of each kind. A settlement cannot grant another event.
use router_clock::ClockInstant;
use std::time::Duration;
use switchboard_run_gate::CallKey;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Try {
    #[default]
    First,
    Second,
    Third,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum CallRetry<C> {
    #[default]
    Ready,
    InFlight(CallKey<C>, Try),
    Delayed(ClockInstant, Try),
    Due(Try),
    NextEvent,
}

impl<C: Eq> CallRetry<C> {
    pub(crate) fn start(&mut self, call: CallKey<C>) -> bool {
        let attempt = match self {
            Self::Ready => Try::First,
            Self::Due(attempt) => *attempt,
            Self::InFlight(..) | Self::Delayed(..) | Self::NextEvent => return false,
        };
        *self = Self::InFlight(call, attempt);
        true
    }

    pub(crate) fn settled(
        &mut self,
        call: &CallKey<C>,
        now: ClockInstant,
        failed: bool,
        wait_for_link: bool,
    ) -> Option<Try> {
        let Self::InFlight(active, attempt) = self else {
            return None;
        };
        if active != call {
            return None;
        }
        let tried = *attempt;
        *self = if wait_for_link {
            Self::NextEvent
        } else if failed {
            match tried {
                Try::First => Self::Delayed(now.after(Duration::from_secs(5)), Try::Second),
                Try::Second => Self::Delayed(now.after(Duration::from_secs(30)), Try::Third),
                Try::Third => Self::NextEvent,
            }
        } else {
            Self::Ready
        };
        Some(tried)
    }

    pub(crate) fn deadline(&self) -> Option<ClockInstant> {
        match self {
            Self::Delayed(at, _) => Some(*at),
            Self::Ready | Self::Due(_) | Self::NextEvent | Self::InFlight(..) => None,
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
