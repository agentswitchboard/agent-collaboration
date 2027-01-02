//! Central's prompt-cache keep-warm policy (initiative/D99). Each harness has a
//! compiled default; a sparse override for the organization, one workspace, one
//! machine or one session replaces it, and the narrowest override that covers a
//! session wins. At the organization, workspace and machine a model-specific
//! override takes precedence over that scope's harness-wide one. The session's
//! own toggle then pauses an enabled policy, and never enables a disabled one.
//! Resolution is pure: the store only finds the candidates.
use crate::keep_warm_model::KeepWarmModelKey;
use central_engine_model::EngineTime;
use fleet_identity_protocol::{HarnessKind, OrganizationId};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

/// How often a warming prompt may be sent: at most once a day.
pub const KEEP_WARM_EVERY_MINUTES: std::ops::RangeInclusive<u16> = 1..=1_440;
/// Maximum prompts after one real turn.
pub const KEEP_WARM_MAX_PINGS: std::ops::RangeInclusive<u16> = 1..=1000;

/// Claude keeps its prompt cache warm by default: just inside its one-hour
/// cache lifetime, for three pings after the last real turn.
const CLAUDE_DEFAULT: KeepWarmCadence = KeepWarmCadence {
    every_minutes: 55,
    max_pings: 3,
    compat_hours: 3,
};

/// Antigravity warms twice at 23-minute intervals after a real turn.
const ANTIGRAVITY_DEFAULT: KeepWarmCadence = KeepWarmCadence {
    every_minutes: 23,
    max_pings: 2,
    compat_hours: 1,
};

/// One warming prompt every `every_minutes` to an idle session, for
/// `max_pings` after its last real turn. Both are inside their bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmCadence {
    every_minutes: u16,
    max_pings: u16,
    compat_hours: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmCadenceRefusal {
    EveryMinutesOutOfRange,
    MaxPingsOutOfRange,
}

impl KeepWarmCadence {
    pub fn new(every_minutes: u16, max_pings: u16) -> Result<Self, KeepWarmCadenceRefusal> {
        if !KEEP_WARM_EVERY_MINUTES.contains(&every_minutes) {
            return Err(KeepWarmCadenceRefusal::EveryMinutesOutOfRange);
        }
        if !KEEP_WARM_MAX_PINGS.contains(&max_pings) {
            return Err(KeepWarmCadenceRefusal::MaxPingsOutOfRange);
        }
        Ok(Self {
            every_minutes,
            max_pings,
            compat_hours: u16::try_from(
                (u32::from(every_minutes) * u32::from(max_pings) + 1)
                    .div_ceil(60)
                    .clamp(1, 168),
            )
            .map_err(|_| KeepWarmCadenceRefusal::MaxPingsOutOfRange)?,
        })
    }

    #[must_use]
    pub const fn compat_hours(self) -> u16 {
        self.compat_hours
    }

    pub fn with_compat_hours(mut self, hours: u16) -> Result<Self, KeepWarmCadenceRefusal> {
        if !(1..=168).contains(&hours) {
            return Err(KeepWarmCadenceRefusal::MaxPingsOutOfRange);
        }
        self.compat_hours = hours;
        Ok(self)
    }

    pub const fn every_minutes(self) -> u16 {
        self.every_minutes
    }

    #[must_use]
    pub const fn max_pings(self) -> u16 {
        self.max_pings
    }
}

/// Whether a session's prompt cache is kept warm, and how. An enabled policy
/// always has its cadence; a disabled one never does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmPolicy {
    Disabled,
    Enabled(KeepWarmCadence),
}

/// The policy Central compiles in for each harness. Cursor's cache depends on
/// the model it runs and Codex's on its provider, so both start disabled and
/// are turned on by an owner override.
#[must_use]
pub fn compiled_keep_warm_default(harness: &HarnessKind) -> KeepWarmPolicy {
    match harness {
        HarnessKind::Claude => KeepWarmPolicy::Enabled(CLAUDE_DEFAULT),
        HarnessKind::Antigravity => KeepWarmPolicy::Enabled(ANTIGRAVITY_DEFAULT),
        HarnessKind::Codex | HarnessKind::Cursor => KeepWarmPolicy::Disabled,
    }
}

