use crate::Failure;
use central_link_protocol::{
    harness_accounts_mac_rpc::HarnessMachineTarget,
    person_link_rpc::{
        AccountHealthStateWire, CreditUsagePolicyWire, CreditsSummaryWire,
        ExhaustionEpisodeStateWire, ExtensionDiscoveryStatusWire, ExtensionProjectionStateWire,
        HarnessAccountKindWire, HarnessAuthMethodWire, MachineHandoffPublicKeyWire,
        MachineHarnessSnapshotWire, MachineProfileStatusWire, OnboardingMethodWire,
        PoolExhaustionSummaryWire, PrincipalHealthStateWire, ProfileAdminStatusWire,
        ProfileExtensionDiscoveryWire, ProfileIneligibilityReasonWire, ProfileLoadSnapshotWire,
        ProfileRuntimeStateWire, ProfileStatusReasonWire, QuotaRunRateConfidenceWire,
        QuotaWindowKindWire, WindowExhaustionSummaryWire,
    },
};
use fleet_identity_protocol::UnixMillis;
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountHealthStateTag, AccountPoolStatusSnapshot, AccountProfileId,
    CreditUsagePolicy, CreditsSummary, ExhaustionEpisodeStateTag, ExtensionDiscoveryStatus,
    HarnessAuthMethod, OnboardingMethod, ProfileAdminStatus, ProfileExtensionDiscovery,
    ProfileIneligibilityReason, ProfilePoolStatusEntry, ProfilePrincipalStateTag,
    ProfileRuntimeStateTag, ProjectionState, QuotaRunRateConfidence, QuotaWindowKind,
};

macro_rules! map_tags{
    ($fn:ident,$src:ident,$dest:ident,$($tag:ident),+)=>{pub(crate) fn $fn(value:$src)->$dest{
        match value{$($src::$tag=>$dest::$tag),+}
    }};
}
map_tags!(
    method,
    OnboardingMethodWire,
    OnboardingMethod,
    DeviceCode,
    BrowserCodePaste,
    SetupToken,
    NativeApiKey
);
map_tags!(
    admin,
    ProfileAdminStatus,
    ProfileAdminStatusWire,
    Enabled,
    Disabled,
    Draining,
    Retired
);
map_tags!(
    auth,
    HarnessAuthMethod,
    HarnessAuthMethodWire,
    OAuth,
    SetupToken,
    ApiKey
);
map_tags!(
    health,
    AccountHealthStateTag,
    AccountHealthStateWire,
    Unknown,
    Healthy,
    Degraded,
    Blocked
);
map_tags!(
    principal,
    ProfilePrincipalStateTag,
    PrincipalHealthStateWire,
    Authenticated,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    Unavailable
);
map_tags!(
    runtime,
    ProfileRuntimeStateTag,
    ProfileRuntimeStateWire,
    Stopped,
    Starting,
    Ready,
    Unhealthy,
    Stopping
);
map_tags!(
    policy,
    CreditUsagePolicy,
    CreditUsagePolicyWire,
    Allow,
    Disallow
);
map_tags!(
    confidence,
    QuotaRunRateConfidence,
    QuotaRunRateConfidenceWire,
    Unknown,
    Insufficient,
    Low,
    Normal,
    Stale
);
map_tags!(
    window,
    QuotaWindowKind,
    QuotaWindowKindWire,
    Short,
    Weekly,
    Rolling
);
map_tags!(
    episode,
    ExhaustionEpisodeStateTag,
    ExhaustionEpisodeStateWire,
    Available,
    Opening,
    RetryOpening,
    Exhausted,
    Closing
);
map_tags!(
    discovery_status,
    ExtensionDiscoveryStatus,
    ExtensionDiscoveryStatusWire,
    Unchecked,
    Matched,
    Partial,
    Failed
);
map_tags!(
    reason,
    ProfileIneligibilityReason,
    ProfileIneligibilityReasonWire,
    Disabled,
    Draining,
    Retired,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    AuthUnavailable,
    QuotaUnavailable,
    OrdinaryUsageDisallowed,
    SpendControlReached,
    RateLimitReached,
    BucketExhausted,
    CooldownActive,
    OwnerMismatch,
    BelowWeeklyQuotaFloor,
    CreditsBlockedByPolicy,
    HarnessMismatch,
    RuntimeUnhealthy
);

