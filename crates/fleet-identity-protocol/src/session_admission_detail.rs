//! The stored detail of one `session_admission` durable action approval
//! (`initiative/D119`, P1). Central's governance store writes it when a Mac
//! asks, and the registration transaction that uses the approval rewrites it
//! once with `consumedAt`. Both read it through this one strict codec, so a
//! row with a missing, extra or misspelled field fails as damaged.

use crate::{EnrollmentId, HarnessKind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use workspace_ids::{MachineId, SessionId};

/// Which chat on which enrolled Mac one admission approval admits, and when
/// the Mac used it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionAdmissionDetail {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub agent_session_id: SessionId,
    pub harness: HarnessKind,
    /// Always written, `null` until the one registration that uses it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub consumed_at: Option<DateTime<Utc>>,
}

impl SessionAdmissionDetail {
    /// Decode stored `detail_json`; any other shape is a damaged row.
    pub fn from_stored(stored: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(stored)
    }

    /// The text this detail is stored as.
    pub fn to_stored(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Whether this approval admits exactly this chat on this enrollment.
    #[must_use]
    pub fn admits(
        &self,
        machine_id: &MachineId,
        enrollment_id: &EnrollmentId,
        agent_session_id: &SessionId,
        harness: &HarnessKind,
    ) -> bool {
        &self.machine_id == machine_id
            && &self.enrollment_id == enrollment_id
            && &self.agent_session_id == agent_session_id
            && &self.harness == harness
    }
}

#[cfg(test)]
#[path = "session_admission_detail_test.rs"]
mod tests;