/// How wide an override reaches, from broadest to narrowest. A narrower
/// scope orders after a broader one and takes precedence over it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum KeepWarmScopeKind {
    Organization,
    Workspace,
    Machine,
    Session,
}

impl KeepWarmScopeKind {
    pub const ALL: [Self; 4] = [
        Self::Organization,
        Self::Workspace,
        Self::Machine,
        Self::Session,
    ];
}

/// What one override applies to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmScope {
    Organization(OrganizationId),
    Workspace(WorkspaceId),
    Machine(MachineId),
    Session(CentralSessionId),
}

impl KeepWarmScope {
    #[must_use]
    pub fn kind(&self) -> KeepWarmScopeKind {
        match self {
            Self::Organization(_) => KeepWarmScopeKind::Organization,
            Self::Workspace(_) => KeepWarmScopeKind::Workspace,
            Self::Machine(_) => KeepWarmScopeKind::Machine,
            Self::Session(_) => KeepWarmScopeKind::Session,
        }
    }

    pub(crate) fn id_text(&self) -> &str {
        match self {
            Self::Organization(id) => id.as_str(),
            Self::Workspace(id) => id.as_str(),
            Self::Machine(id) => id.as_str(),
            Self::Session(id) => id.as_str(),
        }
    }
}

/// An override's own id: an RFC 4122 UUIDv7 minted when the override is first set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverrideId(String);

impl KeepWarmOverrideId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<uuid::Uuid> for KeepWarmOverrideId {
    type Error = KeepWarmIdRefusal;

    fn try_from(id: uuid::Uuid) -> Result<Self, Self::Error> {
        if id.get_version_num() == 7 && id.get_variant() == uuid::Variant::RFC4122 {
            Ok(Self(id.to_string()))
        } else {
            Err(KeepWarmIdRefusal)
        }
    }
}

impl std::str::FromStr for KeepWarmOverrideId {
    type Err = KeepWarmIdRefusal;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let id = uuid::Uuid::parse_str(text).map_err(|_| KeepWarmIdRefusal)?;
        if id.to_string() != text {
            return Err(KeepWarmIdRefusal);
        }
        id.try_into()
    }
}

/// The text is not a canonical UUIDv7.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmIdRefusal;

/// One stored override: a scope, harness and optionally one model, and the
/// policy that replaces the broader one there. A model-specific override
/// exists only at the organization, a workspace or a machine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverride {
    pub override_id: KeepWarmOverrideId,
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
    pub model: Option<KeepWarmModelKey>,
    pub policy: KeepWarmPolicy,
    pub created_at: EngineTime,
    pub updated_at: EngineTime,
}

/// The session a policy is resolved for, with everything it runs inside and
/// the model it runs, when the caller knows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmSubject {
    pub organization: OrganizationId,
    pub workspace: WorkspaceId,
    pub machine: MachineId,
    pub session: CentralSessionId,
    pub harness: HarnessKind,
    pub model: Option<KeepWarmModelKey>,
}

impl KeepWarmSubject {
    /// The subject's own scope of the given width.
    #[must_use]
    pub fn scope(&self, kind: KeepWarmScopeKind) -> KeepWarmScope {
        match kind {
            KeepWarmScopeKind::Organization => {
                KeepWarmScope::Organization(self.organization.clone())
            }
            KeepWarmScopeKind::Workspace => KeepWarmScope::Workspace(self.workspace.clone()),
            KeepWarmScopeKind::Machine => KeepWarmScope::Machine(self.machine.clone()),
            KeepWarmScopeKind::Session => KeepWarmScope::Session(self.session.clone()),
        }
    }

    /// The override applies to this subject: same harness, the subject's own
    /// entity at that scope, and either every model or the subject's model.
    fn covered_by(&self, candidate: &KeepWarmOverride) -> bool {
        candidate.harness == self.harness
            && candidate.scope == self.scope(candidate.scope.kind())
            && candidate
                .model
                .as_ref()
                .is_none_or(|model| self.model.as_ref() == Some(model))
    }
}

