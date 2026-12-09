//! How a person's Board pages describe the actors seated on a thread or named
//! by a post (`workspaces-boards-and-nudge/DEL-BN-1`, E4).
//!
//! A session is `active` while Central would hand it a new message now: it is
//! live on a current enrollment whose machine may use its workspace. Central
//! records no machine connection presence and no idle state, so a session that
//! ended, was detached or lost its machine's allowance is `offline`, and `idle`
//! is never answered. A person is not a session and is always `offline`.
use crate::WorkspaceRuntime;
use central_link_protocol::person_link_rpc::{
    PersonBoardIdentity, PersonSeatedActor, PersonSessionLiveness,
};
use central_storage::{SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::SessionRecipientStanding;
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores, stored_values::string, workspace_decode_error::corrupt,
};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::ActorIdentityId;
use workspace_model::Identity;

/// The liveness a seated session shows for its recipient standing.
pub(crate) fn session_liveness(
    standing: &SessionRecipientStanding,
) -> Result<PersonSessionLiveness, StoreFailure> {
    match standing {
        SessionRecipientStanding::Live { .. } => Ok(PersonSessionLiveness::Active),
        SessionRecipientStanding::Detached { .. }
        | SessionRecipientStanding::WorkspaceNotAllowed
        | SessionRecipientStanding::Ended => Ok(PersonSessionLiveness::Offline),
        SessionRecipientStanding::Missing => Err(corrupt("actor identity lost its bound session")),
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Each named actor once, in the order first named.
    pub(super) async fn person_board_actors(
        &self,
        named: impl IntoIterator<Item = ActorIdentityId>,
    ) -> Result<Vec<PersonSeatedActor>, StoreFailure> {
        let mut seen = BTreeSet::new();
        let ids: Vec<ActorIdentityId> = named
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let views: BTreeMap<ActorIdentityId, Identity> = self
            .access()
            .actor_views(&ids)
            .await?
            .into_iter()
            .map(|view| (view.actor_identity_id, view.identity))
            .collect();
        let titles = self.session_titles(&ids).await?;
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        let mut actors = Vec::with_capacity(ids.len());
        for id in ids {
            let identity = views
                .get(&id)
                .cloned()
                .ok_or_else(|| corrupt("missing actor identity"))?;
            let actor = match identity {
                Identity::AgentSession { session } => {
                    let standing = dispatcher
                        .session_recipient_standing(self.execution.organization(), &session)
                        .await?;
                    PersonSeatedActor {
                        display_name: titles
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| session.session_id.as_str().to_owned()),
                        machine_id: Some(session.machine_id.clone()),
                        session_id: Some(session.session_id.clone()),
                        session_liveness: session_liveness(&standing)?,
                        identity: PersonBoardIdentity::AgentSession { session },
                        actor_id: id,
                    }
                }
                Identity::Person { person_id } => PersonSeatedActor {
                    display_name: person_id.as_str().to_owned(),
                    machine_id: None,
                    session_id: None,
                    session_liveness: PersonSessionLiveness::Offline,
                    identity: PersonBoardIdentity::Person { person_id },
                    actor_id: id,
                },
            };
            actors.push(actor);
        }
        Ok(actors)
    }

    /// The titles the Router gave the named sessions; an untitled session and
    /// an actor that is not a session have none.
    async fn session_titles(
        &self,
        ids: &[ActorIdentityId],
    ) -> Result<BTreeMap<ActorIdentityId, String>, StoreFailure> {
        let ids = serde_json::to_string(ids).map_err(|_| corrupt("actor ids"))?;
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: "SELECT central_session_id, title FROM actor_machine_sessions \
                      WHERE central_session_id IN (SELECT value FROM json_each(?1)) \
                      AND title IS NOT NULL",
                args: vec![SqlValue::Text(ids)],
            })
            .await?;
        rows.rows
            .iter()
            .map(|row| {
                Ok((
                    string(&rows, row, "central_session_id")?
                        .parse()
                        .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))?,
                    string(&rows, row, "title")?.to_owned(),
                ))
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "board_seated_actors_test.rs"]
mod tests;
