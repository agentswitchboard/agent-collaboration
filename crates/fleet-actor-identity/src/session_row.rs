//! Decode named storage columns into checked lifecycle facts, and name the
//! stored spellings of each enum. Every stored value is validated here; none
//! is coerced.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_engine_model::{EngineTime, supported_time};
use central_storage::{CorruptReason, StoreFailure};
use fleet_identity_protocol::{
    AgentProgram, AttachmentGeneration, EndedSessionCause, EnrollmentId, HarnessKind, SessionKind,
    SessionTime,
};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

use crate::{
    RecordedSessionCreator, RegisteredSession, SecretBindingState, SessionAttachment,
    SessionLaunch, SessionSecretHash, SessionState,
};

#[derive(sqlx::FromRow)]
pub(crate) struct StoredSessionRow {
    pub(super) central_session_id: String,
    pub(super) launch_machine_id: String,
    pub(super) launch_enrollment_id: String,
    pub(super) launch_agent_session_id: String,
    pub(super) current_machine_id: String,
    pub(super) current_enrollment_id: String,
    pub(super) current_agent_session_id: String,
    pub(super) attachment_generation: i64,
    pub(super) workspace_id: String,
    pub(super) agent_program: String,
    pub(super) custom_agent_id: Option<String>,
    pub(super) custom_agent_name: Option<String>,
    pub(super) session_kind: String,
    pub(super) creator_kind: String,
    pub(super) creator_actor_id: Option<String>,
    pub(super) created_by_person_id: Option<String>,
    pub(super) secret_hash: String,
    pub(super) secret_binding_state: String,
    pub(super) session_state: String,
    pub(super) registered_at: String,
    pub(super) settled_cause: Option<String>,
    pub(super) settled_at: Option<String>,
    pub(super) parent_session_id: Option<String>,
}

impl StoredSessionRow {
    pub(crate) fn decode(self) -> Result<SessionState, StoreFailure> {
        // Each creator kind carries exactly its own identity column; rows
        // from before 0028 hold NULL in `created_by_person_id`.
        let creator = match (
            self.creator_kind.as_str(),
            self.creator_actor_id.as_deref(),
            self.created_by_person_id.as_deref(),
        ) {
            ("operator", None, None) => RecordedSessionCreator::Operator,
            ("session", Some(actor_id), None) => {
                RecordedSessionCreator::Session(parse(actor_id, "creator_actor_id")?)
            }
            ("person", None, Some(person_id)) => {
                RecordedSessionCreator::Person(parse(person_id, "created_by_person_id")?)
            }
            ("operator" | "session" | "person", _, _) => {
                return Err(corrupt("actor_machine_sessions.creator"));
            }
            _ => return Err(unknown("creator_kind")),
        };
        let kind = match (
            self.session_kind.as_str(),
            self.parent_session_id.as_deref(),
        ) {
            ("ordinary", None) => SessionKind::Ordinary {},
            ("delegate", Some(parent)) => {
                let parent: CentralSessionId = parse(parent, "parent_session_id")?;
                // A delegate is asked for by its parent, and by nobody else.
                if creator != RecordedSessionCreator::Session(parent.clone()) {
                    return Err(corrupt("parent_session_id"));
                }
                SessionKind::Delegate { parent }
            }
            ("ordinary" | "delegate", _) => return Err(corrupt("parent_session_id")),
            _ => return Err(unknown("session_kind")),
        };
        let session_id = parse::<CentralSessionId>(&self.central_session_id, "central_session_id")?;
        if matches!(&creator, RecordedSessionCreator::Session(creator_id) if creator_id == &session_id)
        {
            return Err(corrupt("creator_actor_id"));
        }
        let launch = SessionLaunch {
            session_id,
            machine_id: parse::<MachineId>(&self.launch_machine_id, "launch_machine_id")?,
            enrollment_id: EnrollmentId::try_from(self.launch_enrollment_id)
                .map_err(|_| corrupt("launch_enrollment_id"))?,
            agent_session_id: parse::<SessionId>(
                &self.launch_agent_session_id,
                "launch_agent_session_id",
            )?,
            workspace_id: parse::<WorkspaceId>(&self.workspace_id, "workspace_id")?,
            creator,
            agent_program: decode_agent_program(
                &self.agent_program,
                self.custom_agent_id.as_deref(),
                self.custom_agent_name.as_deref(),
            )?,
            kind,
        };
        let attachment = SessionAttachment {
            machine_id: parse::<MachineId>(&self.current_machine_id, "current_machine_id")?,
            enrollment_id: EnrollmentId::try_from(self.current_enrollment_id)
                .map_err(|_| corrupt("current_enrollment_id"))?,
            agent_session_id: parse::<SessionId>(
                &self.current_agent_session_id,
                "current_agent_session_id",
            )?,
            generation: AttachmentGeneration::try_from(self.attachment_generation)
                .map_err(|_| corrupt("attachment_generation"))?,
        };
        let decoded_hash = URL_SAFE_NO_PAD
            .decode(self.secret_hash)
            .map_err(|_| corrupt("secret_hash"))?;
        let session = RegisteredSession {
            launch,
            attachment,
            secret_hash: SessionSecretHash(
                decoded_hash
                    .try_into()
                    .map_err(|_| corrupt("secret_hash"))?,
            ),
            binding: decode_binding(&self.secret_binding_state)?,
            registered_at: decode_time(self.registered_at)?,
        };
        match (
            self.session_state.as_str(),
            self.settled_cause,
            self.settled_at,
        ) {
            ("active", None, None) => Ok(SessionState::Active(session)),
            ("detached", None, None) => Ok(SessionState::Detached {
                detached_at: session.registered_at,
                session,
            }),
            ("ended", Some(cause), Some(at)) => {
                let at = decode_time(at)?;
                if at < session.registered_at {
                    return Err(corrupt("settled_at"));
                }
                Ok(SessionState::Ended {
                    session,
                    cause: decode_end(&cause)?,
                    at,
                })
            }
            ("active" | "detached" | "ended", _, _) => Err(corrupt("session_state")),
            _ => Err(unknown("session_state")),
        }
    }
}

