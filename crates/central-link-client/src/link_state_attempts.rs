//! The lifecycle of one connection attempt: its close, its retirement with the outcome its
//! owner observed, its parking, the staleness checks every attempt-scoped call makes, and the
//! re-arm of a faulted client.

use central_link_protocol::MachineLinkCloseCode;

use super::{
    AttemptOutcome, ConnectionAttempt, ConnectionState, EnrollmentEnd, LinkClient, MAX_RETRY,
    ParkReason,
};
use crate::{ClientError, FailedCall};

impl LinkClient {
    pub fn closed(&mut self, attempt: &ConnectionAttempt) -> Result<Vec<FailedCall>, ClientError> {
        self.check_most_recent_attempt(attempt)?;
        match self.state {
            ConnectionState::PreparingDial { .. }
            | ConnectionState::AwaitingWelcome { .. }
            | ConnectionState::Welcomed { .. } => Ok(self.disconnect()),
            ConnectionState::Waiting { .. } | ConnectionState::Parked { .. } => Ok(Vec::new()),
        }
    }

    pub(super) fn disconnect(&mut self) -> Vec<FailedCall> {
        let last_attempt = self.most_recent_attempt().cloned();
        self.state = ConnectionState::Waiting {
            reconnect_at: self.clock.monotonic_now().after(self.retry_delay),
            last_attempt,
        };
        self.retry_delay = self.retry_delay.saturating_mul(2).min(MAX_RETRY);
        self.pending_receipts = None;
        self.pending.end_connection()
    }

    /// Retire the exact attempt with the outcome observed by its owner.
    pub fn finish_attempt(
        &mut self,
        attempt: &ConnectionAttempt,
        outcome: AttemptOutcome,
    ) -> Result<Vec<FailedCall>, ClientError> {
        match outcome {
            AttemptOutcome::Retry => self.closed(attempt),
            AttemptOutcome::EnrollmentEnded { cause } => {
                self.park(attempt, ParkReason::EnrollmentEnded(cause))
            }
            AttemptOutcome::Fault { kind } => self.park(attempt, ParkReason::Fault(kind)),
        }
    }

    /// Consume Central's decoded close code without interpreting its reason text.
    pub fn close_received(
        &mut self,
        attempt: &ConnectionAttempt,
        code: Option<MachineLinkCloseCode>,
    ) -> Result<Vec<FailedCall>, ClientError> {
        let outcome = match code {
            Some(MachineLinkCloseCode::Revoked) => AttemptOutcome::EnrollmentEnded {
                cause: EnrollmentEnd::Revoked,
            },
            Some(MachineLinkCloseCode::Inactive) => AttemptOutcome::EnrollmentEnded {
                cause: EnrollmentEnd::Inactive,
            },
            Some(MachineLinkCloseCode::Expired) | None => AttemptOutcome::Retry,
        };
        self.finish_attempt(attempt, outcome)
    }

    fn park(
        &mut self,
        attempt: &ConnectionAttempt,
        reason: ParkReason,
    ) -> Result<Vec<FailedCall>, ClientError> {
        self.check_most_recent_attempt(attempt)?;
        if let ConnectionState::Parked {
            reason: ParkReason::EnrollmentEnded(ended),
            ..
        } = self.state
        {
            return match reason {
                ParkReason::EnrollmentEnded(cause) if cause == ended => Ok(Vec::new()),
                _ => Err(ClientError::StaleConnection),
            };
        }
        self.state = ConnectionState::Parked {
            attempt: attempt.clone(),
            reason,
        };
        self.pending_receipts = None;
        Ok(self.pending.end_connection())
    }

    pub(super) fn check_attempt(&self, attempt: &ConnectionAttempt) -> Result<(), ClientError> {
        match &self.state {
            ConnectionState::PreparingDial { attempt: current }
            | ConnectionState::AwaitingWelcome {
                attempt: current, ..
            }
            | ConnectionState::Welcomed {
                attempt: current, ..
            } if current == attempt => Ok(()),
            ConnectionState::Waiting { .. }
            | ConnectionState::PreparingDial { .. }
            | ConnectionState::AwaitingWelcome { .. }
            | ConnectionState::Welcomed { .. }
            | ConnectionState::Parked { .. } => Err(ClientError::StaleConnection),
        }
    }

    fn most_recent_attempt(&self) -> Option<&ConnectionAttempt> {
        match &self.state {
            ConnectionState::Waiting { last_attempt, .. } => last_attempt.as_ref(),
            ConnectionState::PreparingDial { attempt }
            | ConnectionState::AwaitingWelcome { attempt, .. }
            | ConnectionState::Welcomed { attempt, .. }
            | ConnectionState::Parked { attempt, .. } => Some(attempt),
        }
    }

    pub(super) fn check_most_recent_attempt(
        &self,
        attempt: &ConnectionAttempt,
    ) -> Result<(), ClientError> {
        if self.most_recent_attempt() == Some(attempt) {
            Ok(())
        } else {
            Err(ClientError::StaleConnection)
        }
    }

    /// Rearm a fault after its owner supplies the permitted recovery input.
    /// The owner creates a new client when it observes a different enrollment binding.
    pub fn retry_after_fault(&mut self) -> bool {
        if !matches!(
            self.state,
            ConnectionState::Parked {
                reason: ParkReason::Fault(_),
                ..
            }
        ) {
            return false;
        }
        self.state = ConnectionState::Waiting {
            reconnect_at: self.clock.monotonic_now(),
            last_attempt: None,
        };
        true
    }
}
