//! The host's ticket signing-key custody, as the feed and issuance use it.
//!
//! Each host implements this with its own ML-DSA-65 and AES-256-GCM ports, its KEK document,
//! its owner cache and its owning store, calling the one core custody implementation
//! (`ticket_key_custody`). Core never holds a seed or a KEK.

use crate::ticket_key_custody::{
    IssuedTicket, TicketIssuanceClaims, TicketKeyCustodyError, ValidatedKeySetSnapshot,
};
use crate::ticket_key_custody_owner_ops::{OwnerKeyCallContext, OwnerKeyResult};
use central_link_protocol::person_link_rpc::TicketSigningKeyId;
use futures_util::future::BoxFuture;

pub trait TicketCustodyPort: Send + Sync {
    fn list_owner_keys(&self) -> BoxFuture<'_, OwnerKeyResult>;
    fn owner_stage_key(&self, ctx: OwnerKeyCallContext) -> BoxFuture<'_, OwnerKeyResult>;
    fn owner_activate_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult>;
    fn owner_retire_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult>;
    fn owner_revoke_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult>;
    /// Returns true only when this call committed a new stage and its feed event.
    fn stage_genesis_if_pending(&self) -> BoxFuture<'_, Result<bool, TicketKeyCustodyError>> {
        Box::pin(async { Ok(false) })
    }

    /// Issues one ticket through the three-step guarded issuance (Track 1 §5).
    fn issue(
        &self,
        claims: TicketIssuanceClaims,
    ) -> BoxFuture<'_, Result<IssuedTicket, TicketKeyCustodyError>>;

    /// The usable keys, each published only from its unwrap-and-derive result (Track 1 §4.4).
    fn published_keys(
        &self,
    ) -> BoxFuture<'_, Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>>;
}