/// Where an effective policy came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmSource {
    CompiledDefault,
    Override {
        scope: KeepWarmScope,
        override_id: KeepWarmOverrideId,
        model: Option<KeepWarmModelKey>,
    },
    /// The session turned itself off. `inherited` is the cadence the owner's
    /// policy or the compiled default gives it, which turning on restores.
    SessionToggleOff {
        inherited: KeepWarmCadence,
    },
}

/// The policy that applies to one session, why, and the session's own toggle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveKeepWarm {
    pub policy: KeepWarmPolicy,
    pub source: KeepWarmSource,
    pub session_toggle_enabled: bool,
}

/// Two overrides claim the same scope, harness and model, which the store's
/// unique keys forbid: the candidates are corrupt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmConflict {
    pub scope: KeepWarmScopeKind,
    pub model_specific: bool,
}

/// The policy the owner's overrides or the compiled default give the subject,
/// then capped by the session's own toggle: a session turned off is disabled
/// whatever it inherits, and a session turned on gets exactly what it inherits.
pub fn resolve_keep_warm(
    subject: &KeepWarmSubject,
    candidates: &[KeepWarmOverride],
    session_toggle_enabled: bool,
) -> Result<EffectiveKeepWarm, KeepWarmConflict> {
    let (inherited, source) = resolve_inherited(
        subject,
        candidates,
        compiled_keep_warm_default(&subject.harness),
    )?;
    Ok(match (inherited, session_toggle_enabled) {
        (KeepWarmPolicy::Enabled(cadence), false) => EffectiveKeepWarm {
            policy: KeepWarmPolicy::Disabled,
            source: KeepWarmSource::SessionToggleOff { inherited: cadence },
            session_toggle_enabled,
        },
        (KeepWarmPolicy::Enabled(_) | KeepWarmPolicy::Disabled, _) => EffectiveKeepWarm {
            policy: inherited,
            source,
            session_toggle_enabled,
        },
    })
}

/// The narrowest override covering the subject, or its harness's compiled
/// default. Candidates for another harness, entity or model are ignored.
fn resolve_inherited(
    subject: &KeepWarmSubject,
    candidates: &[KeepWarmOverride],
    default: KeepWarmPolicy,
) -> Result<(KeepWarmPolicy, KeepWarmSource), KeepWarmConflict> {
    let mut covering: [Option<&KeepWarmOverride>; PRECEDENCE_SLOTS] = [None; PRECEDENCE_SLOTS];
    for candidate in candidates
        .iter()
        .filter(|candidate| subject.covered_by(candidate))
    {
        // `precedence` ranks every scope width below PRECEDENCE_SLOTS.
        if let Some(slot) = covering.get_mut(precedence(candidate))
            && slot.replace(candidate).is_some()
        {
            return Err(KeepWarmConflict {
                scope: candidate.scope.kind(),
                model_specific: candidate.model.is_some(),
            });
        }
    }
    Ok(match covering.into_iter().flatten().next() {
        Some(chosen) => (
            chosen.policy,
            KeepWarmSource::Override {
                scope: chosen.scope.clone(),
                override_id: chosen.override_id.clone(),
                model: chosen.model.clone(),
            },
        ),
        None => (default, KeepWarmSource::CompiledDefault),
    })
}

/// One slot per scope width, model-specific and harness-wide.
const PRECEDENCE_SLOTS: usize = 8;

/// Where an override ranks, narrowest first: session, then machine (model),
/// machine, workspace (model), workspace, organization (model), organization.
fn precedence(candidate: &KeepWarmOverride) -> usize {
    let width = match candidate.scope.kind() {
        KeepWarmScopeKind::Session => 0,
        KeepWarmScopeKind::Machine => 1,
        KeepWarmScopeKind::Workspace => 2,
        KeepWarmScopeKind::Organization => 3,
    };
    width * 2 + usize::from(candidate.model.is_none())
}

/// One session's own keep-warm switch as stored. A session with no row is on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmSessionToggle {
    pub session: CentralSessionId,
    pub enabled: bool,
    pub created_at: EngineTime,
    pub updated_at: EngineTime,
}

#[cfg(test)]
#[path = "keep_warm_test.rs"]
mod tests;
