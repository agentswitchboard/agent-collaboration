//! Central's prompt-cache keep-warm policy (initiative/D99). Each harness has a
//! compiled default; a sparse override for the organization, one workspace, one
//! machine or one session replaces it, and the narrowest override that covers a
//! session wins. Resolution is pure: the store only finds the candidates.
use central_engine_model::EngineTime;
use fleet_identity_protocol::{HarnessKind, OrganizationId};
use workspace_ids::{CentralSessionId, MachineId, WorkspaceId};

/// How often a warming prompt may be sent: at most once a day.
pub const KEEP_WARM_EVERY_MINUTES: std::ops::RangeInclusive<u16> = 1..=1_440;
/// How long after the last real turn warming may continue: at most a week.
pub const KEEP_WARM_FOR_HOURS: std::ops::RangeInclusive<u16> = 1..=168;

/// Claude keeps its prompt cache warm by default, as the Mac Host does today.
const CLAUDE_DEFAULT: KeepWarmCadence = KeepWarmCadence {
    every_minutes: 55,
    for_hours: 8,
};

/// One warming prompt every `every_minutes` to an idle session, for
/// `for_hours` after its last real turn. Both are inside their bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmCadence {
    every_minutes: u16,
    for_hours: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmCadenceRefusal {
    EveryMinutesOutOfRange,
    ForHoursOutOfRange,
}

impl KeepWarmCadence {
    pub fn new(every_minutes: u16, for_hours: u16) -> Result<Self, KeepWarmCadenceRefusal> {
        if !KEEP_WARM_EVERY_MINUTES.contains(&every_minutes) {
            return Err(KeepWarmCadenceRefusal::EveryMinutesOutOfRange);
        }
        if !KEEP_WARM_FOR_HOURS.contains(&for_hours) {
            return Err(KeepWarmCadenceRefusal::ForHoursOutOfRange);
        }
        Ok(Self {
            every_minutes,
            for_hours,
        })
    }

    #[must_use]
    pub const fn every_minutes(self) -> u16 {
        self.every_minutes
    }

    #[must_use]
    pub const fn for_hours(self) -> u16 {
        self.for_hours
    }
}

/// Whether a session's prompt cache is kept warm, and how. An enabled policy
/// always has its cadence; a disabled one never does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepWarmPolicy {
    Disabled,
    Enabled(KeepWarmCadence),
}

/// The policy Central compiles in for each harness.
#[must_use]
pub fn compiled_keep_warm_default(harness: &HarnessKind) -> KeepWarmPolicy {
    match harness {
        HarnessKind::Claude => KeepWarmPolicy::Enabled(CLAUDE_DEFAULT),
        HarnessKind::Codex | HarnessKind::Cursor | HarnessKind::Antigravity => {
            KeepWarmPolicy::Disabled
        }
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

/// One stored override: a scope and harness, and the policy that replaces
/// the broader one there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmOverride {
    pub override_id: KeepWarmOverrideId,
    pub scope: KeepWarmScope,
    pub harness: HarnessKind,
    pub policy: KeepWarmPolicy,
    pub created_at: EngineTime,
    pub updated_at: EngineTime,
}

/// The session a policy is resolved for, with everything it runs inside.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeepWarmSubject {
    pub organization: OrganizationId,
    pub workspace: WorkspaceId,
    pub machine: MachineId,
    pub session: CentralSessionId,
    pub harness: HarnessKind,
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

    fn covered_by(&self, candidate: &KeepWarmOverride) -> bool {
        candidate.harness == self.harness && candidate.scope == self.scope(candidate.scope.kind())
    }
}

/// Where an effective policy came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmSource {
    CompiledDefault,
    Override {
        scope: KeepWarmScope,
        override_id: KeepWarmOverrideId,
    },
}

/// The policy that applies to one session, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveKeepWarm {
    pub policy: KeepWarmPolicy,
    pub source: KeepWarmSource,
}

/// Two overrides claim the same scope and harness, which the store's unique
/// key forbids: the candidates are corrupt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeepWarmConflict(pub KeepWarmScopeKind);

/// The narrowest override covering the subject, or its harness's compiled
/// default. Candidates for another harness or another entity are ignored.
pub fn resolve_keep_warm(
    subject: &KeepWarmSubject,
    candidates: &[KeepWarmOverride],
) -> Result<EffectiveKeepWarm, KeepWarmConflict> {
    let mut covering = CoveringOverrides::default();
    for candidate in candidates
        .iter()
        .filter(|candidate| subject.covered_by(candidate))
    {
        let kind = candidate.scope.kind();
        if covering.slot(kind).replace(candidate).is_some() {
            return Err(KeepWarmConflict(kind));
        }
    }
    Ok(match covering.narrowest() {
        Some(chosen) => EffectiveKeepWarm {
            policy: chosen.policy,
            source: KeepWarmSource::Override {
                scope: chosen.scope.clone(),
                override_id: chosen.override_id.clone(),
            },
        },
        None => EffectiveKeepWarm {
            policy: compiled_keep_warm_default(&subject.harness),
            source: KeepWarmSource::CompiledDefault,
        },
    })
}

/// The one override covering a subject at each scope width, if any.
#[derive(Default)]
struct CoveringOverrides<'a> {
    organization: Option<&'a KeepWarmOverride>,
    workspace: Option<&'a KeepWarmOverride>,
    machine: Option<&'a KeepWarmOverride>,
    session: Option<&'a KeepWarmOverride>,
}

impl<'a> CoveringOverrides<'a> {
    fn slot(&mut self, kind: KeepWarmScopeKind) -> &mut Option<&'a KeepWarmOverride> {
        match kind {
            KeepWarmScopeKind::Organization => &mut self.organization,
            KeepWarmScopeKind::Workspace => &mut self.workspace,
            KeepWarmScopeKind::Machine => &mut self.machine,
            KeepWarmScopeKind::Session => &mut self.session,
        }
    }

    fn narrowest(self) -> Option<&'a KeepWarmOverride> {
        self.session
            .or(self.machine)
            .or(self.workspace)
            .or(self.organization)
    }
}

#[cfg(test)]
#[path = "keep_warm_test.rs"]
mod tests;
