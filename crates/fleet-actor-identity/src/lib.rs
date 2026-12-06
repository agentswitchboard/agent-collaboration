//! Central actor records and session lifecycle decisions.
#![forbid(unsafe_code)]

mod approval_chain_fact;
mod authenticated_session;
mod central_create_grant;
mod pending_create_grants;
mod person_actor_repository;
mod session_edges;
mod session_list;
mod session_machine;
mod session_repository;
mod session_row;
mod session_service;
pub use approval_chain_fact::{ApprovalChainFailure, ApprovalChainSession};

mod session_state;

pub use authenticated_session::{AuthenticatedSession, ScopedSession};
pub use central_create_grant::{
    AuthenticatedRemoteCreateParent, CentralCreateGrantAuthority, CentralCreateGrantConsumer,
    ConsumedCentralCreateGrant, NoCentralCreateGrants, OwnerCreateCaller, OwnerCreateWitness,
    ParentAttachmentFence, PendingGrantCommit, PendingGrantSettlementRecorder,
    RemoteCreateAuthorizationRefusal, SettledRemoteCreateGrant,
};
pub use pending_create_grants::{
    DEFAULT_REMOTE_CREATE_GRANT_TTL_MS, PendingCreateGrantBinding, PendingCreateGrantGuard,
    PendingRemoteCreateGrants,
};
pub use person_actor_repository::PersonActorRepository;
pub use session_list::*;
pub use session_machine::SessionLifecycle;
pub use session_state::*;

pub use session_service::*;
