//! A controlled profile source feeding the real publisher, store and registered work lane.
use super::*;
use router_clock::ClockInstant;
use switchboard_workspace_extensions::skill_projection::{project_workspaces, sync_codex_skills};

#[derive(Default)]
pub(super) struct Traffic {
    pub(super) keys: usize,
    pub(super) silent: bool,
    pub(super) central_faults: std::collections::BTreeMap<String, usize>,
    pub(super) refuse_all: bool,
    pub(super) settlement_attempts: usize,
    pub(super) snapshots: Vec<MachineHarnessSnapshotWire>,
    pub(super) reports: Vec<WorkspaceExtensionProjectionRecordWire>,
    pub(super) drop_reply: bool,
}

#[derive(Default)]
pub(super) struct Probe {
    pub(super) change_siblings: AtomicBool,
    pub(super) hold_refresh: AtomicBool,
    pub(super) release_refresh: Notify,
    pub(super) refreshes: AtomicUsize,
    pub(super) reads: AtomicU64,
    pub(super) syncs: AtomicUsize,
    pub(super) hold_sync: Mutex<Option<AccountProfileId>>,
    pub(super) release_sync: Notify,
    pub(super) input: Mutex<Input>,
    pub(super) projection_root: Mutex<Option<std::path::PathBuf>>,
}
#[derive(Default)]
pub(super) struct Input {
    pub(super) signed_out: bool,
    pub(super) floor: Option<u16>,
    pub(super) used: u8,
    pub(super) reset: Option<i64>,
}

impl Probe {
    pub(super) fn project(&self, profile: AccountProfile) -> Result<WorkspaceResults, Failure> {
        self.syncs.fetch_add(1, Ordering::SeqCst);
        let root = self.projection_root.lock().map_err(|_| Failure::Sync)?;
        let Some(root) = root.as_ref() else {
            return Ok(WorkspaceResults::new());
        };
        if profile.harness != AccountHarnessKind::Codex {
            return Err(Failure::UnsupportedHarness);
        }
        project_workspaces(root, |workspace| {
            sync_codex_skills(&root.join("skills"), &workspace)
        })
        .map_err(|_| Failure::Sync)
    }

    pub(super) fn sample(
        &self,
        scope: ExhaustionScope,
        refresh: bool,
        now: i64,
    ) -> AccountPoolStatusSnapshot {
        if refresh {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
        }
        let mut snapshot = AccountPoolStatusSnapshot {
            scope,
            snapshot_revision: self.reads.fetch_add(1, Ordering::SeqCst) + 1,
            observed_at_ms: now,
            profiles: vec![],
            pool: PoolExhaustionSummary {
                exhaustion_episode_state_tag: ExhaustionEpisodeStateTag::Available,
                earliest_reset_at_ms: None,
                time_until_earliest_reset_ms: None,
                usable_count: 0,
                blocked_count: 0,
                blocked_with_credits_count: 0,
                reasons: vec![],
            },
        };
        if snapshot.scope.harness != AccountHarnessKind::Codex {
            if self.change_siblings.load(Ordering::SeqCst) {
                snapshot.pool.exhaustion_episode_state_tag = ExhaustionEpisodeStateTag::Opening;
            }
            return snapshot;
        }
        let mut input = self.input.lock().expect("input");
        if refresh && input.reset.is_some_and(|at| at <= now) {
            input.reset = None;
            input.used = 0;
        }
        let remaining = 100 - input.used;
        let id = AccountProfileId::new_v7(1, [1; 10]);
        let reset = input.reset.unwrap_or(now + 18_000_000);
        let reason = if input.signed_out {
            Some(ProfileIneligibilityReason::SignedOut)
        } else if remaining == 0 {
            snapshot.pool.earliest_reset_at_ms = Some(reset);
            snapshot.pool.time_until_earliest_reset_ms = Some((reset - now).max(0));
            Some(ProfileIneligibilityReason::RateLimitReached)
        } else {
            None
        };
        if let Some(reason) = reason {
            snapshot.pool.exhaustion_episode_state_tag = ExhaustionEpisodeStateTag::Exhausted;
            snapshot.pool.blocked_count = 1;
            snapshot.pool.reasons.push(ProfileStatusReason {
                profile_id: id,
                reason,
            });
        } else {
            snapshot.pool.usable_count = 1;
        }
        snapshot.profiles.push(ProfilePoolStatusEntry {
            profile_id: id,
            principal_slot_id: None,
            principal_state_tag: if input.signed_out {
                ProfilePrincipalStateTag::SignedOut
            } else {
                ProfilePrincipalStateTag::Authenticated
            },
            label: "counted".to_owned().try_into().expect("label"),
            harness: AccountHarnessKind::Codex,
            owner_person_id: snapshot.scope.owner_person_id.clone(),
            auth_method: HarnessAuthMethod::OAuth,
            admin_status: ProfileAdminStatus::Enabled,
            health_state_tag: AccountHealthStateTag::Healthy,
            runtime_state_tag: ProfileRuntimeStateTag::Ready,
            credit_policy: CreditUsagePolicy::Disallow,
            credits_summary: CreditsSummary::None,
            credits_blocked_by_policy: false,
            weekly_quota_floor_bps: input
                .floor
                .map(|bps| WeeklyQuotaFloorBps::try_from(bps).expect("floor")),
            windows: vec![WindowExhaustionSummary {
                kind: QuotaWindowKind::Short,
                window_minutes: 300,
                remaining_percent: remaining,
                remaining_bps: u32::from(remaining) * 100,
                resets_at_ms: Some(reset),
                time_until_reset_ms: Some((reset - now).max(0)),
            }],
            ineligibility_reason: reason,
            load: ProfileLoadSnapshot::default(),
        });
        snapshot
    }
}