use AccountHarnessKind as H;
use HarnessAccountKindWire as W;
pub(crate) const ALL: [H; 5] = [H::Codex, H::Claude, H::Antigravity, H::GrokBuild, H::Cursor];
pub(crate) fn harness(value: W) -> H {
    match value {
        W::Codex => H::Codex,
        W::Claude => H::Claude,
        W::Grok => H::GrokBuild,
        W::Cursor => H::Cursor,
        W::Antigravity => H::Antigravity,
    }
}
pub(crate) fn wire(value: H) -> W {
    match value {
        H::Codex => W::Codex,
        H::Claude => W::Claude,
        H::GrokBuild => W::Grok,
        H::Cursor => W::Cursor,
        H::Antigravity => W::Antigravity,
    }
}
pub(crate) fn text<T: TryFrom<String>>(value: impl Into<String>) -> Result<T, Failure> {
    T::try_from(value.into()).map_err(|_| Failure::Sync)
}
pub(crate) fn time(value: i64) -> Result<UnixMillis, Failure> {
    UnixMillis::try_from(value).map_err(|_| Failure::Sync)
}
fn optional(value: Option<i64>) -> Result<Option<UnixMillis>, Failure> {
    value.map(time).transpose()
}

pub(crate) fn discovery(
    d: ProfileExtensionDiscovery,
) -> Result<ProfileExtensionDiscoveryWire, Failure> {
    use ExtensionProjectionStateWire as State;
    Ok(ProfileExtensionDiscoveryWire {
        discovery_status: discovery_status(d.discovery_status()),
        missing_skill_names: d.missing_skill_names().map(str::to_owned).collect(),
        workspace_id: d.workspace_id,
        bundle_revision: d.bundle_revision.try_into().map_err(|_| Failure::Sync)?,
        written_state: match d.written_state {
            ProjectionState::Projected => State::Projected,
            ProjectionState::Failed => State::Failed,
            ProjectionState::Unprojected => State::Unprojected,
            ProjectionState::DriftDetected => State::Drifted,
            ProjectionState::Syncing => State::Syncing,
        },
        expected_skill_names: d.expected_skill_names.into_iter().collect(),
        discovered_skill_names: d.discovered_skill_names.into_iter().collect(),
        observed_at_ms: optional(d.observed_at_ms)?,
        error_code: d.error_code,
    })
}
fn profile(
    p: ProfilePoolStatusEntry,
    extension_discoveries: Vec<ProfileExtensionDiscoveryWire>,
) -> Result<MachineProfileStatusWire, Failure> {
    let credits_summary = match p.credits_summary {
        CreditsSummary::None => CreditsSummaryWire::None {},
        CreditsSummary::Limited { balance } => CreditsSummaryWire::Limited {
            balance: text(balance.as_str())?,
        },
        CreditsSummary::Unlimited => CreditsSummaryWire::Unlimited {},
        CreditsSummary::AvailableUnknownBalance => CreditsSummaryWire::AvailableUnknownBalance {},
    };
    let windows = p
        .windows
        .into_iter()
        .map(|w| {
            Ok(WindowExhaustionSummaryWire {
                kind: window(w.kind),
                window_minutes: w.window_minutes,
                remaining_bps: w.remaining_bps,
                remaining_percent: w.remaining_percent,
                resets_at_ms: optional(w.resets_at_ms)?,
                time_until_reset_ms: optional(w.time_until_reset_ms)?,
            })
        })
        .collect::<Result<_, Failure>>()?;
    Ok(MachineProfileStatusWire {
        profile_id: text(p.profile_id)?,
        principal_slot_id: p.principal_slot_id.map(text).transpose()?,
        label: text(p.label.as_str())?,
        harness: wire(p.harness),
        owner_person_id: p.owner_person_id,
        auth_method: auth(p.auth_method),
        extension_discoveries,
        admin_status: admin(p.admin_status),
        health_state: health(p.health_state_tag),
        principal_state: principal(p.principal_state_tag),
        runtime_state: runtime(p.runtime_state_tag),
        credit_policy: policy(p.credit_policy),
        credits_summary,
        credits_blocked_by_policy: p.credits_blocked_by_policy,
        weekly_quota_floor_bps: p.weekly_quota_floor_bps.map(|v| v.as_bps()),
        windows,
        ineligibility_reason: p.ineligibility_reason.map(reason),
        load: ProfileLoadSnapshotWire {
            active_sessions: p.load.active_sessions,
            in_flight_reservations: p.load.in_flight_reservations,
            five_min_load_units: p.load.five_min_load_units,
            run_rate_bps_per_hour: p.load.run_rate_bps_per_hour,
            confidence: confidence(p.load.confidence),
        },
    })
}
pub(crate) fn snapshot(
    target: &HarnessMachineTarget,
    status: AccountPoolStatusSnapshot,
    key: Option<MachineHandoffPublicKeyWire>,
    mut discoveries: BTreeMap<AccountProfileId, Vec<ProfileExtensionDiscoveryWire>>,
) -> Result<MachineHarnessSnapshotWire, Failure> {
    let p = status.pool;
    let profiles = status
        .profiles
        .into_iter()
        .map(|entry| {
            let rows = discoveries.remove(&entry.profile_id).unwrap_or_default();
            profile(entry, rows)
        })
        .collect::<Result<_, _>>()?;
    Ok(MachineHarnessSnapshotWire {
        machine_id: target.machine_id.clone(),
        router_run_id: target.router_run_id.clone(),
        enrollment_id: target.enrollment_id.clone(),
        harness: wire(status.scope.harness),
        snapshot_revision: text(status.snapshot_revision.to_string())?,
        observed_at_ms: time(status.observed_at_ms)?,
        handoff_key: key,
        profiles,
        exhaustion: PoolExhaustionSummaryWire {
            exhaustion_episode_state_tag: episode(p.exhaustion_episode_state_tag),
            earliest_reset_at_ms: optional(p.earliest_reset_at_ms)?,
            time_until_earliest_reset_ms: optional(p.time_until_earliest_reset_ms)?,
            usable_count: p.usable_count,
            blocked_count: p.blocked_count,
            blocked_with_credits_count: p.blocked_with_credits_count,
            reasons: p
                .reasons
                .into_iter()
                .map(|r| {
                    Ok(ProfileStatusReasonWire {
                        profile_id: text(r.profile_id)?,
                        reason: reason(r.reason),
                    })
                })
                .collect::<Result<_, Failure>>()?,
        },
    })
}

