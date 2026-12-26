use super::super::{MACHINE_PAGE_BODY_BUDGET_BYTES, MachinePageBudgetError};
use super::{
    AccountProfileIdWire, CreditBalanceWire, ExtensionProjectionStateWire,
    MachineHandoffPublicKeyWire, PrincipalSlotIdWire, ProfileLabelWire, SnapshotRevision,
    person_wire_record, person_wire_union, policy::check_floor,
};
use fleet_identity_protocol::{EnrollmentId, UnixMillis};

use std::num::NonZeroU32;
use workspace_ids::{MachineId, PersonId, RequestId, RouterRunId, WorkspaceId};

pub const MAX_HARNESS_SNAPSHOT_BYTES: usize = MACHINE_PAGE_BODY_BUDGET_BYTES - 4096;
pub const fn harness_snapshot_fits(bytes: usize) -> bool {
    bytes <= MAX_HARNESS_SNAPSHOT_BYTES
}

pub use super::super::PersonMachinePageLimit as MachineHarnessPageLimit;

wire_tags!(HarnessAccountKindWire {
    Codex,
    Claude,
    Antigravity,
    Grok,
    Cursor
});
wire_tags!(ProfileAdminStatusWire {
    Enabled,
    Draining,
    Disabled,
    Retired
});
wire_tags!(AccountHealthStateWire {
    Unknown,
    Healthy,
    Degraded,
    Blocked
});
wire_tags!(PrincipalHealthStateWire {
    Authenticated,
    PrincipalMismatch,
    SignedOut,
    ReauthRequired,
    Unavailable
});
wire_tags!(ProfileRuntimeStateWire {
    Stopped,
    Starting,
    Ready,
    Unhealthy,
    Stopping
});
wire_tags!(HarnessAuthMethodWire {
    #[serde(rename = "oauth")]
    OAuth,
    SetupToken,
    ApiKey
});
wire_tags!(ExtensionDiscoveryStatusWire {
    Unchecked,
    Matched,
    Partial,
    Failed
});
wire_tags!(CreditUsagePolicyWire { Allow, Disallow });
wire_tags!(ExhaustionEpisodeStateWire {
    Available,
    Opening,
    RetryOpening,
    Exhausted,
    Closing
});
wire_tags!(QuotaWindowKindWire {
    Short,
    Weekly,
    Rolling
});
wire_tags!(QuotaRunRateConfidenceWire {
    Unknown,
    Insufficient,
    Low,
    Normal,
    High,
    Stale
});
wire_tags!(ProfileIneligibilityReasonWire {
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
    RuntimeUnhealthy,
});

person_wire_record! {
    check = check_discovery;
    pub struct ProfileExtensionDiscoveryWire {
        pub workspace_id: WorkspaceId,
        pub bundle_revision: u32,
        pub written_state: ExtensionProjectionStateWire,
        pub discovery_status: ExtensionDiscoveryStatusWire,
        pub expected_skill_names: Vec<String>,
        pub discovered_skill_names: Vec<String>,
        pub missing_skill_names: Vec<String>,
        pub observed_at_ms: Option<UnixMillis> => "Option::deserialize",
        pub error_code: Option<String> => "Option::deserialize",
    }
}

fn check_discovery(report: &ProfileExtensionDiscoveryWire) -> Result<(), &'static str> {
    use ExtensionDiscoveryStatusWire as Status;
    use ExtensionProjectionStateWire as Written;
    use std::collections::BTreeSet;
    let expected: BTreeSet<_> = report.expected_skill_names.iter().collect();
    let discovered: BTreeSet<_> = report.discovered_skill_names.iter().collect();
    let missing: BTreeSet<_> = report.missing_skill_names.iter().collect();
    if report.bundle_revision == 0
        || missing.len() != report.missing_skill_names.len()
        || !expected.difference(&discovered).eq(missing.iter())
    {
        return Err("invalid extension discovery difference");
    }
    let status = match report.written_state {
        Written::Failed => Status::Failed,
        Written::Unprojected | Written::Syncing | Written::Drifted => Status::Unchecked,
        Written::Projected if report.observed_at_ms.is_none() => Status::Unchecked,
        Written::Projected if report.error_code.is_some() => Status::Failed,
        Written::Projected if missing.is_empty() => Status::Matched,
        Written::Projected if discovered.is_empty() => Status::Failed,
        Written::Projected => Status::Partial,
    };
    if report.discovery_status != status {
        return Err("inconsistent extension discovery status");
    }
    Ok(())
}

