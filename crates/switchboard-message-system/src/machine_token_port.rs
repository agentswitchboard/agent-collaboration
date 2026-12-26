//! The machine token and the Router run of the current enrollment, for a caller that speaks to
//! sign-in itself. The enrollment's one lease source hands the token out, so its single-use
//! refresh credential keeps one owner.

use switchboard_central_link::{
    lease_source::{LeaseFailure, LeaseSource as _, WorkLinkEnrollment},
    link_policy::LeaseVersion,
};
use switchboard_machine_enrollment::{CredentialStore as _, EnrollmentKey, EnrollmentMetadata};
use url::Url;
use workspace_ids::RouterRunId;

use crate::{CentralWorkPort, RegisteredWorkLink};
use router_clock::ClockInstant;
use std::time::Duration;

pub use central_link_protocol::MachineTokenText;

/// Orders the machine tokens of one enrollment, to ask for one newer than a refused one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineTokenVersion(pub u64);

/// A machine token of the current enrollment and the sign-in it belongs to.
#[derive(Clone, Debug)]
pub struct MachineToken {
    pub token: MachineTokenText,
    pub version: MachineTokenVersion,
    pub usable_until: ClockInstant,
    pub sign_in_origin: Url,
}

/// Why there is no machine token now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MachineTokenRefusal {
    /// This Mac is not enrolled, or is enrolled anew since the caller looked.
    EnrollmentChanged,
    EnrollmentEnded,
    SignInUnavailable {
        retry_after: Duration,
    },
    /// The Router is starting, stopping or cannot read its enrollment.
    RouterFault,
}

impl From<LeaseFailure> for MachineTokenRefusal {
    fn from(failure: LeaseFailure) -> Self {
        match failure {
            LeaseFailure::Unavailable { retry_after } => Self::SignInUnavailable { retry_after },
            LeaseFailure::EnrollmentEnded => Self::EnrollmentEnded,
            LeaseFailure::Fault => Self::RouterFault,
        }
    }
}

impl CentralWorkPort {
    /// The registered link and the Router run Central knows it by.
    pub fn registered_run(
        &self,
    ) -> Result<(RegisteredWorkLink, RouterRunId), crate::CentralWorkRefusal> {
        let link = self.registered_link()?;
        let run = {
            let context = self.context.borrow();
            context.registered.as_ref().and_then(|registered| {
                let registered = registered.borrow();
                let registered = registered.as_ref()?;
                (&registered.admitted().connection == link.connection())
                    .then(|| registered.router_run().clone())
            })
        };
        run.map(|run| (link, run))
            .ok_or_else(|| self.not_connected_refusal())
    }

    /// A machine token of `enrollment`, newer than `newer_than` when the caller names a version.
    pub async fn machine_token(
        &self,
        enrollment: &WorkLinkEnrollment,
        newer_than: Option<MachineTokenVersion>,
    ) -> Result<MachineToken, MachineTokenRefusal> {
        let (store, lease) = {
            let context = self.context.borrow();
            match (&context.enrollment_store, &context.lease) {
                (Some(store), Some(lease)) => (store.clone(), lease.clone()),
                _ if context.stored_ending.is_some() => {
                    return Err(MachineTokenRefusal::EnrollmentEnded);
                }
                _ => return Err(MachineTokenRefusal::RouterFault),
            }
        };
        let metadata = store
            .read_metadata()
            .await
            .map_err(|_| MachineTokenRefusal::RouterFault)?;
        let (key, deployment) = match metadata {
            EnrollmentMetadata::Active {
                key, deployment, ..
            } => (key, deployment),
            EnrollmentMetadata::Ended { .. } => return Err(MachineTokenRefusal::EnrollmentEnded),
            EnrollmentMetadata::Empty => return Err(MachineTokenRefusal::EnrollmentChanged),
        };
        if !names(&key, enrollment) {
            return Err(MachineTokenRefusal::EnrollmentChanged);
        }
        let leased = lease
            .acquire(&key, newer_than.map(|version| LeaseVersion(version.0)))
            .await?;
        Ok(MachineToken {
            token: leased.token,
            version: MachineTokenVersion(leased.window.version.0),
            usable_until: leased.window.usable_until,
            sign_in_origin: deployment.origin().clone(),
        })
    }
}

fn names(key: &EnrollmentKey, enrollment: &WorkLinkEnrollment) -> bool {
    key.machine_id == enrollment.machine_id
        && key.organization_id.to_string() == enrollment.organization_id.as_str()
        && key.enrollment_id.to_string() == enrollment.enrollment_id.as_str()
}
