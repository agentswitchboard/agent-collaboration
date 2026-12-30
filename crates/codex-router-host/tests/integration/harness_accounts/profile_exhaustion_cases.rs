use super::*;
use router_clock::RuntimeClock as _;
#[tokio::test]
async fn a_rate_limit_report_held_past_ten_thousand_yields_still_blocks_the_profile() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::HoldsUsageReport,
    )
    .await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (target, session) = create_claude_session(&boot).await;
    let receipt = boot.root.join(HELD_REPORT);
    let blocked = || {
        accounts
            .controller()
            .quota_health(profile.profile_id)
            .unwrap()
            .is_some_and(|health| health.ordinary_usage_allowed == Some(false))
    };

    // The prompt itself waits for the worker's reply. Drive it alongside the release.
    let ((), blocked_at_return) = tokio::join!(prompt_claude(&boot, &target), async {
        wait_for_account_state("the worker to hold the rate-limit report", async || {
            receipt.exists()
        })
        .await;
        assert_eq!(turns_under(&boot, &profile), [session.session_id.as_str()]);
        // Poll the waiter first on every turn. The old helper returns before
        // release on the poll that finishes the last yield. Snapshot it there.
        let (observed, ()) = tokio::join!(
            biased;
            async {
                wait_until_blocked(accounts, profile.profile_id).await;
                blocked()
            },
            async {
                for _ in 0..10_000 {
                    tokio::task::yield_now().await;
                }
                assert!(!blocked(), "the held report reached the controller early");
                node_test_fixture::release_fixture(&receipt, ".release").unwrap();
            }
        );
        observed
    });
    boot.runtime.shutdown().await.unwrap();
    assert!(
        blocked_at_return,
        "the wait ended before the worker's rate-limit report reached the controller"
    );
}

/// Ordinary creates pick the worker by account: after a live rejection on the
/// first profile, the next session is created on the second profile's own worker
/// and runs its turns under that profile's configuration, the first session keeps
/// running under its pin, and from the reset a new session runs under the first
/// profile again. Nothing here selects, pins or reports a rate limit by hand.
#[tokio::test]
async fn ordinary_creates_fail_over_to_another_profiles_worker_and_return_at_the_reset() {
    let first = claude_profile(3, owner());
    let mut second = claude_profile(4, owner());
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    let boot = boot(
        true,
        &[first.clone(), second.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let controller = accounts.controller();
    // Only the first profile is eligible for the first session.
    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let (one_target, one) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&one).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &one_target, &first).await;
    wait_until_blocked(accounts, first.profile_id).await;

    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Enabled)
        .await
        .unwrap();
    let (two_target, two) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&two).await,
        Some(second.profile_id)
    );
    prompt_and_wait(&boot, &two_target, &second).await;
    assert!(!turns_under(&boot, &first).contains(&String::from(two_target.session_id.clone())));

    // The first session never moves: its next turn still runs under its own profile.
    assert_eq!(
        accounts.pinned_profile_for_test(&one).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &one_target, &first).await;
    assert!(!turns_under(&boot, &second).contains(&String::from(one_target.session_id.clone())));

    // From the reset instant the first profile serves new sessions again.
    let reset_ms = RATE_LIMIT_RESET_SECONDS * 1000;
    let now_ms = boot.clock.utc_now().timestamp_millis();
    boot.clock
        .advance(Duration::from_millis(
            u64::try_from(reset_ms - now_ms).unwrap(),
        ))
        .unwrap();
    controller
        .set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let (three_target, three) = create_claude_session(&boot).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&three).await,
        Some(first.profile_id)
    );
    prompt_and_wait(&boot, &three_target, &first).await;
    boot.runtime.shutdown().await.unwrap();
}

/// One line of the usage agent's `prompts` file.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct GivenPrompt {
    session_id: String,
    text: String,
}

