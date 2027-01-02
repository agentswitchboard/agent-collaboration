//! What a machine login's refresh logs when it does not succeed. Every field is a closed
//! name, a number or the enrollment's public id: no token or answer body can reach the log
//! through these functions.

use std::time::Duration;

use crate::{CredentialStoreError, EnrollmentEnd, EnrollmentId, InvalidReason};

/// Why a token request gave no rotated login.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ExchangeFailure {
    pub(crate) failure_kind: &'static str,
    pub(crate) http_status: Option<u16>,
    pub(crate) retry_after: Option<Duration>,
}

pub(crate) fn log_exchange_failure(enrollment_id: EnrollmentId, failure: ExchangeFailure) {
    tracing::warn!(
        step = "machine_token_exchange",
        failure_kind = failure.failure_kind,
        http_status = failure.http_status,
        retry_after_secs = failure.retry_after.map(|delay| delay.as_secs()),
        enrollment_id = %enrollment_id,
        "Sign-in gave no new machine login"
    );
}

pub(crate) const fn refusal_kind(reason: InvalidReason) -> &'static str {
    match reason {
        InvalidReason::GrantRefused => "grant_refused",
        InvalidReason::InvalidClient => "invalid_client",
        InvalidReason::InvalidRequest => "invalid_request",
        InvalidReason::UnknownError => "unknown_error",
        InvalidReason::MalformedAnswer => "malformed_answer",
        InvalidReason::UnexpectedStatus => "unexpected_status",
        InvalidReason::WrongEnrollment => "wrong_enrollment",
        InvalidReason::OversizedAnswer => "oversized_reply",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CustodyStep {
    /// Saving the login Sign-in rotated to.
    SaveRotation,
    /// Reading which login is saved: before a refresh, after an unconfirmed save, or after
    /// Sign-in refused the login.
    ReconcileRotation,
    /// Ending the enrollment that Sign-in refused or Central removed.
    RetireEnrollment,
}

impl CustodyStep {
    const fn as_str(self) -> &'static str {
        match self {
            Self::SaveRotation => "machine_save_rotation",
            Self::ReconcileRotation => "machine_reconcile_rotation",
            Self::RetireEnrollment => "machine_retire_enrollment",
        }
    }
}

/// `enrollment_id` is absent when the failed read is what would have named it.
pub(crate) fn log_custody_failure(
    step: CustodyStep,
    failure_kind: &'static str,
    enrollment_id: Option<EnrollmentId>,
) {
    tracing::warn!(
        step = step.as_str(),
        failure_kind,
        enrollment_id = enrollment_id.map(tracing::field::display),
        "a step of the saved machine login did not succeed"
    );
}

pub(crate) const fn store_failure_kind(error: CredentialStoreError) -> &'static str {
    match error {
        CredentialStoreError::Read => "read_error",
        CredentialStoreError::Decode => "decode_error",
        CredentialStoreError::Encode => "encode_error",
        // The store refused the write, did not answer in time or lost the answer.
        CredentialStoreError::Replace
        | CredentialStoreError::EnrollmentScopeMismatch
        | CredentialStoreError::Remove
        | CredentialStoreError::CleanupTimedOut
        | CredentialStoreError::OutcomeNotKnown => "storage_error",
    }
}

/// Logs why an enrollment that Sign-in itself refused is being retired.
pub(crate) fn log_refused_enrollment(why: EnrollmentEnd, enrollment_id: EnrollmentId) {
    let failure_kind = match why {
        EnrollmentEnd::RefreshRefused => "grant_refused",
        EnrollmentEnd::RefreshClientDisabled => "invalid_client",
        // A refresh ends an enrollment for the two reasons above only.
        EnrollmentEnd::Denied
        | EnrollmentEnd::Expired
        | EnrollmentEnd::Invalid(_)
        | EnrollmentEnd::EndedByCentral
        | EnrollmentEnd::LocalCredentialLost
        | EnrollmentEnd::Revoked
        | EnrollmentEnd::Inactive => return,
    };
    log_custody_failure(
        CustodyStep::RetireEnrollment,
        failure_kind,
        Some(enrollment_id),
    );
}
