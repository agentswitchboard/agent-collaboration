//! The UUIDv7 identities a link client mints, all from its one injected clock.

use super::LinkClient;
use central_link_protocol::CorrelationId;
use workspace_ids::{IdValidationError, RouterRunId, TicketAuthoritySyncId};

impl LinkClient {
    pub(super) fn next_correlation(&mut self) -> CorrelationId {
        CorrelationId::mint(self.id_timestamp())
    }

    /// Mint the run identifier before the binding owner attempts its first connection.
    pub fn mint_router_run(&self) -> Result<RouterRunId, IdValidationError> {
        uuid::Uuid::new_v7(self.id_timestamp())
            .to_string()
            .try_into()
    }

    /// Mint the identity of one ticket-authority sync session on the current connection.
    pub fn mint_ticket_authority_sync(&self) -> Result<TicketAuthoritySyncId, IdValidationError> {
        uuid::Uuid::new_v7(self.id_timestamp())
            .to_string()
            .try_into()
    }

    fn id_timestamp(&self) -> uuid::Timestamp {
        let millis = u64::try_from(self.clock.utc_now().timestamp_millis()).unwrap_or(0);
        let nanos = u32::try_from(millis % 1000)
            .unwrap_or(0)
            .saturating_mul(1_000_000);
        uuid::Timestamp::from_unix(&self.id_context, millis / 1000, nanos)
    }
}