person_wire_union! {
    tag = "kind";
    pub enum CreditsSummaryWire {
        None {},
        AvailableUnknownBalance {},
        Limited { balance: CreditBalanceWire },
        Unlimited {},
    }
}

person_wire_record! {
    check = check_window;
    pub struct WindowExhaustionSummaryWire {
        pub kind: QuotaWindowKindWire,
        pub window_minutes: u32,
        pub remaining_bps: u32,
        pub remaining_percent: u8,
        pub resets_at_ms: Option<UnixMillis> => "serde::Deserialize::deserialize",
        pub time_until_reset_ms: Option<UnixMillis> => "serde::Deserialize::deserialize",
    }
}

fn check_window(w: &WindowExhaustionSummaryWire) -> Result<(), &'static str> {
    if w.window_minutes == 0
        || w.remaining_bps > 10000
        || w.remaining_bps / 100 != u32::from(w.remaining_percent)
    {
        return Err("invalid quota window");
    }
    Ok(())
}
person_wire_record! {
    pub struct ProfileLoadSnapshotWire {
        pub active_sessions: u32,
        pub in_flight_reservations: u32,
        pub five_min_load_units: u32,
        pub run_rate_bps_per_hour: Option<u32> => "serde::Deserialize::deserialize",
        pub confidence: QuotaRunRateConfidenceWire,
    }
}

person_wire_record! {
    check = check_profile;
    pub struct MachineProfileStatusWire {
        pub profile_id: AccountProfileIdWire,
        pub principal_slot_id: Option<PrincipalSlotIdWire> => "serde::Deserialize::deserialize",
        pub label: ProfileLabelWire,
        pub harness: HarnessAccountKindWire,
        pub owner_person_id: PersonId,
        pub auth_method: HarnessAuthMethodWire,
        pub extension_discoveries: Vec<ProfileExtensionDiscoveryWire>,
        pub admin_status: ProfileAdminStatusWire,
        pub health_state: AccountHealthStateWire,
        pub principal_state: PrincipalHealthStateWire,
        pub runtime_state: ProfileRuntimeStateWire,
        pub credit_policy: CreditUsagePolicyWire,
        pub credits_summary: CreditsSummaryWire,
        pub credits_blocked_by_policy: bool,
        pub weekly_quota_floor_bps: Option<u16> => "serde::Deserialize::deserialize",
        pub windows: Vec<WindowExhaustionSummaryWire>,
        pub ineligibility_reason: Option<ProfileIneligibilityReasonWire> => "serde::Deserialize::deserialize",
        pub load: ProfileLoadSnapshotWire,
    }
}

fn check_profile(profile: &MachineProfileStatusWire) -> Result<(), &'static str> {
    check_floor(profile.harness, profile.weekly_quota_floor_bps)
}
person_wire_record! {
    pub struct ProfileStatusReasonWire {
        pub profile_id: AccountProfileIdWire,
        pub reason: ProfileIneligibilityReasonWire,
    }
}

person_wire_record! {
    pub struct PoolExhaustionSummaryWire {
        pub exhaustion_episode_state_tag: ExhaustionEpisodeStateWire,
        pub earliest_reset_at_ms: Option<UnixMillis> => "serde::Deserialize::deserialize",
        pub time_until_earliest_reset_ms: Option<UnixMillis> => "serde::Deserialize::deserialize",
        pub usable_count: u32,
        pub blocked_count: u32,
        pub blocked_with_credits_count: u32,
        pub reasons: Vec<ProfileStatusReasonWire>,
    }
}

person_wire_record! {
    check = check_snapshot;
    pub struct MachineHarnessSnapshotWire {
        pub machine_id: MachineId,
        pub enrollment_id: EnrollmentId,
        pub router_run_id: RouterRunId,
        pub harness: HarnessAccountKindWire,
        pub snapshot_revision: SnapshotRevision,
        pub observed_at_ms: UnixMillis,
        pub handoff_key: Option<MachineHandoffPublicKeyWire> => "serde::Deserialize::deserialize",
        pub profiles: Vec<MachineProfileStatusWire>,
        pub exhaustion: PoolExhaustionSummaryWire,
    }
}

fn check_snapshot(snapshot: &MachineHarnessSnapshotWire) -> Result<(), &'static str> {
    if snapshot
        .handoff_key
        .as_ref()
        .is_some_and(|k| k.enrollment_id != snapshot.enrollment_id)
    {
        return Err("handoff key belongs to another enrollment");
    }
    for profile in &snapshot.profiles {
        if profile.harness != snapshot.harness
            || snapshot
                .profiles
                .first()
                .is_some_and(|first| first.owner_person_id != profile.owner_person_id)
        {
            return Err("profile outside snapshot owner or harness");
        }
    }
    Ok(())
}

