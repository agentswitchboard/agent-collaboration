//! Central recipient lookup for admitted Send/Set and notice requests.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{OrganizationId, SessionRecipientStanding, SessionStandingRecord};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::collections::BTreeMap;
use workspace_ids::{CentralSessionId, SessionRef};
use workspace_model::{ActorIdentityId, central_mail::CentralMailRefusal};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn thread_creator_missing_held(
        &self,
        creator: &ActorIdentityId,
    ) -> Result<bool, StoreFailure> {
        match self.access().read_actor_identity(creator).await? {
            None => Ok(true),
            Some(workspace_model::Identity::Person { .. }) => Ok(false),
            Some(workspace_model::Identity::AgentSession { session }) => {
                let dispatcher = self
                    .link_call_dispatcher
                    .as_deref()
                    .ok_or(StoreFailure::Unavailable)?;
                let standing = dispatcher
                    .session_recipient_standing(self.execution.organization(), &session)
                    .await?;
                Ok(matches!(
                    standing,
                    SessionRecipientStanding::Ended
                        | SessionRecipientStanding::Detached { .. }
                        | SessionRecipientStanding::Missing
                ))
            }
        }
    }

    pub(crate) async fn display_standings<'a>(
        &self,
        actors: impl Iterator<Item = &'a ActorIdentityId>,
    ) -> Result<
        BTreeMap<ActorIdentityId, fleet_identity_protocol::DisplayStanding<SessionStandingRecord>>,
        StoreFailure,
    > {
        let bindings = actors
            .map(|actor| {
                let id: CentralSessionId = actor
                    .as_str()
                    .parse()
                    .map_err(|_| corrupt("actor_identities.actor_id"))?;
                Ok((id, actor.clone()))
            })
            .collect::<Result<BTreeMap<_, _>, StoreFailure>>()?;
        if bindings.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids = bindings.keys().cloned().collect::<Vec<_>>();
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        #[cfg(feature = "test-support")]
        self.execution
            .test_faults()
            .check_workspace_stage(fleet_runtime::WorkspaceReadStage::Standing)?;
        #[cfg(feature = "test-support")]
        self.execution.test_faults().record_standing_read();
        let mut records = dispatcher
            .session_recipient_standings_by_ids(self.execution.organization(), &ids)
            .await?;
        Ok(bindings
            .into_iter()
            .filter_map(|(id, actor)| records.remove(&id).map(|record| (actor, record)))
            .collect())
    }

    /// The organization turn spans this read and the addressed write.
    pub(crate) async fn recipient_standing_held(
        &self,
        organization: &OrganizationId,
        target: &SessionRef,
    ) -> Result<Result<workspace_ids::CentralSessionId, CentralMailRefusal>, StoreFailure> {
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        Ok(
            match dispatcher
                .session_recipient_standing(organization, target)
                .await?
            {
                SessionRecipientStanding::Missing => Err(CentralMailRefusal::UnknownSession {
                    target: target.clone(),
                }),
                SessionRecipientStanding::Closed { .. } => {
                    Err(CentralMailRefusal::RecipientSessionClosed {
                        target: target.clone(),
                    })
                }
                SessionRecipientStanding::Ended => Err(CentralMailRefusal::RecipientSessionEnded {
                    target: target.clone(),
                }),
                SessionRecipientStanding::WorkspaceNotAllowed
                | SessionRecipientStanding::Detached { .. } => Err(CentralMailRefusal::Workspace(
                    workspace_model::RefusalReason::WorkspaceNotAllowed,
                )),
                SessionRecipientStanding::Live { session_id } => Ok(session_id),
            },
        )
    }

    /// The organization turn spans this read and the addressed write.
    pub(crate) async fn recipient_refusal_held(
        &self,
        organization: &OrganizationId,
        target: &SessionRef,
    ) -> Result<Option<CentralMailRefusal>, StoreFailure> {
        Ok(self
            .recipient_standing_held(organization, target)
            .await?
            .err())
    }
}
