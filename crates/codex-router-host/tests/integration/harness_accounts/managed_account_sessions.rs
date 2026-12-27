//! Which account a Claude or Antigravity session gets, and when it may be served there:
//! the real worker pool, controller, pin store and account doors with a stand-in program.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::WarmAccountPinGate;

async fn fixture(harness: AccountHarnessKind) -> Fixture {
    let mut f = Fixture::new().await;
    f.scope.harness = harness;
    f
}

fn folder(program: &ProgramForTest) -> PathBuf {
    match program.launch.as_ref() {
        LaunchForTest::Claude(spec) => spec.config_dir.clone(),
        LaunchForTest::Antigravity(spec) => spec.profile_home.clone(),
        LaunchForTest::Codex(spec) => spec.codex_home.clone(),
    }
}

fn may_dispatch(
    runtime: &HarnessAccountsRuntime<Registry, Arc<Events>>,
    harness: AccountHarnessKind,
    session: &SessionRef,
    (id, epoch): (AccountProfileId, DoorEpoch),
) -> bool {
    if harness == AccountHarnessKind::Claude {
        runtime
            .validate_claude_prompt_dispatch(session, id, epoch)
            .is_ok()
    } else {
        runtime
            .validate_antigravity_prompt_dispatch(session, id, epoch)
            .is_ok()
    }
}

