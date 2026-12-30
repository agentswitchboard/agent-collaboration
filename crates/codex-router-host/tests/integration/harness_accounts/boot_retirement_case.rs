use super::*;
/// When the boot worker retires, its confirmed epoch ends: the account door turns
/// unhealthy, a session confirmed on that epoch can no longer dispatch, and it
/// comes back only by restoring onto its pin once the backoff has passed.
#[tokio::test]
async fn retiring_the_boot_worker_invalidates_its_confirmed_epoch() {
    let profile = claude_profile(3, owner());
    let boot = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::RejectsUsage,
    )
    .await;
    assert!(boot.available);
    let accounts = boot.runtime.harness_accounts().unwrap();
    let (_, session) = create_claude_session(&boot).await;
    let Some(claude_account_adapter::RuntimeState::Ready { epoch }) =
        accounts.claude_door_state(profile.profile_id).unwrap()
    else {
        panic!("the boot worker never confirmed its epoch");
    };
    // The ordinary create pinned the session to the boot worker's profile and made
    // it dispatchable on that worker's epoch.
    let id = profile.profile_id;
    assert_eq!(accounts.pinned_profile_for_test(&session).await, Some(id));
    accounts
        .validate_claude_prompt_dispatch(&session, id, epoch)
        .unwrap();
    let owner = owner();
    // Stop the worker while the Host can still publish its retirement.
    boot.runtime
        .provider_supervisor_for_test()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    wait_for_account_state(
        "the Host to publish the Claude worker's retirement",
        async || claude_endpoint_retired(&boot).await,
    )
    .await;
    assert!(matches!(
        accounts.claude_door_state(id).unwrap(),
        Some(claude_account_adapter::RuntimeState::Unhealthy { last_epoch, .. }) if last_epoch == epoch
    ));
    assert!(
        accounts
            .validate_claude_prompt_dispatch(&session, id, epoch)
            .is_err()
    );
    assert!(
        accounts
            .prepare_claude_worker_launch(&owner, id)
            .await
            .is_err(),
        "a restore inside the crash backoff"
    );
    boot.clock.advance(Duration::from_secs(1)).unwrap();
    let next = accounts
        .prepare_claude_worker_launch(&owner, id)
        .await
        .unwrap();
    assert_eq!(accounts.pinned_profile_for_test(&session).await, Some(id));
    assert_eq!(next.profile_id, id);
    assert!(next.epoch > epoch);
    boot.runtime.shutdown().await.unwrap();
}
