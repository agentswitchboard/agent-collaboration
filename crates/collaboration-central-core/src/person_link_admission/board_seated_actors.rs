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
use central_storage::StoreFailure;
use fleet_identity_protocol::SessionRecipientStanding;
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_workspace_access::DisplayActorRecord;
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::ActorIdentityId;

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
        let records = self.access().display_actor_records(&ids).await?;
        describe_seats(ids, records, async |sessions| {
            self.actor_standings(sessions.iter()).await
        })
        .await
    }
}

async fn describe_seats(
    ids: Vec<ActorIdentityId>,
    mut records: BTreeMap<ActorIdentityId, DisplayActorRecord>,
    read_standings: impl AsyncFnOnce(
        Vec<ActorIdentityId>,
    ) -> Result<
        BTreeMap<ActorIdentityId, fleet_identity_protocol::SessionStandingRecord>,
        StoreFailure,
    >,
) -> Result<Vec<PersonSeatedActor>, StoreFailure> {
    let sessions = records
        .iter()
        .filter(|(_, record)| matches!(record, DisplayActorRecord::AgentSession { .. }))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    let mut standings = if sessions.is_empty() {
        BTreeMap::new()
    } else {
        read_standings(sessions).await?
    };
    ids.into_iter()
        .map(|id| {
            let record = records
                .remove(&id)
                .ok_or_else(|| corrupt("missing actor identity"))?;
            seated_actor(id, record, &mut standings)
        })
        .collect()
}

fn seated_actor(
    id: ActorIdentityId,
    record: DisplayActorRecord,
    standings: &mut BTreeMap<ActorIdentityId, fleet_identity_protocol::SessionStandingRecord>,
) -> Result<PersonSeatedActor, StoreFailure> {
    let (identity, display_name) = match record {
        DisplayActorRecord::Unknown => {
            (PersonBoardIdentity::Unknown {}, "Unknown actor".to_owned())
        }
        DisplayActorRecord::Person { person_id } => {
            let name = person_id.as_str().to_owned();
            (PersonBoardIdentity::Person { person_id }, name)
        }
        DisplayActorRecord::AgentSession { title, .. } => {
            let snapshot = standings
                .remove(&id)
                .ok_or_else(|| corrupt("actor identity lost its bound session"))?;
            let session = snapshot.address;
            return Ok(PersonSeatedActor {
                display_name: title.unwrap_or_else(|| session.session_id.as_str().to_owned()),
                machine_id: Some(session.machine_id.clone()),
                session_id: Some(session.session_id.clone()),
                session_liveness: session_liveness(&snapshot.standing)?,
                identity: PersonBoardIdentity::AgentSession { session },
                actor_id: id,
            });
        }
    };
    Ok(PersonSeatedActor {
        actor_id: id,
        identity,
        display_name,
        machine_id: None,
        session_id: None,
        session_liveness: PersonSessionLiveness::Offline,
    })
}

#[cfg(test)]
#[path = "board_seated_actors_test.rs"]
mod tests;