/// The prompts a session was given on its profile's own worker, in order.
pub(in super::super) fn prompts_to(
    boot: &Boot,
    profile: &AccountProfile,
    target: &collaboration_protocol::SessionRef,
) -> Vec<String> {
    let prompts = boot
        .root
        .join("accounts/claude")
        .join(String::from(profile.profile_id))
        .join("config/prompts");
    let session = String::from(target.session_id.clone());
    std::fs::read_to_string(prompts)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<GivenPrompt>(line).unwrap())
        .filter(|given| given.session_id == session)
        .map(|given| given.text)
        .collect()
}

/// The whole live path, nothing called by hand: real workers report rejections over
/// ACP, the hub and the usage feed carry them to the controller, and the Host's own
/// notice bridge prompts the delegate's parent, itself a live managed session. The
/// delegate's profile runs out first, while the parent's still serves; the parent's
/// running out exhausts the pool, and the parent is told once however often the
/// delegate is rejected again.
#[tokio::test]
async fn live_rejections_prompt_the_delegates_parent_once_when_the_pool_runs_out() {
    let delegate_profile = claude_profile(3, owner());
    let mut parent_profile = claude_profile(4, owner());
    parent_profile.created_at_ms = 2;
    parent_profile.updated_at_ms = 2;
    let boot = boot(
        true,
        &[delegate_profile.clone(), parent_profile.clone()],
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let controller = accounts.controller();
    let set_status = async |profile: &AccountProfile, status| {
        controller
            .set_admin_status(profile.profile_id, status)
            .await
            .unwrap();
    };
    set_status(&delegate_profile, ProfileAdminStatus::Disabled).await;
    let (parent_target, parent) = create_claude_session(&boot).await;
    set_status(&delegate_profile, ProfileAdminStatus::Enabled).await;
    set_status(&parent_profile, ProfileAdminStatus::Disabled).await;
    let (delegate_target, delegate) = create_claude_session_by(
        &boot,
        collaboration_protocol::ProviderIdentity::Session(parent_target.clone()),
    )
    .await;
    set_status(&parent_profile, ProfileAdminStatus::Enabled).await;
    assert_eq!(
        accounts.pinned_profile_for_test(&parent).await,
        Some(parent_profile.profile_id)
    );
    assert_eq!(
        accounts.pinned_profile_for_test(&delegate).await,
        Some(delegate_profile.profile_id)
    );

    prompt_and_wait(&boot, &delegate_target, &delegate_profile).await;
    wait_until_blocked(accounts, delegate_profile.profile_id).await;
    assert!(
        prompts_to(&boot, &parent_profile, &parent_target).is_empty(),
        "the parent was told while its own profile still served"
    );

    prompt_claude(&boot, &parent_target).await;
    let mut told = Vec::new();
    wait_for_account_state("the parent's prompt and exhaustion notice", async || {
        told = prompts_to(&boot, &parent_profile, &parent_target);
        told.len() >= 2
    })
    .await;
    let [asked, notice]: &[String; 2] = told.as_slice().try_into().unwrap();
    assert_eq!(asked, "go");
    assert!(
        notice.starts_with("All accounts exhausted")
            && notice.contains(&format!(
                "earliest_reset_at_ms={}",
                RATE_LIMIT_RESET_SECONDS * 1000
            )),
        "{notice}"
    );

    // Only the delegate reports against its profile, so an observation stamped with
    // each new instant proves that repeat went through the feed to the controller.
    for _ in 0..2 {
        boot.clock.advance(Duration::from_millis(1)).unwrap();
        let now_ms = boot.clock.utc_now().timestamp_millis();
        prompt_and_wait(&boot, &delegate_target, &delegate_profile).await;
        wait_for_account_state(
            "the delegate's repeated rejection at the new observation time",
            async || {
                controller
                    .quota_health(delegate_profile.profile_id)
                    .unwrap()
                    .is_some_and(|health| health.observed_at_ms == now_ms)
            },
        )
        .await;
    }
    assert_eq!(prompts_to(&boot, &parent_profile, &parent_target), told);
    boot.runtime.shutdown().await.unwrap();
}
