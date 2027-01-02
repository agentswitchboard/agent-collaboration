//! Registration outcomes and state shared by Mac call and recovery owners.

use collaboration_protocol::SessionRef;
use fleet_identity_protocol::RegisterSessionRefusal;
use std::{
    collections::BTreeSet,
    sync::{Arc, PoisonError, RwLock},
};
use switchboard_message_system::RegisteredWorkLink;
use switchboard_session_store::ReadScopeNotifier;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::CentralSessionId;

#[derive(Clone, Debug)]
pub enum RegistrationFailure {
    LinkChanged,
    WorkspaceRequired,
    Selection(crate::WorkspaceSelectionError),
    Authority,
    UnsupportedProgram,
    AlreadyRegistered,
    AddressEnded,
    Refused(RegisterSessionRefusal),
    Store,
    KeyUnavailable,
    PossiblySent,
}

impl RegistrationFailure {
    pub fn diagnostic(&self) -> String {
        match self {
            Self::Selection(reason) => reason.to_string(),
            _ => self.clone().message().to_owned(),
        }
    }
    pub fn failure_kind(&self) -> collaboration_protocol::ConversationOperationFailureKind {
        use crate::WorkspaceSelectionError as Selection;
        use collaboration_protocol::ConversationOperationFailureKind as Kind;
        match self {
            Self::Refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {}) => {
                Kind::CrossWorkspaceDelegateDenied
            }
            Self::Refused(RegisterSessionRefusal::MachineOwnerNotMember {}) => {
                Kind::MachineOwnerNotMember
            }
            Self::Refused(RegisterSessionRefusal::CreatorNotAllowed {}) => Kind::CreatorNotAllowed,
            Self::Selection(Selection::Ambiguous { .. }) => Kind::Ambiguous,
            Self::Selection(Selection::DefaultNotAllowed { .. }) => Kind::DefaultNotAllowed,
            Self::Selection(Selection::NoAllowedWorkspace) => Kind::NoAllowedWorkspace,
            Self::Selection(Selection::LegacySettingsSection) => Kind::LegacySettingsSection,
            Self::Authority => Kind::AuthenticationRequired,
            _ => Kind::Unavailable,
        }
    }
    pub fn message(self) -> &'static str {
        use RegisterSessionRefusal as Refusal;
        match self {
            Self::LinkChanged => "Central's enrolled link changed during this start",
            Self::WorkspaceRequired | Self::Refused(Refusal::WorkspaceRequired {}) => {
                "select a workspace before starting the session"
            }
            Self::Selection(_) => "workspace selection failed",
            Self::Authority
            | Self::Refused(Refusal::CreatorNotAllowed {} | Refusal::ParentNotValid {}) => {
                "Central did not accept the session creator or delegate parent"
            }
            Self::UnsupportedProgram => "this provider has no Central registration program",
            Self::AlreadyRegistered => "Central already has a session for this provider ID",
            Self::AddressEnded => "Central has already ended this session address",
            Self::Refused(Refusal::WorkspaceNotFound {}) => {
                "Central could not find the selected workspace"
            }
            Self::Refused(Refusal::WorkspaceNotActive {}) => "the selected workspace is inactive",
            Self::Refused(Refusal::WorkspaceNotAllowed {}) => {
                "this Mac has no current allowance for the selected workspace"
            }
            Self::Refused(Refusal::CrossWorkspaceDelegateDenied {}) => {
                fleet_identity_protocol::CROSS_WORKSPACE_DELEGATE_MESSAGE
            }
            Self::Refused(Refusal::MachineOwnerNotMember {}) => {
                "MachineOwnerNotMember: the enrolled owner needs active membership with machine use"
            }
            Self::Refused(Refusal::AdmissionApprovalNotUsable {}) => {
                "the session admission approval is not approved, already used, expired, or for another chat"
            }
            Self::Store => "the Mac could not save the session registration",
            Self::KeyUnavailable => "the session key in the Keychain is temporarily unavailable",
            Self::PossiblySent => {
                "Central may have received the session registration; the session is unavailable"
            }
        }
    }
}

pub(super) enum OpenBindingFailure {
    Transient(RegistrationFailure),
    Permanent(RegistrationFailure),
}

impl OpenBindingFailure {
    pub(super) fn into_registration_failure(self) -> RegistrationFailure {
        match self {
            Self::Transient(failure) | Self::Permanent(failure) => failure,
        }
    }
}

pub(super) enum RegistrationAttempt<'run> {
    Initial(
        &'run CancellationToken,
        &'run collaboration_protocol::ProviderWorkingDirectory,
    ),
    CrashRecovery,
}

pub(super) enum RegisterFailure {
    Refused(RegistrationFailure),
    KeyUnavailableBeforeSend,
    VerifySaved(ProviderSessionBinding),
    EndPending(RegistrationEndDuty),
}

pub(super) enum RegistrationEndDuty {
    UncommittedBinding(CentralSessionId),
    PossiblyWritten {
        originating_link: RegisteredWorkLink,
        agent_session_id: workspace_ids::SessionId,
    },
}

