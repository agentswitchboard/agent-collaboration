//! Translation between the keep-warm wire and `fleet_wakes`' domain types.
//! Wire model text is already normalized (the wire refuses anything else), so
//! it always converts to a domain key; Central still refuses it if not.
use central_link_protocol::keep_warm_rpc::{
    EffectiveKeepWarmView, KeepWarmModelWire, KeepWarmOverrideView, KeepWarmPolicyWire,
    KeepWarmScopeWire, KeepWarmSourceWire, KeepWarmSubjectView,
};
use fleet_wakes::{
    EffectiveKeepWarm, KeepWarmCadence, KeepWarmCadenceRefusal, KeepWarmModelKey, KeepWarmOverride,
    KeepWarmPolicy, KeepWarmScope, KeepWarmSource, KeepWarmSubject,
};

/// The domain key for a wire model, or `None` when the text breaks the rule
/// Central stores by.
pub(crate) fn domain_model(
    model: Option<KeepWarmModelWire>,
) -> Result<Option<KeepWarmModelKey>, KeepWarmModelWire> {
    model
        .map(|model| model.as_str().parse().map_err(|_| model))
        .transpose()
}

fn wire_model(model: Option<KeepWarmModelKey>) -> Option<KeepWarmModelWire> {
    // A stored key is normalized under the same rule, so it is always valid wire.
    model.and_then(|key| key.as_str().parse().ok())
}

pub(crate) fn domain_scope(scope: KeepWarmScopeWire) -> KeepWarmScope {
    match scope {
        KeepWarmScopeWire::Org { id } => KeepWarmScope::Organization(id),
        KeepWarmScopeWire::Workspace { id } => KeepWarmScope::Workspace(id),
        KeepWarmScopeWire::Machine { id } => KeepWarmScope::Machine(id),
        KeepWarmScopeWire::Session { id } => KeepWarmScope::Session(id),
    }
}

pub(crate) fn wire_scope(scope: KeepWarmScope) -> KeepWarmScopeWire {
    match scope {
        KeepWarmScope::Organization(id) => KeepWarmScopeWire::Org { id },
        KeepWarmScope::Workspace(id) => KeepWarmScopeWire::Workspace { id },
        KeepWarmScope::Machine(id) => KeepWarmScopeWire::Machine { id },
        KeepWarmScope::Session(id) => KeepWarmScopeWire::Session { id },
    }
}

pub(crate) fn domain_policy(
    policy: KeepWarmPolicyWire,
) -> Result<KeepWarmPolicy, KeepWarmCadenceRefusal> {
    match policy {
        KeepWarmPolicyWire::LegacyEnabled {
            every_minutes,
            for_hours,
        } => {
            if every_minutes == 0 {
                return Err(KeepWarmCadenceRefusal::EveryMinutesOutOfRange);
            }
            if !(1..=168).contains(&for_hours) {
                return Err(KeepWarmCadenceRefusal::MaxPingsOutOfRange);
            }
            let count = ((for_hours * 60 - 1) / every_minutes).clamp(1, 1000);
            KeepWarmCadence::new(every_minutes, count)?
                .with_compat_hours(for_hours)
                .map(KeepWarmPolicy::Enabled)
        }
        KeepWarmPolicyWire::Disabled {} => Ok(KeepWarmPolicy::Disabled),
        KeepWarmPolicyWire::Enabled {
            every_minutes,
            max_pings,
        } => KeepWarmCadence::new(every_minutes, max_pings).map(KeepWarmPolicy::Enabled),
    }
}

fn wire_policy(policy: KeepWarmPolicy) -> KeepWarmPolicyWire {
    match policy {
        KeepWarmPolicy::Disabled => KeepWarmPolicyWire::Disabled {},
        KeepWarmPolicy::Enabled(cadence) => KeepWarmPolicyWire::Enabled {
            every_minutes: cadence.every_minutes(),
            max_pings: cadence.max_pings(),
        },
    }
}

pub(crate) fn wire_override(row: KeepWarmOverride) -> KeepWarmOverrideView {
    KeepWarmOverrideView {
        override_id: row.override_id.as_str().to_owned(),
        scope: wire_scope(row.scope),
        harness: row.harness,
        model: wire_model(row.model),
        policy: wire_policy(row.policy),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub(crate) fn wire_effective(
    subject: &KeepWarmSubject,
    effective: EffectiveKeepWarm,
) -> EffectiveKeepWarmView {
    let source = match effective.source {
        KeepWarmSource::CompiledDefault => KeepWarmSourceWire::CompiledDefault {},
        KeepWarmSource::Override {
            scope,
            override_id,
            model,
        } => KeepWarmSourceWire::Override {
            scope: wire_scope(scope),
            override_id: override_id.as_str().to_owned(),
            model: wire_model(model),
        },
        KeepWarmSource::SessionToggleOff { inherited } => KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes: inherited.every_minutes(),
            inherited_max_pings: inherited.max_pings(),
        },
    };
    EffectiveKeepWarmView {
        subject: KeepWarmSubjectView {
            organization_id: subject.organization.clone(),
            workspace_id: subject.workspace.clone(),
            machine_id: subject.machine.clone(),
            session_id: subject.session.clone(),
            harness: subject.harness.clone(),
            model: wire_model(subject.model.clone()),
        },
        policy: wire_policy(effective.policy),
        source,
        session_toggle_enabled: effective.session_toggle_enabled,
    }
}
