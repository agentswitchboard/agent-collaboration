//! The link driver's lease-source boundary.

use std::{future::Future, pin::Pin, time::Duration};

use central_link_client::EnrollmentEnd;
use central_link_protocol::MachineTokenText;
pub use central_link_protocol::approval_rpc::ApprovalServiceTarget;
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use workspace_ids::MachineId;

use crate::link_policy::{LeaseVersion, LeaseWindow};

/// A committed access token with a lease-source-owned binding and elapsed usability window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkLease<Binding> {
    pub window: LeaseWindow<Binding>,
    pub token: MachineTokenText,
}

/// The lease owner reports these outcomes without including credentials or server text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseFailure {
    Unavailable { retry_after: Duration },
    EnrollmentEnded,
    Fault,
}

/// A lease acquisition tied to the caller's exact enrollment binding.
pub type LeaseFuture<'source, Binding> =
    Pin<Box<dyn Future<Output = Result<LinkLease<Binding>, LeaseFailure>> + Send + 'source>>;

/// The authority attached to the lease used by a registered socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkLinkEnrollment {
    pub machine_id: MachineId,
    pub organization_id: OrganizationId,
    pub enrollment_id: EnrollmentId,
}

/// The enrollment owner supplies committed leases and retires the exact credential
/// binding (organization, machine and enrollment). That owner completes any
/// already-started sign-in rotation even if a socket drops its waiting future.
pub trait LeaseSource<Binding>: Send + Sync {
    /// Project the organization from the same binding used to acquire the lease.
    fn registration_target(&self, binding: &Binding)
    -> Result<ApprovalServiceTarget, LeaseFailure>;

    /// Fixture lease sources without enrollment identities cannot supply an
    /// enrollment-scoped call. The production source projects its exact key.
    fn work_enrollment(
        &self,
        _binding: &Binding,
    ) -> Result<Option<WorkLinkEnrollment>, LeaseFailure> {
        Ok(None)
    }

    fn acquire<'source>(
        &'source self,
        binding: &'source Binding,
        newer_than: Option<LeaseVersion>,
    ) -> LeaseFuture<'source, Binding>;

    /// Submit the exact retirement to the enrollment owner before returning.
    fn end(&self, binding: &Binding, cause: EnrollmentEnd);
}
