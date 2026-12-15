//! Central recipient lookup for admitted Send/Set and notice requests.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_identity_protocol::{OrganizationId, SessionRecipientStanding, SessionStandingRecord};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::collections::BTreeMap;
use workspace_ids::{CentralSessionId, SessionRef};
use workspace_model::{
    ActorIdentityId, ActorView, Identity, SessionActorLiveness, central_mail::CentralMailRefusal,
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn presented_actor_views(
        &self,
        ids: &[ActorIdentityId],
    ) -> Result<Vec<ActorView>, StoreFailure> {
        let mut actors = self.access().actor_views(ids).await?;
        let standings = self
            .actor_standings(actors.iter().filter_map(|actor| match actor.identity {
                Identity::AgentSession { .. } => Some(&actor.actor_identity_id),
                Identity::Person { .. } => None,
            }))
            .await?;
        for actor in &mut actors {
            if let Identity::AgentSession { session } = &mut actor.identity {
                let record = standings
                    .get(&actor.actor_identity_id)
                    .ok_or_else(|| corrupt("actor identity lost its bound session"))?;
                *session = record.address.clone();
                actor.session_liveness = Some(match record.standing {
                    SessionRecipientStanding::Live { .. }
                    | SessionRecipientStanding::Detached { .. }
                    | SessionRecipientStanding::WorkspaceNotAllowed => SessionActorLiveness::Active,
                    SessionRecipientStanding::Ended => SessionActorLiveness::Ended,
                    SessionRecipientStanding::Missing => {
                        return Err(corrupt("actor identity lost its bound session"));
                    }
                });
            }
        }
        Ok(actors)
    }

    pub(crate) async fn actor_standings<'a>(
        &self,
        actors: impl Iterator<Item = &'a ActorIdentityId>,
    ) -> Result<BTreeMap<ActorIdentityId, SessionStandingRecord>, StoreFailure> {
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
        let mut records = dispatcher
            .session_recipient_standings_by_ids(self.execution.organization(), &ids)
            .await?;
        bindings
            .into_iter()
            .map(|(id, actor)| {
                let record = records
                    .remove(&id)
                    .ok_or_else(|| corrupt("actor identity lost its bound session"))?;
                Ok((actor, record))
            })
            .collect()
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
