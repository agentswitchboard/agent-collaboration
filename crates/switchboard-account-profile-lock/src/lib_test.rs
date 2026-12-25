use super::*;
use router_clock::{ManualClock, RuntimeClock};
use std::sync::atomic::{AtomicUsize, Ordering};
use switchboard_account_contracts::{
    AccountHarnessKind, CreditUsagePolicy, HarnessAuthMethod, ProfileAdminStatus,
};

fn profile(seed: u8) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [seed; 10]),
        label: "private@example.invalid".to_owned().try_into().unwrap(),
        harness: AccountHarnessKind::Claude,
        owner_person_id: String::from(AccountProfileId::new_v7(2, [1; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        principal_slot_id: None,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}
fn clock() -> ManualClock {
    ManualClock::new("2026-12-25T00:00:00Z".parse().unwrap())
}
async fn acquire(
    locks: &ProfileLocks,
    p: &AccountProfile,
    end: WaitEnd,
    clock: &ManualClock,
) -> Result<OwnedMutexGuard<()>, BusyAccounts> {
    locks
        .acquire(
            p,
            end,
            || std::future::ready(Ok(())),
            |_| false,
            |delay| clock.sleep_for(delay),
        )
        .await
        .map(|(_, guard)| guard)
}

async fn assert_pending<F: Future>(work: std::pin::Pin<&mut F>) {
    tokio::select! { biased; _=work=>panic!("waiter completed while held"), ()=std::future::ready(())=>{} }
}

#[tokio::test]
async fn same_profile_queues_other_profile_proceeds_and_cancellation_releases_a_place() {
    let (locks, clock, p, other) = (ProfileLocks::default(), clock(), profile(1), profile(2));
    let acquire = |profile| acquire(&locks, profile, WaitEnd::UntilFree, &clock);
    let first = acquire(&p).await.unwrap();
    let mut cancelled = Box::pin(acquire(&p));
    assert_pending(cancelled.as_mut()).await;
    let mut next = Box::pin(acquire(&p));
    assert_pending(next.as_mut()).await;
    let _other = acquire(&other).await.unwrap();
    drop(cancelled);
    assert_pending(next.as_mut()).await;
    drop(first);
    drop(next.await.unwrap());
    drop(acquire(&p).await.unwrap());
}

#[tokio::test]
async fn one_minute_reports_once_at_ten_seconds_then_returns_busy_at_sixty() {
    let (locks, clock, p) = (ProfileLocks::default(), clock(), profile(1));
    let first = acquire(&locks, &p, WaitEnd::UntilFree, &clock)
        .await
        .unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let capture = lines.clone();
    let mut waiter = Box::pin(ProfileLocks::with_wait_reporter(
        move |line| capture.lock().unwrap().push(line.to_owned()),
        acquire(&locks, &p, WaitEnd::OneMinute, &clock),
    ));
    assert_pending(waiter.as_mut()).await;
    clock.advance(Duration::from_secs(9)).unwrap();
    assert_pending(waiter.as_mut()).await;
    assert!(lines.lock().unwrap().is_empty());
    for seconds in [1, 49] {
        clock.advance(Duration::from_secs(seconds)).unwrap();
        assert_pending(waiter.as_mut()).await;
        assert_eq!(
            lines.lock().unwrap().as_slice(),
            ["Waiting: this account is being updated. Claude"]
        );
    }
    clock.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(
        waiter.await.unwrap_err(),
        BusyAccounts::one(p.label.clone())
    );
    assert_eq!(lines.lock().unwrap().len(), 1);
    drop(first);
    drop(
        acquire(&locks, &p, WaitEnd::OneMinute, &clock)
            .await
            .unwrap(),
    );
}

#[tokio::test]
async fn until_free_still_waits_after_an_hour() {
    let (locks, clock, p) = (ProfileLocks::default(), clock(), profile(1));
    let first = acquire(&locks, &p, WaitEnd::UntilFree, &clock)
        .await
        .unwrap();
    let mut waiter = Box::pin(acquire(&locks, &p, WaitEnd::UntilFree, &clock));
    assert_pending(waiter.as_mut()).await;
    clock.advance(Duration::from_secs(3600)).unwrap();
    assert_pending(waiter.as_mut()).await;
    drop(first);
    drop(waiter.await.unwrap());
}

#[test]
fn generated_profile_orders_exclude_overlap_and_finish_every_caller() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    hegel::Hegel::new(|case| {
        let count = case.draw(gs::integers::<u8>().min_value(1).max_value(5));
        let order: Vec<_> = (0..count).map(|_| case.draw(gs::booleans())).collect();
        runtime.block_on(async {
            let locks = ProfileLocks::default();
            let clock = Arc::new(clock());
            let active = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
            let mut tasks = tokio::task::JoinSet::new();
            for second in order {
                let locks = locks.clone();
                let clock = clock.clone();
                let active = active.clone();
                tasks.spawn(async move {
                    let profile = profile(1 + u8::from(second));
                    let _guard = acquire(&locks, &profile, WaitEnd::UntilFree, &clock)
                        .await
                        .unwrap();
                    let running = &active[usize::from(second)];
                    assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0);
                    tokio::task::yield_now().await;
                    assert_eq!(running.fetch_sub(1, Ordering::SeqCst), 1);
                });
            }
            let mut completed = 0;
            while let Some(result) = tasks.join_next().await {
                result.unwrap();
                completed += 1;
            }
            assert_eq!(completed, count);
        })
    })
    .run();
}