impl From<RegistrationFailure> for RegisterFailure {
    fn from(failure: RegistrationFailure) -> Self {
        Self::Refused(failure)
    }
}

pub(super) enum SaveDisposition {
    Committed,
    Launched,
    Other,
}

pub(super) fn save_disposition(
    state: Option<ProviderRegistrationState>,
    attachment: &ProviderRegistrationAttachment,
    expected: &ProviderSessionBinding,
) -> SaveDisposition {
    match state {
        Some(ProviderRegistrationState::Registered {
            attachment: saved,
            binding,
        }) if &saved == attachment && &binding == expected => SaveDisposition::Committed,
        Some(ProviderRegistrationState::Launched {
            attachment: saved, ..
        }) if &saved == attachment => SaveDisposition::Launched,
        _ => SaveDisposition::Other,
    }
}

/// The persisted binding remains private until Host startup opens it with MustExist.
#[derive(Clone, Default)]
pub(super) struct StartupReadCustody(Arc<RwLock<CustodyInner>>);

#[derive(Default)]
struct CustodyInner {
    scope: ReadScope,
    notifier: Option<ReadScopeNotifier>,
}

enum ReadScope {
    Pending { live_launches: BTreeSet<SessionRef> },
    Loaded { waiting: BTreeSet<SessionRef> },
}

impl Default for ReadScope {
    fn default() -> Self {
        Self::Pending {
            live_launches: BTreeSet::new(),
        }
    }
}

impl StartupReadCustody {
    pub(super) fn attach_notifier(&self, notifier: ReadScopeNotifier) {
        let mut inner = self.0.write().unwrap_or_else(PoisonError::into_inner);
        inner.notifier = Some(notifier.clone());
        let loaded = matches!(inner.scope, ReadScope::Loaded { .. });
        drop(inner);
        if loaded {
            notifier.notify();
        }
    }

    pub(super) fn note_live_launch(&self, target: &SessionRef) {
        if let ReadScope::Pending { live_launches } =
            &mut self.0.write().unwrap_or_else(PoisonError::into_inner).scope
        {
            live_launches.insert(target.clone());
        }
    }

    pub(super) fn install(&self, rows: &mut Vec<(SessionRef, ProviderRegistrationState)>) {
        let mut inner = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if let ReadScope::Pending { live_launches } = &inner.scope {
            rows.retain(|(target, state)| {
                !matches!(state, ProviderRegistrationState::Launched { .. })
                    || !live_launches.contains(target)
            });
        }
        let waiting = rows
            .iter()
            .filter(|(_, row)| matches!(row, ProviderRegistrationState::Registered { .. }))
            .map(|(target, _)| target.clone())
            .collect();
        inner.scope = ReadScope::Loaded { waiting };
        let notifier = inner.notifier.clone();
        drop(inner);
        if let Some(notifier) = notifier {
            notifier.notify();
        }
    }

    pub(super) fn allows(&self, target: &SessionRef) -> bool {
        matches!(&self.0.read().unwrap_or_else(PoisonError::into_inner).scope,
            ReadScope::Loaded { waiting } if !waiting.contains(target))
    }

    pub(super) fn is_session_waiting(&self, session_id: &str) -> bool {
        match &self.0.read().unwrap_or_else(PoisonError::into_inner).scope {
            ReadScope::Pending { .. } => true,
            ReadScope::Loaded { waiting } => waiting
                .iter()
                .any(|target| String::from(target.session_id.clone()) == session_id),
        }
    }

    pub(super) fn checked(&self, target: &SessionRef) {
        let mut inner = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if let ReadScope::Loaded { waiting } = &mut inner.scope
            && waiting.remove(target)
            && let Some(notifier) = inner.notifier.clone()
        {
            drop(inner);
            notifier.notify();
        }
    }
}

pub(super) enum StartupSnapshotState {
    Pending,
    Loaded(Vec<StartupRegistration>),
}

pub(super) struct StartupRegistration {
    pub(super) target: SessionRef,
    pub(super) attachment: ProviderRegistrationAttachment,
    pub(super) duty: StartupDuty,
}

#[derive(Clone)]
pub(super) enum StartupDuty {
    Register(ProviderRegistrationLaunch),
    Validate(ProviderSessionBinding),
    VerifySaved(ProviderSessionBinding),
    EndBinding(CentralSessionId),
    CleanUncertain(RegisteredWorkLink),
}

impl StartupRegistration {
    pub(super) fn from_row(
        (target, state): (SessionRef, ProviderRegistrationState),
    ) -> Option<Self> {
        let (attachment, duty) = match state {
            ProviderRegistrationState::Launched { attachment, launch } => {
                (attachment, StartupDuty::Register(launch))
            }
            ProviderRegistrationState::Registered {
                attachment,
                binding,
            } => (attachment, StartupDuty::Validate(binding)),
            _ => return None,
        };
        Some(Self {
            target,
            attachment,
            duty,
        })
    }
}

#[cfg(test)]
#[path = "registration_state_test.rs"]
mod tests;
