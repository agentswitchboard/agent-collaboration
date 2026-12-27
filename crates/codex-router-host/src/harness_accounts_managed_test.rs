//! The account calls against the real controller and pin store, for both harnesses.
use super::*;
use crate::{HarnessDefaultHomes, ProviderSessionAccountPinStore};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use router_clock::ManualClock;
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountProfile, AccountRouterHookEvent, AdapterPortError, CreditUsagePolicy, HarnessAuthMethod,
    ProfileQuotaHealth, QuotaWindow,
};
use switchboard_account_controller::{PrincipalHealth, RuntimeStatus};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;

fn id(seed: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [seed; 10])
}

fn locked<T>(facts: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    facts.lock().unwrap()
}

type Pauses = Arc<Mutex<BTreeMap<AccountProfileId, i64>>>;
/// Accounts that used up their week.
type UsedUp = Arc<Mutex<Vec<AccountProfileId>>>;

/// One harness's doors, kept as plain facts.
struct Doors<const ANTIGRAVITY: bool> {
    live: Mutex<BTreeMap<SessionRef, (AccountProfileId, DoorEpoch)>>,
    pauses: Pauses,
}
impl<const ANTIGRAVITY: bool> ManagedHarness for Doors<ANTIGRAVITY> {
    const KIND: AccountHarnessKind = if ANTIGRAVITY {
        AccountHarnessKind::Antigravity
    } else {
        AccountHarnessKind::Claude
    };
    fn model_limit(_: Option<&str>) -> Option<&'static str> {
        None
    }
    fn active_sessions(&self) -> Result<Vec<SessionRef>, HarnessAccountsError> {
        Ok(locked(&self.live).keys().cloned().collect())
    }
    fn check_live(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), HarnessAccountsError> {
        if locked(&self.live).get(session) == Some(&(id, epoch)) {
            Ok(())
        } else {
            Err(AdapterPortError::Unavailable.into())
        }
    }
    fn crash_pause_ends_at_ms(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<i64>, HarnessAccountsError> {
        Ok(locked(&self.pauses).get(&id).copied())
    }
}

#[derive(Clone)]
struct Registry {
    clock: Arc<ManualClock>,
    pauses: Pauses,
    used_up: UsedUp,
}
impl AccountAdapterRegistry for Registry {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        let now_ms = self.clock.utc_now().timestamp_millis();
        let pause = locked(&self.pauses).get(&p.profile_id).copied();
        let pause = pause.filter(|ends_at_ms| *ends_at_ms > now_ms);
        Ok(RuntimeStatus {
            principal: PrincipalHealth::Authenticated,
            runtime_alive: pause.is_none(),
            cooldown_until_ms: pause,
        })
    }
    async fn initial_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        let now_ms = self.clock.utc_now().timestamp_millis();
        let (used, resets) = if locked(&self.used_up).contains(&p.profile_id) {
            (100, Some(now_ms + 3_600_000))
        } else {
            (1, None)
        };
        Ok(ProfileQuotaHealth {
            observed_at_ms: self.clock.utc_now().timestamp_millis(),
            ordinary_usage_allowed: Some(true),
            spend_control_reached: Some(false),
            windows: vec![QuotaWindow::from_minutes(10080, used, resets).unwrap()],
            ..Default::default()
        })
    }
}

struct NoNotices;
impl AccountRouterHookPort for NoNotices {
    async fn emit(&self, _: AccountRouterHookEvent) -> Result<(), AdapterPortError> {
        Ok(())
    }
}

struct Rig<const ANTIGRAVITY: bool> {
    _root: tempfile::TempDir,
    clock: Arc<ManualClock>,
    machine: workspace_ids::MachineId,
    store: Arc<tokio::sync::Mutex<ProviderOperationStore>>,
    accounts: Arc<HarnessAccountsRuntime<Registry, NoNotices>>,
    doors: Arc<Doors<ANTIGRAVITY>>,
    used_up: UsedUp,
    calls: ManagedHarnessAccounts<Doors<ANTIGRAVITY>, Registry, NoNotices>,
}