person_wire_record! {
    pub struct MachineHarnessSnapshotCursor {
        pub machine_id: MachineId,
        pub harness: HarnessAccountKindWire,
    }
}

person_wire_record! {
    pub struct ListMachineHarnessSnapshots {
        pub operation_id: RequestId,
        pub machine_id: Option<MachineId> => "serde::Deserialize::deserialize",
        pub harness: Option<HarnessAccountKindWire> => "serde::Deserialize::deserialize",
        pub after: Option<MachineHarnessSnapshotCursor> => "serde::Deserialize::deserialize",
        pub limit: MachineHarnessPageLimit,
    }
}

person_wire_record! {
    pub struct ReadWorkspaceHarnessUsage {
        pub operation_id: RequestId,
        pub workspace_id: WorkspaceId,
        pub after: Option<MachineHarnessSnapshotCursor> => "serde::Deserialize::deserialize",
        pub limit: MachineHarnessPageLimit,
    }
}

person_wire_union! {
    tag = "kind";
    pub enum ListMachineHarnessSnapshotsRefusal {
        NotPermitted {},
        AuthorityLapsed {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        MachineNotFound {},
        InvalidCursor {},
    }
}
person_wire_union! {
    tag = "result";
    pub enum ListMachineHarnessSnapshotsReply {
        Page {
            snapshots: Vec<MachineHarnessSnapshotWire>,
            next: Option<MachineHarnessSnapshotCursor> => "serde::Deserialize::deserialize",
        },
        Refused { reason: ListMachineHarnessSnapshotsRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    pub enum ReadWorkspaceHarnessUsageRefusal {
        NotPermitted {},
        AuthorityLapsed {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        WorkspaceNotFound {},
        WorkspaceArchived {},
        InvalidCursor {},
    }
}
person_wire_union! {
    tag = "result";
    pub enum ReadWorkspaceHarnessUsageReply {
        Page {
            snapshots: Vec<MachineHarnessSnapshotWire>,
            next: Option<MachineHarnessSnapshotCursor> => "serde::Deserialize::deserialize",
        },
        Refused { reason: ReadWorkspaceHarnessUsageRefusal },
    }
}

impl MachineHarnessSnapshotWire {
    pub fn cursor(&self) -> MachineHarnessSnapshotCursor {
        MachineHarnessSnapshotCursor {
            machine_id: self.machine_id.clone(),
            harness: self.harness,
        }
    }
}

// Price the actual cursor before committing to each row.
macro_rules! snapshot_pages {
    ($reply:ident) => {
        impl $reply {
            pub fn fill_within(
                fetched: Vec<MachineHarnessSnapshotWire>,
                more_fetched: bool,
                limit: MachineHarnessPageLimit,
                budget_bytes: usize,
            ) -> Result<Self, MachinePageBudgetError> {
                let budget = budget_bytes.min(MACHINE_PAGE_BODY_BUDGET_BYTES);
                let count = fetched.len();
                let mut snapshots = Vec::new();
                let mut next = None;
                let empty = Self::Page {
                    snapshots: Vec::new(),
                    next: None,
                };
                let mut used = encoded_len(&empty)?;
                if used > budget || (count == 0 && more_fetched) {
                    return Err(MachinePageBudgetError::Unencodable);
                }
                for row in fetched.into_iter().take(usize::from(u16::from(limit))) {
                    let cursor =
                        (more_fetched || snapshots.len() + 1 < count).then(|| row.cursor());
                    let bytes = encoded_len(&row)?;
                    let candidate = used + usize::from(!snapshots.is_empty()) + bytes;
                    if candidate - 4 + encoded_len(&cursor)? > budget {
                        if snapshots.is_empty() {
                            return Err(MachinePageBudgetError::MachineTooLarge {
                                machine_id: row.machine_id,
                                bytes,
                            });
                        }
                        break;
                    }
                    used = candidate;
                    snapshots.push(row);
                    next = cursor;
                }
                Ok(Self::Page { snapshots, next })
            }
        }
    };
}
fn encoded_len(value: &impl serde::Serialize) -> Result<usize, MachinePageBudgetError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|_| MachinePageBudgetError::Unencodable)
}
snapshot_pages!(ListMachineHarnessSnapshotsReply);
snapshot_pages!(ReadWorkspaceHarnessUsageReply);
