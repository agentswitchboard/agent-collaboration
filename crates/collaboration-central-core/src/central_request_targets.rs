//! Central recipient lookup for admitted Send/Set and notice requests.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{OrganizationId, SessionRecipientStanding};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_ids::SessionRef;
use workspace_model::{
    ActorIdentityId, ActorView, Identity, SessionActorLiveness, central_mail::CentralMailRefusal,
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn presented_actor_views(
        &self,
        ids: &[ActorIdentityId],
    ) -> Result<Vec<ActorView>, StoreFailure> {
        let mut actors = self.access().actor_views(ids).await?;
        for actor in &mut actors {
            if let Identity::AgentSession { session } = &actor.identity {
                let dispatcher = self
                    .link_call_dispatcher
                    .as_deref()
                    .ok_or(StoreFailure::Unavailable)?;
                actor.session_liveness = Some(
                    match dispatcher
                        .session_recipient_standing(self.execution.organization(), session)
                        .await?
                    {
                        SessionRecipientStanding::Live { .. }
                        | SessionRecipientStanding::Detached { .. }
                        | SessionRecipientStanding::WorkspaceNotAllowed => {
                            SessionActorLiveness::Active
                        }
                        SessionRecipientStanding::Ended => SessionActorLiveness::Ended,
                        SessionRecipientStanding::Missing => {
                            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                                "actor identity lost its bound session",
                            ));
                        }
                    },
                );
            }
        }
        Ok(actors)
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
