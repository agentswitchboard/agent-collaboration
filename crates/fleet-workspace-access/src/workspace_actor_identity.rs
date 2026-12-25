use crate::WorkspaceAccess;
use central_storage::{GuardedStatement, ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_contracts::UnknownActorReason;
use fleet_runtime_ports::stored_values::{column, format_utc_millis, string};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{PersonId, SessionRef};
use workspace_model::{
    ActorIdentity, ActorIdentityId, ActorRef, ActorView, Identity, RefusalReason, Timestamp,
    central_mail::NoticeCadence,
};

/// A historical reference can be displayed even when it cannot name a caller or recipient.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DisplayActorRecord {
    AgentSession {
        session: SessionRef,
        title: Option<String>,
    },
    Person {
        person_id: PersonId,
    },
    Unknown(UnknownActorReason),
}

fn display_records(
    ids: &[ActorIdentityId],
    rows: ReadOutcome,
) -> Result<BTreeMap<ActorIdentityId, DisplayActorRecord>, StoreFailure> {
    let mut remaining: BTreeSet<_> = ids.iter().collect();
    let mut records = BTreeMap::new();
    for row in &rows.rows {
        let id = parse_actor_id(&rows, row)?;
        if !remaining.remove(&id) {
            return Err(corrupt("actor_identities.actor_id"));
        }
        let record = display_record(&rows, row).unwrap_or(DisplayActorRecord::Unknown(
            UnknownActorReason::Contradictory,
        ));
        records.insert(id, record);
    }
    for id in remaining {
        records.insert(
            id.clone(),
            DisplayActorRecord::Unknown(UnknownActorReason::NoIdentity),
        );
    }
    Ok(records)
}