impl<const ANTIGRAVITY: bool> Rig<ANTIGRAVITY> {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("router");
        switchboard_credential_custody::ensure_private_directory(&root).unwrap();
        let clock = Arc::new(ManualClock::new("2026-12-23T12:00:00Z".parse().unwrap()));
        let database = root.join("provider.sqlite");
        let store = ProviderOperationStore::open(&database);
        let store = Arc::new(tokio::sync::Mutex::new(store.await.unwrap()));
        let machine: workspace_ids::MachineId = String::from(id(1)).parse().unwrap();
        let owner: PersonId = String::from(id(2)).parse().unwrap();
        let pauses = Pauses::default();
        let used_up = UsedUp::default();
        let registry = Registry {
            clock: clock.clone(),
            pauses: pauses.clone(),
            used_up: used_up.clone(),
        };
        let accounts = HarnessAccountsRuntime::compose(
            &root,
            &HarnessDefaultHomes {
                codex: root.join("default-codex"),
                claude: root.join(".claude"),
                gemini: root.join(".gemini"),
                router: None,
            },
            clock.clone(),
            ProviderSessionAccountPinStore::new(
                store.clone(),
                String::from(id(1)).try_into().unwrap(),
                machine.clone(),
            ),
            NoNotices,
            |_| registry,
        )
        .await
        .unwrap();
        for seed in [3, 4] {
            let profile = AccountProfile {
                profile_id: id(seed),
                label: format!("account-{seed}").try_into().unwrap(),
                harness: Doors::<ANTIGRAVITY>::KIND,
                owner_person_id: owner.clone(),
                auth_method: HarnessAuthMethod::OAuth,
                local_principal_digest: None,
                admin_status: ProfileAdminStatus::Enabled,
                credit_usage_policy: CreditUsagePolicy::Disallow,
                weekly_quota_floor_bps: None,
                created_at_ms: i64::from(seed),
                updated_at_ms: i64::from(seed),
                principal_slot_id: None,
            };
            accounts
                .controller()
                .store()
                .save_profile(&profile)
                .await
                .unwrap();
        }
        let accounts = Arc::new(accounts);
        let doors = Arc::new(Doors {
            live: Mutex::default(),
            pauses,
        });
        Self {
            _root: dir,
            calls: ManagedHarnessAccounts::new(
                accounts.clone(),
                doors.clone(),
                owner,
                clock.clone(),
            ),
            clock,
            machine,
            store,
            accounts,
            doors,
            used_up,
        }
    }

    /// A session row without an account, as a create stores it before it is pinned.
    async fn session(&self, name: &str) -> SessionRef {
        let human = ProviderIdentity::try_human("human".into()).unwrap();
        let record = ProviderSessionRecord {
            account_profile_id: None,
            desired_state: Default::default(),
            target: collaboration_protocol::SessionRef {
                endpoint: collaboration_protocol::EndpointRef {
                    service_id: String::from(id(1)).try_into().unwrap(),
                    endpoint_id: Doors::<ANTIGRAVITY>::KIND
                        .canonical_endpoint_id()
                        .to_owned()
                        .try_into()
                        .unwrap(),
                },
                session_id: name.to_owned().try_into().unwrap(),
            },
            antigravity_account_id: None,
            working_directory: "/fixture".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: human.clone(),
            approver: human,
            updated_at_ms: 100,
            resume: Default::default(),
        };
        self.store
            .lock()
            .await
            .record_session(&record)
            .await
            .unwrap();
        SessionRef {
            machine_id: self.machine.clone(),
            session_id: name.parse().unwrap(),
        }
    }

    async fn admitted(&self, session: &SessionRef, on: AccountProfileId) -> Result<(), String> {
        self.calls
            .admit_dispatch(
                session,
                on,
                DoorEpoch::initial(),
                PinnedModelLimit::AnyBucket,
            )
            .await
            .map_err(|error| error.to_string())
    }
}

/// A session is pinned to the account chosen for it and admitted only there, only while
/// it is live, and only while an administrator leaves the account open.
async fn a_session_stays_with_the_account_chosen_for_it<const ANTIGRAVITY: bool>() {
    let rig = Rig::<ANTIGRAVITY>::new().await;
    let harness = Doors::<ANTIGRAVITY>::KIND;
    let session = rig.session("one").await;
    let (chosen, pending) = rig.calls.select_for_create(None).await.unwrap();
    let other = if chosen == id(3) { id(4) } else { id(3) };
    let load = rig.calls.pin_created(&session, pending).await.unwrap();
    locked(&rig.doors.live).insert(session.clone(), (chosen, DoorEpoch::initial()));
    rig.admitted(&session, chosen).await.unwrap();
    let elsewhere = rig.admitted(&session, other).await.unwrap_err();
    assert!(elsewhere.contains(harness.display_name()), "{elsewhere}");

    for status in [ProfileAdminStatus::Disabled, ProfileAdminStatus::Retired] {
        let controller = rig.accounts.controller();
        controller.set_admin_status(chosen, status).await.unwrap();
        assert!(rig.admitted(&session, chosen).await.is_err(), "{status:?}");
        assert!(rig.calls.acquire_pinned(&session).await.is_err());
    }
    let controller = rig.accounts.controller();
    controller
        .set_admin_status(chosen, ProfileAdminStatus::Enabled)
        .await
        .unwrap();
    rig.admitted(&session, chosen).await.unwrap();
    drop(load);

    rig.doors.live.lock().unwrap().clear();
    assert!(rig.admitted(&session, chosen).await.is_err(), "not live");
    let (pinned, _load) = rig.calls.acquire_pinned(&session).await.unwrap();
    assert_eq!(pinned, chosen);
}

#[tokio::test]
async fn a_claude_session_stays_with_the_account_chosen_for_it() {
    a_session_stays_with_the_account_chosen_for_it::<false>().await;
}
#[tokio::test]
async fn an_antigravity_session_stays_with_the_account_chosen_for_it() {
    a_session_stays_with_the_account_chosen_for_it::<true>().await;
}

