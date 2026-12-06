//! Ask-to-Join values: the requester's note, the request's closed lifecycle
//! state and why it reached that state (`data-and-access-spec` DA-E4, DA-R3).

use super::stored_codes::stored_code;
use serde::{Deserialize, Serialize};

/// The most Unicode scalar values a join note may hold.
pub const JOIN_NOTE_MAX_CHARACTERS: usize = 500;

/// A requester's optional message to the workspace's managers: 1 to 500
/// characters, without control characters other than newline and tab.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("minLength" = 1, "maxLength" = JOIN_NOTE_MAX_CHARACTERS))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct JoinNote(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error(
    "a join note must hold 1 to 500 characters without control characters other than newline and tab"
)]
pub struct InvalidJoinNote;

impl TryFrom<String> for JoinNote {
    type Error = InvalidJoinNote;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let characters = value.chars().count();
        let forbidden = value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'));
        if characters == 0 || characters > JOIN_NOTE_MAX_CHARACTERS || forbidden {
            return Err(InvalidJoinNote);
        }
        Ok(Self(value))
    }
}

impl From<JoinNote> for String {
    fn from(note: JoinNote) -> Self {
        note.0
    }
}

impl JoinNote {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

stored_code! {
    /// Where one Ask-to-Join request stands. Every state but `Pending` is terminal.
    pub enum JoinRequestState {
        Pending => "pending",
        Approved => "approved",
        Declined => "declined",
        Withdrawn => "withdrawn",
        Expired => "expired",
        Superseded => "superseded",
    }
}

stored_code! {
    /// Why a request left `Pending`.
    pub enum JoinRequestResolution {
        /// A Workspace Manager approved it.
        ManagerApproved => "manager_approved",
        /// A Workspace Manager declined it.
        ManagerDeclined => "manager_declined",
        /// A manager decided it after the requester's Sign-in standing changed
        /// from the pinned revisions; it closes declined with no enrollment.
        RequesterStandingChanged => "requester_standing_changed",
        /// The requester withdrew it.
        RequesterWithdrew => "requester_withdrew",
        /// Central's clock reached `expires_at`.
        Expired => "expired",
        /// The requester was added directly (`AddMember` or `JoinWorkspaceAsOwner`).
        DirectEnrollment => "direct_enrollment",
        /// The workspace was archived.
        WorkspaceArchived => "workspace_archived",
    }
}

/// A request's state, reason and decision metadata disagree.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum JoinRequestOutcomeError {
    #[error("a {state:?} join request cannot carry resolution {resolution:?}")]
    ResolutionMismatch {
        state: JoinRequestState,
        resolution: Option<JoinRequestResolution>,
    },
    #[error("a {state:?} join request has a decider exactly when a manager decided it")]
    DeciderMismatch { state: JoinRequestState },
    #[error("a {state:?} join request has a decision time exactly when it is terminal")]
    DecidedAtMismatch { state: JoinRequestState },
}

impl JoinRequestState {
    /// Whether the state ends the request.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Pending)
    }

    /// Whether a Workspace Manager's decision produced this state.
    #[must_use]
    pub const fn is_manager_decided(self) -> bool {
        matches!(self, Self::Approved | Self::Declined)
    }

    /// The resolution is absent exactly while pending and names a reason this
    /// state can end with.
    pub fn check_resolution(
        self,
        resolution: Option<JoinRequestResolution>,
    ) -> Result<(), JoinRequestOutcomeError> {
        use JoinRequestResolution as Reason;
        let consistent = match (self, resolution) {
            (Self::Pending, None)
            | (Self::Approved, Some(Reason::ManagerApproved))
            | (Self::Declined, Some(Reason::ManagerDeclined | Reason::RequesterStandingChanged))
            | (Self::Withdrawn, Some(Reason::RequesterWithdrew))
            | (Self::Expired, Some(Reason::Expired))
            | (Self::Superseded, Some(Reason::DirectEnrollment | Reason::WorkspaceArchived)) => {
                true
            }
            (
                Self::Pending
                | Self::Approved
                | Self::Declined
                | Self::Withdrawn
                | Self::Expired
                | Self::Superseded,
                _,
            ) => false,
        };
        if consistent {
            Ok(())
        } else {
            Err(JoinRequestOutcomeError::ResolutionMismatch {
                state: self,
                resolution,
            })
        }
    }

    /// A decider is recorded exactly for manager decisions, and a decision time
    /// exactly for terminal states.
    pub fn check_decision(
        self,
        has_decider: bool,
        has_decided_at: bool,
    ) -> Result<(), JoinRequestOutcomeError> {
        if has_decider != self.is_manager_decided() {
            return Err(JoinRequestOutcomeError::DeciderMismatch { state: self });
        }
        if has_decided_at != self.is_terminal() {
            return Err(JoinRequestOutcomeError::DecidedAtMismatch { state: self });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "join_request_values_test.rs"]
mod tests;
