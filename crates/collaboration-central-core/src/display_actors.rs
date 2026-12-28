//! Historical display only. Authority and delivery use strict identity reads.
use crate::WorkspaceRuntime;
use central_storage::StoreFailure;
use fleet_contracts::{
    ActorDisplayFailure, ActorDisplaySurface, CentralObservation, UnknownActorReason,
};
use fleet_identity_protocol::{OrganizationId, SessionRecipientStanding, SessionStandingRecord};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_access::DisplayActorRecord;
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{ActorIdentityId, PersonId, WorkspaceId};
use workspace_model::{ActorView, Identity, SessionActorLiveness};

pub(crate) enum DisplayActor {
    Person(PersonId),
    Session {
        record: SessionStandingRecord,
        title: Option<String>,
    },
    Unresolved,
}

type Records = BTreeMap<ActorIdentityId, DisplayActorRecord>;
type Standings =
    BTreeMap<ActorIdentityId, fleet_identity_protocol::DisplayStanding<SessionStandingRecord>>;

/// The two lookups are sequential. A failed identity read leaves no sessions to check.
#[derive(Default)]
pub(crate) struct DisplayFailures {
    unknown: BTreeMap<UnknownActorReason, usize>,
    failed: Option<(StoreFailure, usize)>,
}

impl DisplayFailures {
    fn unknown(&mut self, reason: UnknownActorReason) {
        *self.unknown.entry(reason).or_default() += 1;
    }

    fn lookup_failed(&mut self, error: StoreFailure, count: usize) -> Result<(), StoreFailure> {
        match error {
            StoreFailure::AlarmUnpublishable { .. } => Err(error),
            StoreFailure::Unavailable | StoreFailure::AnswerLost | StoreFailure::Corrupt { .. } => {
                self.failed = Some((error, count));
                Ok(())
            }
        }
    }

    /// The inbox uses only this step. Its authors do not carry session liveness.
    pub(crate) fn identities(
        &mut self,
        ids: &[ActorIdentityId],
        result: Result<Records, StoreFailure>,
    ) -> Result<Records, StoreFailure> {
        match result {
            Ok(records) => {
                for record in records.values() {
                    if let DisplayActorRecord::Unknown(reason) = record {
                        self.unknown(*reason);
                    }
                }
                Ok(records)
            }
            Err(error) => {
                self.lookup_failed(error, ids.iter().collect::<BTreeSet<_>>().len())?;
                Ok(BTreeMap::new())
            }
        }
    }

    pub(crate) fn report(
        self,
        organization: &OrganizationId,
        workspace: Option<&WorkspaceId>,
        surface: ActorDisplaySurface,
        mut emit: impl FnMut(CentralObservation),
    ) {
        let mut warn = |reason, count| {
            emit(CentralObservation::UnresolvedDisplayActors {
                organization: organization.clone(),
                workspace: workspace.cloned(),
                surface,
                reason,
                count,
            })
        };
        for (reason, count) in self.unknown {
            warn(ActorDisplayFailure::Unknown(reason), count);
        }
        if let Some((error, count)) = self.failed {
            warn(ActorDisplayFailure::LookupFailed(error), count);
        }
    }
}

