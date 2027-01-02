//! The stored form of the Rex pane in which an admitted chat runs.
use crate::{SessionCredentialStoreError as Error, StoredCredentialHarness};
use uuid::Uuid;
use workspace_ids::{MachineId, SessionId, SessionRef};

/// One chat's pane, read back only when every value has its form.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredRexPane {
    pub binding_id: Uuid,
    pub session: SessionRef,
    pub agent_program: StoredCredentialHarness,
    pub rex_server: String,
    pub rex_block_id: String,
    pub rex_session_id: String,
    pub rex_instance_id: Uuid,
    pub program_pid: i32,
    pub program_started_at_ms: i64,
    pub program_name: String,
    pub bound_at_ms: i64,
}

/// The panes that can be read, and how many rows could not.
#[derive(Debug)]
pub struct StoredRexPanes {
    pub panes: Vec<StoredRexPane>,
    pub unreadable: usize,
}

#[derive(sqlx::FromRow)]
pub(crate) struct RexPaneRow {
    pub(crate) binding_id: String,
    pub(crate) agent_session_id: String,
    pub(crate) machine_id: String,
    pub(crate) agent_program: String,
    pub(crate) rex_server: String,
    pub(crate) rex_block_id: String,
    pub(crate) rex_session_id: String,
    pub(crate) rex_instance_id: String,
    pub(crate) program_pid: i64,
    pub(crate) program_started_at_ms: i64,
    pub(crate) program_name: String,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

impl RexPaneRow {
    pub(crate) fn decode(self) -> Result<StoredRexPane, Error> {
        let uuid = |text: &str| Uuid::parse_str(text).map_err(|_| Error::InvalidRecord);
        let binding_id = uuid(&self.binding_id)?;
        if binding_id.get_version_num() != 7
            || self.created_at < 0
            || self.updated_at < 0
            || [
                &self.rex_server,
                &self.rex_block_id,
                &self.rex_session_id,
                &self.program_name,
            ]
            .iter()
            .any(|text| text.is_empty())
        {
            return Err(Error::InvalidRecord);
        }
        Ok(StoredRexPane {
            binding_id,
            session: SessionRef {
                machine_id: self
                    .machine_id
                    .parse::<MachineId>()
                    .map_err(|_| Error::InvalidRecord)?,
                session_id: SessionId::try_from(self.agent_session_id)
                    .map_err(|_| Error::InvalidRecord)?,
            },
            agent_program: StoredCredentialHarness::parse(&self.agent_program)?,
            rex_server: self.rex_server,
            rex_block_id: self.rex_block_id,
            rex_session_id: self.rex_session_id,
            rex_instance_id: uuid(&self.rex_instance_id)?,
            program_pid: i32::try_from(self.program_pid)
                .ok()
                .filter(|pid| *pid > 1)
                .ok_or(Error::InvalidRecord)?,
            program_started_at_ms: self.program_started_at_ms,
            program_name: self.program_name,
            bound_at_ms: self.updated_at,
        })
    }
}
