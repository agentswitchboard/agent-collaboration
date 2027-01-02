//! Opening requests, correlation, and evidence retained before adoption.

use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use crate::harness_identity::HarnessSessionId;
use crate::{
    LifecycleMove, LifecycleRefusal, LoadAttempt, OwnerAddress, ProviderSettingsCatalogRecord,
    ProviderWireFailure, RestoreVia, RunAttempt, SessionGeneration, SettingApplication,
    SettingValueId,
};

/// The caller supplies the current create operation UUID before a generation exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct CreateAttempt(pub uuid::Uuid);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenAttempt {
    Create(CreateAttempt),
    Restore(RunAttempt<LoadAttempt>),
}

/// Per-session Hop 1 MCP bearer credential attached when opening or restoring a session.
///
/// The bearer token is never printed in `Debug` output and is cleared on drop.
#[derive(Clone, Eq, PartialEq)]
pub struct McpSessionAuth {
    bearer_token: String,
}

impl McpSessionAuth {
    #[must_use]
    pub fn new(bearer_token: impl Into<String>) -> Self {
        Self {
            bearer_token: bearer_token.into(),
        }
    }

    #[must_use]
    pub fn bearer_token(&self) -> &str {
        self.bearer_token.as_str()
    }
}

impl Drop for McpSessionAuth {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.bearer_token).into_bytes();
        bytes.fill(0);
    }
}

impl std::fmt::Debug for McpSessionAuth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpSessionAuth")
            .field("bearer_token", &"[REDACTED]")
            .finish()
    }
}

/// The caller's filesystem access policy, independent of the session's requested mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenAccess {
    WriteRestricted,
    WorkspaceWrite,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenSetup {
    pub cwd: PathBuf,
    /// Missing access never authorizes a workspace write.
    pub requested_access: Option<OpenAccess>,
    pub work_roots: SessionWorkRoots,
    pub scratch_folder: Option<PathBuf>,
    pub mcp_session_auth: Option<McpSessionAuth>,
}

/// A fork reuses the source connection but receives its own opening credentials.
pub struct ForkOpening {
    pub cut_message_id: Option<String>,
    pub parent: HarnessSessionId,
    pub setup: OpenSetup,
    pub mode: String,
}

pub enum ForkReply {
    Created(HarnessSessionId),
    Unsupported,
    /// Admission or delivery failed before the request reached the agent.
    NotAsked,
    /// The agent created a copy, but registration could not keep it.
    NotKept,
    /// A definite refusal, with no retained session.
    Refused,
    Lost,
}

/// Settings requested for the new session. A harness may need these before it can open.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RequestedProviderSettings {
    pub mode: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: FastRequest,
}

impl RequestedProviderSettings {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.mode.is_none()
            && self.model.is_none()
            && self.effort.is_none()
            && self.fast == FastRequest::Leave
    }
}

/// What a request asks of the agent's fast option.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum FastRequest {
    /// Leave the current value alone.
    #[default]
    Leave,
    /// The create default. Turn fast off when the agent offers the option.
    OffIfOffered,
    /// Explicit harness-defined text validated against what the harness advertises.
    Explicit(String),
}

/// Additional work roots for the native provider.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionWorkRoots {
    pub roots: Vec<PathBuf>,
    pub router_auto: bool,
}

pub enum OpenRequest {
    Create {
        owner: OwnerAddress,
        attempt: CreateAttempt,
        registration: CreateRegistration,
        setup: OpenSetup,
        requested: RequestedProviderSettings,
    },
    Restore {
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
        session: HarnessSessionId,
        via: RestoreVia,
        setup: OpenSetup,
        requested_mode: Option<String>,
        requested_model: Option<String>,
        requested_effort: Option<String>,
        /// The saved record proves a fresh session with no history or reset.
        recreate_if_empty: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreateRegistration {
    Standalone,
    AwaitCentral,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Held {
    Held,
    NotHeld(LifecycleRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationSetup {
    Created {
        attempt: CreateAttempt,
        generation: SessionGeneration,
    },
    Restored(RunAttempt<LoadAttempt>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayCompleteness {
    Complete,
    Incomplete { skipped_updates: NonZeroUsize },
}

pub enum RestoredOpening {
    /// The owner accepted all captured events before the harness sent this reply.
    Loaded {
        readback: RestoreLoadReadback,
        accepted_mode_fallback: Option<SettingValueId>,
        replay: ReplayCompleteness,
    },
    /// Resume provides readback without making a claim about replay.
    Resumed {
        readback: RestoreLoadReadback,
        accepted_mode_fallback: Option<SettingValueId>,
    },
}

/// A saved selection and whether restore may write it back on the wire.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoredSetting {
    Reapply {
        application: SettingApplication,
        value: SettingValueId,
    },
    /// Preserve the agent's process-wide setting and report a mismatch on restore.
    SharedAcrossSessions { value: SettingValueId },
}

/// The same projection used to decide restore preparation. The catalogue crosses as data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreLoadReadback<Catalogue = ProviderSettingsCatalogRecord> {
    pub catalogue: Arc<Catalogue>,
    pub router_auto_requested: bool,
    pub model: Option<RestoredSetting>,
    pub effort: Option<RestoredSetting>,
    pub mode: RestoredMode,
    /// Fast was read back on. This identifies the application that puts it back to off.
    pub fast_on: Option<SettingApplication>,
    /// A changed selection may make fast available and turn it on.
    pub fast_fallback_application: Option<SettingApplication>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoredMode {
    Observed,
    NotOffered {
        current: Option<SettingValueId>,
    },
    Reapply {
        application: SettingApplication,
        value: SettingValueId,
    },
}

pub enum OpeningFact {
    /// The caller validates the ID and checks duplicate ownership before adopting and
    /// configuring it. The opening remains held at its provisional create attempt.
    Created {
        attempt: CreateAttempt,
        session: HarnessSessionId,
    },
    CreateFailed {
        attempt: CreateAttempt,
        remote: CreationEffect,
        failure: OpeningFailure,
    },
    Restored {
        run: RunAttempt<LoadAttempt>,
        opening: RestoredOpening,
    },
    RestoreFailed {
        run: RunAttempt<LoadAttempt>,
        failure: OpeningFailure,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreationEffect {
    None,
    Applied,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpeningFailure {
    Lost {
        reported: Option<ProviderWireFailure>,
    },
    Refused(ProviderWireFailure),
    ProviderError(ProviderWireFailure),
    Disconnected,
    NoAnswer,
    OutcomeUnknown,
    ReplayNotKnown,
    /// A close displaced the opening. The close can still own the route.
    Closed,
    /// An uncoded diagnostic already sanitized by the harness adapter.
    Unavailable {
        diagnostic: String,
    },
}

impl OpeningFailure {
    #[must_use]
    pub const fn valid_moves(&self) -> &'static [LifecycleMove] {
        match self {
            Self::Lost { .. } => &[LifecycleMove::CreateFromSavedSetup],
            Self::Refused(_) => &[
                LifecycleMove::CorrectRequest,
                LifecycleMove::ReportUnavailable,
            ],
            Self::ProviderError(_) | Self::ReplayNotKnown => &[LifecycleMove::Reopen],
            Self::Disconnected => &[LifecycleMove::StopOwner],
            Self::Closed => &[LifecycleMove::WaitForClose],
            Self::NoAnswer | Self::OutcomeUnknown | Self::Unavailable { .. } => {
                &[LifecycleMove::KeepOutcomeUnknown]
            }
        }
    }
}