/// A crash pause never refuses a create by itself: a healthy account is taken at once,
/// and when all of them pause the create waits for the first pause to end.
async fn a_create_waits_out_a_crash_pause<const ANTIGRAVITY: bool>() {
    let rig = Rig::<ANTIGRAVITY>::new().await;
    let now_ms = rig.clock.utc_now().timestamp_millis();
    rig.doors
        .pauses
        .lock()
        .unwrap()
        .insert(id(3), now_ms + 1000);
    let (healthy, _pending) = rig.calls.select_for_create(None).await.unwrap();
    assert_eq!(healthy, id(4));

    rig.doors
        .pauses
        .lock()
        .unwrap()
        .insert(id(4), now_ms + 4000);
    let mut waiting = Box::pin(rig.calls.select_for_create(None));
    let paused = rig.clock.monotonic_now() + Duration::from_secs(1);
    tokio::select! {
        biased;
        chosen = &mut waiting => panic!("chose a pausing account: {:?}", chosen.map(|(id, _)| id)),
        () = rig.clock.not_due_check_now(paused) => {}
    }
    rig.clock.advance(Duration::from_secs(1)).unwrap();
    let (chosen, _pending) = waiting.await.unwrap();
    assert_eq!(chosen, id(3));
}

#[tokio::test]
async fn a_claude_create_waits_out_a_crash_pause() {
    a_create_waits_out_a_crash_pause::<false>().await;
}
#[tokio::test]
async fn an_antigravity_create_waits_out_a_crash_pause() {
    a_create_waits_out_a_crash_pause::<true>().await;
}

/// An account that used up its week and crashed is not helped by the end of the pause: the
/// create is refused at once. The clock stands still, so a wait would never end.
async fn a_create_does_not_wait_for_a_used_up_account<const ANTIGRAVITY: bool>() {
    let rig = Rig::<ANTIGRAVITY>::new().await;
    locked(&rig.used_up).extend([id(3), id(4)]);
    // The usage of both accounts is known before one of them crashes.
    let refused = rig.calls.select_for_create(None).await.map(drop);
    assert!(refused.is_err());
    let now_ms = rig.clock.utc_now().timestamp_millis();
    locked(&rig.doors.pauses).insert(id(3), now_ms + 1000);
    tokio::select! {
        biased;
        refused = rig.calls.select_for_create(None) => assert!(refused.is_err()),
        () = rig.clock.not_due_check_now(rig.clock.monotonic_now() + Duration::from_secs(1)) => {
            panic!("the create waits for an account that cannot serve it")
        }
    }
}

#[tokio::test]
async fn a_claude_create_does_not_wait_for_a_used_up_account() {
    a_create_does_not_wait_for_a_used_up_account::<false>().await;
}
#[tokio::test]
async fn an_antigravity_create_does_not_wait_for_a_used_up_account() {
    a_create_does_not_wait_for_a_used_up_account::<true>().await;
}

/// A session whose program crashed is loaded again without anybody trying twice: the load
/// waits out the pause. An account that an administrator closed is refused at once.
async fn a_load_waits_out_a_crash_pause<const ANTIGRAVITY: bool>() {
    let rig = Rig::<ANTIGRAVITY>::new().await;
    let session = rig.session("one").await;
    let (chosen, pending) = rig.calls.select_for_create(None).await.unwrap();
    drop(rig.calls.pin_created(&session, pending).await.unwrap());
    let now_ms = rig.clock.utc_now().timestamp_millis();
    locked(&rig.doors.pauses).insert(chosen, now_ms + 1000);
    let pause_ends = rig.clock.monotonic_now() + Duration::from_secs(1);
    {
        let mut loading = Box::pin(rig.calls.acquire_pinned(&session));
        tokio::select! {
            biased;
            ended = &mut loading => panic!("the load did not wait: {:?}", ended.map(|(id, _)| id)),
            () = rig.clock.not_due_check_now(pause_ends) => {}
        }
        rig.clock.advance(Duration::from_secs(1)).unwrap();
        assert_eq!(loading.await.unwrap().0, chosen);
    }

    let now_ms = rig.clock.utc_now().timestamp_millis();
    locked(&rig.doors.pauses).insert(chosen, now_ms + 1000);
    let controller = rig.accounts.controller();
    controller
        .set_admin_status(chosen, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let pause_ends = rig.clock.monotonic_now() + Duration::from_secs(1);
    tokio::select! {
        biased;
        refused = rig.calls.acquire_pinned(&session) => assert!(refused.is_err()),
        () = rig.clock.not_due_check_now(pause_ends) => panic!("a closed account is waited for"),
    }
}

#[tokio::test]
async fn a_claude_load_waits_out_a_crash_pause() {
    a_load_waits_out_a_crash_pause::<false>().await;
}
#[tokio::test]
async fn an_antigravity_load_waits_out_a_crash_pause() {
    a_load_waits_out_a_crash_pause::<true>().await;
}