pub(crate) fn decode_time(raw: String) -> Result<EngineTime, StoreFailure> {
    let timestamp =
        SessionTime::try_from(raw).map_err(|_| corrupt("actor_machine_sessions.timestamp"))?;
    timestamp
        .as_str()
        .parse::<EngineTime>()
        .ok()
        .filter(|time| supported_time(*time))
        .ok_or_else(|| corrupt("actor_machine_sessions.timestamp"))
}

pub(crate) fn parse<Value: std::str::FromStr>(
    raw: &str,
    field: &str,
) -> Result<Value, StoreFailure> {
    raw.parse().map_err(|_| corrupt(field))
}

fn unknown(column: &str) -> StoreFailure {
    StoreFailure::Corrupt {
        reason: CorruptReason::UnknownKind {
            column: column.to_owned(),
        },
    }
}

/// All Central projections use the same invariant for a stored program.
fn decode_agent_program(
    tag: &str,
    id: Option<&str>,
    name: Option<&str>,
) -> Result<AgentProgram, StoreFailure> {
    use fleet_identity_protocol::{InvalidAgentProgram, InvalidCustomAgent};
    AgentProgram::from_parts(tag, id, name).map_err(|error| match error {
        InvalidAgentProgram::Unknown => unknown("agent_program"),
        InvalidAgentProgram::Inconsistent => corrupt("actor_machine_sessions.agent_program"),
        InvalidAgentProgram::InvalidCustom(InvalidCustomAgent::Id) => corrupt("custom_agent_id"),
        InvalidAgentProgram::InvalidCustom(InvalidCustomAgent::Name) => {
            corrupt("custom_agent_name")
        }
    })
}

pub(crate) fn program_columns(
    program: &AgentProgram,
) -> (&'static str, Option<&str>, Option<&str>) {
    match program {
        AgentProgram::Custom { id, name } => ("custom", Some(id.as_str()), Some(name.as_str())),
        AgentProgram::BuiltIn(kind) => (
            match kind {
                HarnessKind::Codex => "codex",
                HarnessKind::Claude => "claude",
                HarnessKind::Cursor => "cursor",
                HarnessKind::Antigravity => "antigravity",
            },
            None,
            None,
        ),
    }
}

fn decode_binding(raw: &str) -> Result<SecretBindingState, StoreFailure> {
    match raw {
        "unconfirmed" => Ok(SecretBindingState::Unconfirmed),
        "confirmed" => Ok(SecretBindingState::Confirmed),
        _ => Err(unknown("secret_binding_state")),
    }
}

fn decode_end(raw: &str) -> Result<EndedSessionCause, StoreFailure> {
    match raw {
        "ended_for_good" => Ok(EndedSessionCause::EndedForGood {}),
        "given_up" => Ok(EndedSessionCause::GivenUp {}),
        "revoked" => Ok(EndedSessionCause::Revoked {}),
        "machine_revoked" => Ok(EndedSessionCause::MachineRevoked {}),
        _ => Err(unknown("settled_cause")),
    }
}

pub(crate) fn end_name(cause: &EndedSessionCause) -> &'static str {
    match cause {
        EndedSessionCause::EndedForGood {} => "ended_for_good",
        EndedSessionCause::GivenUp {} => "given_up",
        EndedSessionCause::Revoked {} => "revoked",
        EndedSessionCause::MachineRevoked {} => "machine_revoked",
    }
}
#[cfg(test)]
#[path = "session_row_test.rs"]
mod tests;
