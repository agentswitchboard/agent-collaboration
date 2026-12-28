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
    let Some(claude_account_adapter::RuntimeState::Ready { epoch }) =
        accounts.claude_door_state(profile.profile_id).unwrap()
    else {
        panic!("the boot worker never confirmed its epoch");
    };
    let (_, session) = create_claude_session(&boot).await;
    // The ordinary create pinned the session to the boot worker's profile and made
    // it dispatchable on that worker's epoch.
    let id = profile.profile_id;
    assert_eq!(accounts.pinned_profile_for_test(&session).await, Some(id));
    accounts
        .validate_claude_prompt_dispatch(&session, id, epoch)
        .unwrap();
    let scope = claude_scope(&boot, &owner());
    let owner = owner();
    let active = [session.clone()];
    let request = PoolRequest {
        scope: &scope,
        requester: &owner,
        limit_id: None,
        active_sessions: &active,
    };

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
            .restore_pinned_claude_session(&request, &session)
            .await
            .is_err(),
        "a restore inside the crash backoff"
    );
    boot.clock.advance(Duration::from_secs(1)).unwrap();
    let (restored, next, _guard) = accounts
        .restore_pinned_claude_session(&request, &session)
        .await
        .unwrap();
    assert_eq!(restored, id);
    assert!(next.epoch > epoch);
    assert_eq!(
        next.mode,
        LaunchMode::RestorePinned {
            session: session.clone()
        }
    );
    boot.runtime.shutdown().await.unwrap();
}