fn reset_changed(accepted: Option<UnixMillis>, observed: Option<UnixMillis>) -> bool {
    match (accepted, observed) {
        (Some(before), Some(after)) => before.0.abs_diff(after.0) >= 60_000,
        (None, None) => false,
        _ => true,
    }
}

/// Equalize only the fields that are sampled or deferred. New wire fields
/// participate in state comparison unless deliberately excluded here.
pub(crate) fn state_changed(
    old: &MachineHarnessSnapshotWire,
    new: &MachineHarnessSnapshotWire,
) -> bool {
    if reset_changed(
        old.exhaustion.earliest_reset_at_ms,
        new.exhaustion.earliest_reset_at_ms,
    ) {
        return true;
    }
    let mut state = new.clone();
    state.snapshot_revision.clone_from(&old.snapshot_revision);
    state.observed_at_ms = old.observed_at_ms;
    state.exhaustion.earliest_reset_at_ms = old.exhaustion.earliest_reset_at_ms;
    state.exhaustion.time_until_earliest_reset_ms = old.exhaustion.time_until_earliest_reset_ms;
    for (current, previous) in state.profiles.iter_mut().zip(&old.profiles) {
        current.load.clone_from(&previous.load);
        if let (
            CreditsSummaryWire::Limited { balance },
            CreditsSummaryWire::Limited { balance: prior },
        ) = (&mut current.credits_summary, &previous.credits_summary)
        {
            balance.clone_from(prior);
        }
        for (window, prior) in current.windows.iter_mut().zip(&previous.windows) {
            window.remaining_bps = prior.remaining_bps;
            window.remaining_percent = prior.remaining_percent;
            window.resets_at_ms = prior.resets_at_ms;
            window.time_until_reset_ms = prior.time_until_reset_ms;
        }
        for (discovery, prior) in current
            .extension_discoveries
            .iter_mut()
            .zip(&previous.extension_discoveries)
        {
            discovery.observed_at_ms = prior.observed_at_ms;
        }
    }
    state != *old
}

pub(crate) fn usage_changed(
    old: &MachineHarnessSnapshotWire,
    new: &MachineHarnessSnapshotWire,
) -> bool {
    old.profiles.iter().zip(&new.profiles).any(|(previous, current)| {
        let balance_changed = matches!(
            (&previous.credits_summary, &current.credits_summary),
            (CreditsSummaryWire::Limited { balance: before }, CreditsSummaryWire::Limited { balance: after })
                if before != after
        );
        previous.load != current.load
            || balance_changed
            || previous.windows.iter().zip(&current.windows).any(|(before, after)| {
                before.remaining_bps != after.remaining_bps
                    || before.remaining_percent != after.remaining_percent
                    || (after.remaining_bps != 10_000
                        && reset_changed(before.resets_at_ms, after.resets_at_ms))
            })
    })
}

#[cfg(test)]
#[path = "snapshot_change_test.rs"]
mod change_tests;