fn display_record(
    rows: &ReadOutcome,
    row: &[SqlValue],
) -> Result<DisplayActorRecord, StoreFailure> {
    use SqlValue::{Null, Text};
    let kind = string(rows, row, "actor_kind")?;
    let machine = column(rows, row, "machine_id")?;
    let session = column(rows, row, "agent_session_id")?;
    let title = column(rows, row, "session_title")?;
    let person = column(rows, row, "person_id")?;
    match (kind, machine, session, title, person) {
        ("session" | "person", Null, Null, Null, Null) => {
            Ok(DisplayActorRecord::Unknown(UnknownActorReason::BindingGone))
        }
        ("workspace_bot", Null, Null, Null, Null) => Ok(DisplayActorRecord::Unknown(
            UnknownActorReason::NoDisplayForm,
        )),
        ("person", Null, Null, Null, Text(id)) => Ok(DisplayActorRecord::Person {
            person_id: id.parse().map_err(|_| corrupt("actor_persons.person_id"))?,
        }),
        ("session", Text(machine), Text(session), title, Null) => {
            let title = match title {
                Null => None,
                Text(title) => Some(
                    fleet_contracts::SessionTitle::try_from(title.clone())
                        .map_err(|_| corrupt("actor_machine_sessions.title"))?
                        .into(),
                ),
                _ => return Err(corrupt("actor_machine_sessions.title")),
            };
            Ok(DisplayActorRecord::AgentSession {
                session: SessionRef {
                    machine_id: machine
                        .parse()
                        .map_err(|_| corrupt("actor_machine_sessions.machine_id"))?,
                    session_id: session
                        .parse()
                        .map_err(|_| corrupt("actor_machine_sessions.agent_session_id"))?,
                },
                title,
            })
        }
        _ => Ok(DisplayActorRecord::Unknown(
            UnknownActorReason::Contradictory,
        )),
    }
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

/// The existing actor or the guarded creation statements for an admitted person.
pub struct ActorIdentityPlan {
    pub actor: ActorIdentityId,
    pub statements: Vec<GuardedStatement>,
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceAccess<'_, Host, Stores> {
    /// Find the caller's actor without minting one on a status read.
    pub async fn existing_caller_actor(
        &self,
        caller: &workspace_model::Caller,
    ) -> Result<Option<ActorIdentityId>, StoreFailure> {
        let identity = match caller {
            workspace_model::Caller::Session(session) => Identity::AgentSession {
                session: session.clone(),
            },
            workspace_model::Caller::Person { person_id, .. } => Identity::Person {
                person_id: person_id.clone(),
            },
        };
        self.read_existing_identity_actor(&identity).await
    }

    pub async fn read_existing_identity_actor(
        &self,
        identity: &Identity,
    ) -> Result<Option<ActorIdentityId>, StoreFailure> {
        let (lookup, expected_kind) = match identity {
            Identity::AgentSession { session } => (
                Statement {
                    sql: "SELECT s.central_session_id AS actor_id, a.actor_kind FROM actor_machine_sessions s LEFT JOIN actor_identities a ON a.actor_id=s.central_session_id WHERE s.current_machine_id=? AND s.current_agent_session_id=?",
                    args: vec![text(&session.machine_id), text(&session.session_id)],
                },
                "session",
            ),
            Identity::Person { person_id } => (
                Statement {
                    sql: "SELECT p.actor_id, a.actor_kind FROM actor_persons p LEFT JOIN actor_identities a ON a.actor_id=p.actor_id WHERE p.person_id=?",
                    args: vec![text(person_id)],
                },
                "person",
            ),
        };
        let rows = self.execution.statement_host().read(lookup).await?;
        match rows.rows.as_slice() {
            [] => Ok(None),
            [row] if string(&rows, row, "actor_kind")? == expected_kind => {
                parse_actor_id(&rows, row).map(Some)
            }
            _ => Err(corrupt("actor_identities.actor_kind")),
        }
    }

    pub async fn resolve_identity(
        &self,
        identity: &Identity,
    ) -> Result<ActorIdentityId, StoreFailure> {
        self.read_existing_identity_actor(identity)
            .await?
            .ok_or_else(|| corrupt("admitted caller has no canonical actor"))
    }

    pub async fn resolve_actor_ref(
        &self,
        reference: &ActorRef,
        caller: &ActorIdentityId,
    ) -> Result<Result<ActorIdentityId, RefusalReason>, StoreFailure> {
        match reference {
            ActorRef::Me => Ok(Ok(caller.clone())),
            ActorRef::Actor(actor) => Ok(if self.named_actor(actor).await? {
                Ok(actor.clone())
            } else {
                Err(RefusalReason::UnknownActor {
                    actor_identity_id: actor.clone(),
                })
            }),
            ActorRef::Session(session) => Ok(self
                .read_existing_identity_actor(&Identity::AgentSession {
                    session: session.clone(),
                })
                .await?
                .ok_or(RefusalReason::NoSuchSession)),
        }
    }

    pub async fn display_actor_records(
        &self,
        ids: &[ActorIdentityId],
    ) -> Result<BTreeMap<ActorIdentityId, DisplayActorRecord>, StoreFailure> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let requested = serde_json::to_string(ids).map_err(|_| corrupt("actor ids"))?;
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: include_str!("display_actor_records.sql"),
                args: vec![text(requested)],
            })
            .await?;
        display_records(ids, rows)
    }

    pub async fn actor_views(
        &self,
        ids: &[ActorIdentityId],
    ) -> Result<Vec<ActorView>, StoreFailure> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let rows = self.read_actors(ids).await?;
        let actors = rows
            .rows
            .iter()
            .map(|row| decode_actor(&rows, row).map(ActorView::from))
            .collect::<Result<Vec<_>, _>>()?;
        let present: BTreeSet<_> = actors
            .iter()
            .map(|actor| &actor.actor_identity_id)
            .collect();
        if ids.iter().any(|id| !present.contains(id)) {
            return Err(corrupt("missing actor identity"));
        }
        Ok(actors)
    }

    pub async fn named_actor(&self, actor: &ActorIdentityId) -> Result<bool, StoreFailure> {
        Ok(self.read_actor_identity(actor).await?.is_some())
    }

    pub async fn read_actor_identity(
        &self,
        actor: &ActorIdentityId,
    ) -> Result<Option<Identity>, StoreFailure> {
        let rows = self.read_actors(std::slice::from_ref(actor)).await?;
        match rows.rows.as_slice() {
            [] => Ok(None),
            [row] => Ok(Some(decode_actor(&rows, row)?.identity)),
            _ => Err(corrupt("actor_identities.actor_id")),
        }
    }

    async fn read_actors(&self, ids: &[ActorIdentityId]) -> Result<ReadOutcome, StoreFailure> {
        let ids = serde_json::to_string(ids).map_err(|_| corrupt("actor ids"))?;
        self.execution.statement_host().read(Statement {
            sql: "WITH requested(actor_id) AS (SELECT DISTINCT value FROM json_each(?))
                  SELECT a.actor_id, a.actor_kind, s.current_machine_id AS machine_id, s.current_agent_session_id AS agent_session_id, NULL AS person_id
                  FROM requested r JOIN actor_identities a ON a.actor_id = r.actor_id
                  JOIN actor_machine_sessions s ON s.central_session_id = a.actor_id
                  UNION ALL
                  SELECT a.actor_id, a.actor_kind, NULL, NULL, p.person_id
                  FROM requested r JOIN actor_identities a ON a.actor_id = r.actor_id
                  JOIN actor_persons p ON p.actor_id = a.actor_id",
            args: vec![text(ids)],
        }).await
    }
}