impl Fixture {
    pub(super) fn passes(&self) -> usize {
        self.account
            .0
            .completed_publication_passes
            .load(Ordering::SeqCst)
    }
    pub(super) fn refreshes(&self) -> usize {
        self.controls.snapshots.refreshes.load(Ordering::SeqCst)
    }
    pub(super) fn readings(&self) -> std::sync::MutexGuard<'_, Input> {
        self.controls.snapshots.input.lock().expect("readings")
    }
    pub(super) async fn drive_until(&mut self, done: impl Fn(&Self) -> bool) {
        for _ in 0..10000 {
            if done(self) {
                return;
            }
            self.pump();
            tokio::task::yield_now().await;
        }
        panic!(
            "publisher did not reach checkpoint, keys={} snapshots={} refreshes={} reports={} passes={}",
            self.traffic.keys,
            self.traffic.snapshots.len(),
            self.refreshes(),
            self.traffic.reports.len(),
            self.passes()
        );
    }
    pub(super) async fn idle_start() -> Self {
        let mut f = Self::new().await;
        f.drive_until(|f| f.passes() >= 2).await;
        assert_eq!(
            (f.traffic.keys, f.traffic.snapshots.len(), f.refreshes()),
            (1, 5, 5)
        );
        assert!(f.clock.active_waits().is_empty());
        f.traffic = Traffic::default();
        f
    }
    pub(super) fn advance(&self, seconds: u64) {
        self.clock
            .advance(Duration::from_secs(seconds))
            .expect("advance injected clock");
    }
    pub(super) async fn fire(&mut self, at: ClockInstant) {
        self.drive_until(|f| f.clock.has_not_due_check_now(at))
            .await;
        let previous = self.passes();
        self.clock
            .advance(at.saturating_duration_since(self.clock.monotonic_now()))
            .expect("advance to armed deadline");
        self.drive_until(|f| f.passes() > previous).await;
    }
    pub(super) async fn event(&mut self) {
        self.account.changed();
        self.fire(self.clock.monotonic_now() + Duration::from_secs(2))
            .await;
    }
    pub(super) async fn disconnect(&mut self) {
        self.account.registration(None);
        self.lane
            .retire_for_test(self.registration.link.connection());
        self.drive_until(|f| f.account.0.ready.borrow().is_none())
            .await;
    }
    pub(super) async fn reconnect(&mut self, new_run: bool) {
        let enrollment = self.registration.link.enrollment().clone();
        self.lane
            .open_fresh_link_for_test(self.clock.clone(), enrollment)
            .expect("fresh socket");
        self.registration.link = self.lane.registered_work_link().expect("registered");
        if new_run {
            self.registration.target.router_run_id = "019f0000-0000-7000-8000-000000000002"
                .parse()
                .expect("next run");
        }
        self.account.registration(Some(self.registration.clone()));
        self.drive_until(|f| f.account.0.ready.borrow().as_ref() == Some(&f.registration))
            .await;
    }
}

#[path = "owed_reports_test.rs"]
mod owed_reports;
#[path = "publisher_journey_test.rs"]
mod publisher;
#[path = "sync_restart_test.rs"]
mod restart;
