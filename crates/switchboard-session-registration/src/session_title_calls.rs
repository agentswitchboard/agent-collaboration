//! Send one numbered title update to Central over the registered work link
//! (`sessions/DEL-22`, R57).
use super::{CALL_BUDGET, ProviderSessionRegistration};
use crate::session_title_projection::PendingTitleUpdate;
use central_link_protocol::session_lifecycle_rpc::UpdateSessionTitleRpc;
use fleet_identity_protocol::UpdateSessionTitleReply;
use switchboard_message_system::CentralWorkOutcome;

/// Central gave no answer for the update. The projection still holds the
/// title as its newest, so the caller observes it again once a link is up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TitleUpdateNotAnswered {
    #[error("no registered work link is available")]
    NoLink,
    #[error("the update may have reached Central but its answer was lost")]
    AnswerLost,
    #[error("the link or Central refused the call")]
    Refused,
    #[error("the update did not reach Central")]
    NotReached,
}

impl ProviderSessionRegistration {
    /// Send `update` on the current registered link and return Central's
    /// answer for [`crate::SessionTitleProjection::settle`].
    pub async fn send_title_update(
        &self,
        update: &PendingTitleUpdate,
    ) -> Result<UpdateSessionTitleReply, TitleUpdateNotAnswered> {
        let link = self
            .calls
            .registered_link()
            .map_err(|_| TitleUpdateNotAnswered::NoLink)?;
        match self
            .calls
            .call_on::<UpdateSessionTitleRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                update.request().clone(),
                self.clock.monotonic_now().after(CALL_BUDGET),
            )
            .await
        {
            CentralWorkOutcome::Answered(reply) => Ok(reply),
            CentralWorkOutcome::AnswerLost(_) => Err(TitleUpdateNotAnswered::AnswerLost),
            CentralWorkOutcome::RefusedByCentral(_) | CentralWorkOutcome::RefusedByLink(_) => {
                Err(TitleUpdateNotAnswered::Refused)
            }
            CentralWorkOutcome::NotReached(_) => Err(TitleUpdateNotAnswered::NotReached),
        }
    }
}
