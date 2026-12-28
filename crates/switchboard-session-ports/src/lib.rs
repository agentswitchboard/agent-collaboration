//! The session read seams: the verified read principal, the authority it was admitted under,
//! and the read and load ports. Types only; the Router's read service implements the ports.

pub mod authority_mint;
mod file_search;
mod guarded_release;
mod read_principal;
mod session_command_port;
pub use file_search::SessionFileSearch;
mod session_read_port;
#[cfg(feature = "test-support")]
pub mod test_support;

pub use guarded_release::{GuardedReply, ReleaseBarrier, ReleaseGuard, ReleaseRevoked};
pub use read_principal::{
    AdmittedTicketBinding, AuthorizedWorkspaceGrant, ReadReach, RevocationFenceSnapshot,
    TicketAuthorityFloors, TicketFence, VerifiedReadPrincipal, WorkspaceFence,
    WorkspaceSessionPermission, WorkspaceTicketAuthority,
};
pub use session_command_port::SessionCommandPort;
pub use session_read_port::{
    FollowFrames, GuardedFollowFrames, GuardedSessionReadPort, SessionLoadPort, SessionReadPort,
};