fn parse_actor_id(rows: &ReadOutcome, row: &[SqlValue]) -> Result<ActorIdentityId, StoreFailure> {
    string(rows, row, "actor_id")?
        .parse()
        .map_err(|_| corrupt("actor_identities.actor_id"))
}

fn decode_actor(rows: &ReadOutcome, row: &[SqlValue]) -> Result<ActorIdentity, StoreFailure> {
    let identity = match string(rows, row, "actor_kind")? {
        "session" => Identity::AgentSession {
            session: SessionRef {
                machine_id: string(rows, row, "machine_id")?
                    .parse()
                    .map_err(|_| corrupt("actor_machine_sessions.machine_id"))?,
                session_id: string(rows, row, "agent_session_id")?
                    .parse()
                    .map_err(|_| corrupt("actor_machine_sessions.agent_session_id"))?,
            },
        },
        "person" => Identity::Person {
            person_id: string(rows, row, "person_id")?
                .parse()
                .map_err(|_| corrupt("actor_persons.person_id"))?,
        },
        _ => return Err(corrupt("actor_identities.actor_kind")),
    };
    Ok(ActorIdentity {
        actor_identity_id: parse_actor_id(rows, row)?,
        identity,
    })
}

/// Read the stored cadence used to validate and schedule notice windows.
pub async fn read_notice_cadence(
    host: &impl CentralStore,
    recipient: &ActorIdentityId,
) -> Result<NoticeCadence, StoreFailure> {
    let rows = host
        .read(Statement {
            sql: "SELECT notice_cadence FROM actor_identities WHERE actor_id=?",
            args: vec![text(recipient)],
        })
        .await?;
    let row = rows
        .rows
        .first()
        .ok_or_else(|| corrupt("mail_notification_windows.recipient_actor"))?;
    let cadence: NoticeCadence = serde_json::from_value(serde_json::Value::String(
        string(&rows, row, "notice_cadence")?.to_owned(),
    ))
    .map_err(|_| corrupt("actor_identities.notice_cadence"))?;
    Ok(cadence)
}

/// Plans the guarded write of an admitted session's notice cadence.
pub fn plan_notice_cadence(
    actor: &ActorIdentityId,
    cadence: NoticeCadence,
    updated_at: Timestamp,
) -> Result<GuardedStatement, StoreFailure> {
    use fleet_runtime_ports::guarded_statements::{exact, text};
    let encoded = serde_json::to_value(cadence).map_err(|_| corrupt("notice cadence"))?;
    let cadence_text = encoded.as_str().ok_or_else(|| corrupt("notice cadence"))?;
    let updated_at = format_utc_millis(updated_at);
    Ok(exact(
        "UPDATE actor_identities SET notice_cadence=?,updated_at=? WHERE actor_id=?",
        vec![text(cadence_text), text(updated_at), text(actor)],
    ))
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "workspace_actor_identity_test.rs"]
mod tests;
