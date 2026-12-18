//! Ticket signing-key lifecycle, atomic `central_revocation_log` appends,
//! three-phase guarded issuance primitive, and atomic key-set snapshot
//! publication (Track 1 v5 §4.4, §4.7, §5, V7, F7 & F8).

#[path = "ticket_key_custody_genesis.rs"]
mod genesis;
pub use genesis::{
    GenesisCustody, GenesisStageOutcome, activate_genesis_ticket_signing_key,
    issue_workspace_capability_ticket_with_genesis, stage_genesis_ticket_signing_key_if_pending,
};

pub use crate::ticket_key_custody_issuance::{
    issue_workspace_capability_ticket, read_validated_key_set_snapshot,
};
#[cfg(feature = "test-support")]
pub use crate::ticket_key_custody_issuance::{
    issue_workspace_capability_ticket_with_hooks, read_validated_key_set_snapshot_with_hook,
};
pub use crate::ticket_key_custody_lifecycle::{
    activate_ticket_signing_key, grace_ticket_signing_key, retire_ticket_signing_key,
    revoke_ticket_signing_key, stage_ticket_signing_key,
};
#[cfg(feature = "test-support")]
pub use crate::ticket_key_custody_lifecycle::{
    activate_ticket_signing_key_with_fault, retire_ticket_signing_key_with_fault,
    revoke_ticket_signing_key_with_fault, stage_ticket_signing_key_with_fault,
    stage_ticket_signing_key_with_seed,
};
pub use crate::ticket_key_custody_sql::list_revocation_log;
pub use crate::ticket_key_custody_types::{
    CentralRevocationEvent, CentralRevocationLogEntry, IssuedTicket, KeyLifecycleTransitionReceipt,
    MIN_ISSUANCE_REMAINING_MS, MachineId, PersonId, STAGE_INTERVAL_MS, StagedKeyReceipt,
    TICKET_SKEW_MS, TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyLifecycle,
    TicketKeyOwnerCache, TicketWorkspaceId, ValidatedKeySetSnapshot, WorkspaceGrant,
    WorkspacePermissions,
};

#[cfg(test)]
#[path = "ticket_key_custody_test.rs"]
mod tests;