async fn a_crash_fences_prompts_until_the_pinned_account_loads_again(harness: AccountHarnessKind) {
    let f = fixture(harness).await;
    let runtime = f.accounts().await;
    let store = runtime.controller().store();
    store.save_profile(&f.profile(3)).await.unwrap();
    let session = f.record("crash", None).await;
    let sessions = [session.clone()];
    let req = f.request(&sessions);
    let pool = f.pool(&runtime);
    assert!(pool.admit(&session).await.is_err(), "never created here");
    let first = pool.create(&session).await.unwrap();
    let on_first = (first.profile, first.launch.epoch());
    assert!(may_dispatch(&runtime, harness, &session, on_first));
    drop(pool.admit(&session).await.unwrap());
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );

    pool.program_exits(&first);
    assert!(!may_dispatch(&runtime, harness, &session, on_first));
    assert!(pool.admit(&session).await.is_err());
    assert!(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .is_err()
    );

    // The pause after a crash runs on the injected clock.
    let second = after_the_crash_pause(&f.clock, pool.load(&session))
        .await
        .unwrap();
    let on_second = (second.profile, second.launch.epoch());
    assert_eq!(second.profile, first.profile);
    assert_eq!(folder(&second), folder(&first));
    assert!(on_second.1 > on_first.1);
    assert!(may_dispatch(&runtime, harness, &session, on_second));
    for stale in [on_first, (key(4), on_second.1)] {
        assert!(!may_dispatch(&runtime, harness, &session, stale));
    }
    drop(pool.admit(&session).await.unwrap());
    drop(
        runtime
            .acquire_cache_warm_pin(&req, &session)
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn a_claude_crash_fences_prompts_until_the_pinned_account_loads_again() {
    a_crash_fences_prompts_until_the_pinned_account_loads_again(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_crash_fences_prompts_until_the_pinned_account_loads_again() {
    a_crash_fences_prompts_until_the_pinned_account_loads_again(AccountHarnessKind::Antigravity)
        .await;
}

async fn a_cold_host_loads_the_durable_pin_and_never_reselects(harness: AccountHarnessKind) {
    let f = fixture(harness).await;
    let session = f.record("cold", None).await;
    let first = {
        let runtime = f.accounts().await;
        let store = runtime.controller().store();
        store.save_profile(&f.profile(3)).await.unwrap();
        f.pool(&runtime).create(&session).await.unwrap()
    };
    let runtime = f.accounts().await;
    let ctrl = runtime.controller();
    ctrl.store().save_profile(&f.profile(4)).await.unwrap();
    let pool = f.pool(&runtime);
    let loaded = pool.load(&session).await.unwrap();
    assert_eq!(loaded.profile, key(3));
    assert_eq!(folder(&loaded), folder(&first));

    ctrl.set_admin_status(key(3), ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    assert!(pool.admit(&session).await.is_err(), "a live session too");
    let cold = f.accounts().await;
    assert!(f.pool(&cold).load(&session).await.is_err());
    assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(key(3)));
}

#[tokio::test]
async fn a_cold_host_loads_the_durable_claude_pin_and_never_reselects() {
    a_cold_host_loads_the_durable_pin_and_never_reselects(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn a_cold_host_loads_the_durable_antigravity_pin_and_never_reselects() {
    a_cold_host_loads_the_durable_pin_and_never_reselects(AccountHarnessKind::Antigravity).await;
}

async fn an_account_refuses_other_people_on_create_and_load(harness: AccountHarnessKind) {
    let f = fixture(harness).await;
    let runtime = f.accounts().await;
    let store = runtime.controller().store();
    store.save_profile(&f.profile(3)).await.unwrap();
    let session = f.record("owned", None).await;
    let pool = f.pool(&runtime);
    let owned = pool.create(&session).await.unwrap();
    let intruder: PersonId = String::from(key(9)).parse().unwrap();
    let foreign = f.record("foreign-create", None).await;
    assert!(
        f.pool_of(&runtime, &intruder)
            .create(&foreign)
            .await
            .is_err()
    );
    assert_eq!(f.pins.pinned_profile(&foreign).await.unwrap(), None);
    let sibling = f.record("owner-create", None).await;
    let created = pool.create(&sibling).await.unwrap();
    assert_eq!(created.profile, owned.profile);

    let cold = f.accounts().await;
    let refused = f.pool_of(&cold, &intruder).load(&session).await;
    assert!(refused.is_err());
    let pinned = f.pins.pinned_profile(&session).await.unwrap();
    assert_eq!(pinned, Some(owned.profile));
    let loaded = f.pool(&cold).load(&session).await.unwrap();
    assert_eq!(loaded.profile, owned.profile);
}

#[tokio::test]
async fn a_claude_account_refuses_other_people_on_create_and_load() {
    an_account_refuses_other_people_on_create_and_load(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_account_refuses_other_people_on_create_and_load() {
    an_account_refuses_other_people_on_create_and_load(AccountHarnessKind::Antigravity).await;
}

async fn an_account_never_takes_another_endpoints_session(harness: AccountHarnessKind) {
    let f = fixture(harness).await;
    let runtime = f.accounts().await;
    let store = runtime.controller().store();
    store.save_profile(&f.profile(3)).await.unwrap();
    let codex = f.record_on("codex-local", "codex-one", None).await;
    let pool = f.pool(&runtime);
    assert!(pool.create(&codex).await.is_err());
    assert!(pool.load(&codex).await.is_err());
    assert!(pool.program_of(&codex).is_none());
    assert_eq!(f.pins.pinned_profile(&codex).await.unwrap(), None);
    let own = f.record("own", None).await;
    assert_eq!(pool.create(&own).await.unwrap().profile, key(3));
}

#[tokio::test]
async fn a_claude_account_never_takes_a_codex_session() {
    an_account_never_takes_another_endpoints_session(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn an_antigravity_account_never_takes_a_codex_session() {
    an_account_never_takes_another_endpoints_session(AccountHarnessKind::Antigravity).await;
}

async fn the_warm_gate_follows_the_accounts_door(harness: AccountHarnessKind) {
    let f = fixture(harness).await;
    let runtime = f.accounts().await;
    let session = f.record("warm", None).await;
    let target = {
        let mut store = f.store.lock().await;
        let target = store.session_target(&session.session_id).await.unwrap();
        target.unwrap()
    };
    let ctrl = runtime.controller();
    ctrl.store().save_profile(&f.profile(3)).await.unwrap();
    assert!(runtime.acquire_warm_pin(&target).await.unwrap().is_none());
    let pool = f.pool(&runtime);
    let first = pool.create(&session).await.unwrap();
    let before = ctrl.load_snapshot_for(first.profile).unwrap();
    drop(runtime.acquire_warm_pin(&target).await.unwrap().unwrap());
    assert_eq!(ctrl.load_snapshot_for(first.profile).unwrap(), before);
    pool.program_exits(&first);
    assert!(runtime.acquire_warm_pin(&target).await.is_err());
    after_the_crash_pause(&f.clock, pool.load(&session))
        .await
        .unwrap();
    drop(runtime.acquire_warm_pin(&target).await.unwrap().unwrap());
    let pinned = f.pins.pinned_profile(&session).await.unwrap();
    assert_eq!(pinned, Some(first.profile));
}

#[tokio::test]
async fn the_warm_gate_follows_the_claude_accounts_door() {
    the_warm_gate_follows_the_accounts_door(AccountHarnessKind::Claude).await;
}
#[tokio::test]
async fn the_warm_gate_follows_the_antigravity_accounts_door() {
    the_warm_gate_follows_the_accounts_door(AccountHarnessKind::Antigravity).await;
}