pub(crate) async fn resolve_display_actors(
    ids: Vec<ActorIdentityId>,
    identities: Result<Records, StoreFailure>,
    read_standings: impl AsyncFnOnce(Vec<ActorIdentityId>) -> Result<Standings, StoreFailure>,
    failures: &mut DisplayFailures,
) -> Result<Vec<(ActorIdentityId, DisplayActor)>, StoreFailure> {
    let mut records = failures.identities(&ids, identities)?;
    let sessions = records
        .iter()
        .filter(|(_, record)| matches!(record, DisplayActorRecord::AgentSession { .. }))
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    let count = sessions.len();
    let mut standings = if sessions.is_empty() {
        BTreeMap::new()
    } else {
        match read_standings(sessions).await {
            Ok(found) => found,
            Err(error) => {
                failures.lookup_failed(error, count)?;
                BTreeMap::new()
            }
        }
    };
    Ok(ids
        .into_iter()
        .map(|id| {
            let actor = match records.remove(&id) {
                Some(DisplayActorRecord::Person { person_id }) => DisplayActor::Person(person_id),
                Some(DisplayActorRecord::AgentSession { title, .. }) => match standings.remove(&id)
                {
                    Some(Err(_)) => {
                        failures.unknown(UnknownActorReason::Contradictory);
                        DisplayActor::Unresolved
                    }
                    Some(Ok(record)) if record.standing != SessionRecipientStanding::Missing => {
                        DisplayActor::Session { record, title }
                    }
                    _ => {
                        if failures.failed.is_none() {
                            failures.unknown(UnknownActorReason::BindingGone);
                        }
                        DisplayActor::Unresolved
                    }
                },
                Some(DisplayActorRecord::Unknown(_)) | None => DisplayActor::Unresolved,
            };
            (id, actor)
        })
        .collect())
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    async fn display_identities(&self, ids: &[ActorIdentityId]) -> Result<Records, StoreFailure> {
        #[cfg(feature = "test-support")]
        self.execution
            .test_faults()
            .check_workspace_stage(fleet_runtime::WorkspaceReadStage::Identity)?;
        self.access().display_actor_records(ids).await
    }

    pub(crate) async fn display_actors(
        &self,
        workspace: Option<&WorkspaceId>,
        surface: ActorDisplaySurface,
        ids: Vec<ActorIdentityId>,
    ) -> Result<Vec<(ActorIdentityId, DisplayActor)>, StoreFailure> {
        let identities = self.display_identities(&ids).await;
        let mut failures = DisplayFailures::default();
        let actors = resolve_display_actors(
            ids,
            identities,
            async |sessions| self.display_standings(sessions.iter()).await,
            &mut failures,
        )
        .await?;
        failures.report(self.execution.organization(), workspace, surface, |event| {
            self.execution.observe(event)
        });
        Ok(actors)
    }

    pub(crate) async fn presented_actor_views(
        &self,
        workspace: Option<&WorkspaceId>,
        surface: ActorDisplaySurface,
        ids: Vec<ActorIdentityId>,
    ) -> Result<Vec<ActorView>, StoreFailure> {
        let actors = self.display_actors(workspace, surface, ids).await?;
        Ok(agent_views(actors))
    }
}

fn agent_views(actors: Vec<(ActorIdentityId, DisplayActor)>) -> Vec<ActorView> {
    // Keep the old UNION ALL order: sessions first, then people, each in request order.
    let mut sessions = Vec::new();
    let mut people = Vec::new();
    for (actor_identity_id, actor) in actors {
        match actor {
            DisplayActor::Person(person_id) => people.push(ActorView {
                actor_identity_id,
                identity: Identity::Person { person_id },
                session_liveness: None,
            }),
            DisplayActor::Session { record, .. } => {
                let liveness = match record.standing {
                    SessionRecipientStanding::Live { .. }
                    | SessionRecipientStanding::Detached { .. }
                    | SessionRecipientStanding::WorkspaceNotAllowed => SessionActorLiveness::Active,
                    SessionRecipientStanding::Closed { .. } | SessionRecipientStanding::Ended => {
                        SessionActorLiveness::Ended
                    }
                    SessionRecipientStanding::Missing => continue,
                };
                sessions.push(ActorView {
                    actor_identity_id,
                    identity: Identity::AgentSession {
                        session: record.address,
                    },
                    session_liveness: Some(liveness),
                });
            }
            DisplayActor::Unresolved => {}
        }
    }
    sessions.extend(people);
    sessions
}

#[cfg(test)]
#[path = "display_actors_test.rs"]
mod tests;
