use super::*;
use switchboard_account_contracts::{
    AccountHealthStateTag, DoorEpoch, ProfilePrincipalStateTag, ProfileRuntimeStateTag,
};

#[tokio::test]
async fn a_new_account_shows_signed_in_at_once_and_is_usable_only_after_its_check() {
    for harness in [Harness::Codex, Harness::Claude, Harness::Antigravity] {
        let ports = Ports::default();
        let (person, mut own) = scope(1);
        own.harness = harness;
        let request = personal_pool(&person, &own);
        let id = add(&ports, &own, 3).await;
        let ctrl = controller(&ports, 0);
        let shown = async || {
            let snapshot = ctrl
                .pool_status_snapshot(&own, &person, None)
                .await
                .unwrap();
            let account = &snapshot.profiles[0];
            (
                account.principal_state_tag.clone(),
                account.health_state_tag,
                account.runtime_state_tag,
                account.ineligibility_reason,
                snapshot.pool.usable_count,
            )
        };
        assert_eq!(shown().await.0, ProfilePrincipalStateTag::Unavailable);

        let profile = ports.load_profile(id).await.unwrap().unwrap();
        ctrl.sign_in_saved(&profile).await;
        assert_eq!(
            shown().await,
            (
                ProfilePrincipalStateTag::Authenticated,
                AccountHealthStateTag::Unknown,
                ProfileRuntimeStateTag::Stopped,
                Some(Reason::QuotaUnavailable),
                0
            )
        );
        assert_eq!(ports.0.probes.load(Ordering::Relaxed), 0);

        // The first check has the last word, whatever the sign-in said.
        ports
            .0
            .runtime_override
            .lock()
            .unwrap()
            .insert(id, (PrincipalHealth::SignedOut, true, None));
        assert!(ctrl.select_for_new_session(&request).await.is_err());
        assert_eq!(shown().await.0, ProfilePrincipalStateTag::SignedOut);
        ports.0.runtime_override.lock().unwrap().clear();
        assert!(ctrl.select_for_new_session(&request).await.is_ok());
        let (login, _, runtime, reason, usable) = shown().await;
        assert_eq!(
            (login, runtime, reason, usable),
            (
                ProfilePrincipalStateTag::Authenticated,
                ProfileRuntimeStateTag::Ready,
                None,
                1
            )
        );
    }
}

#[tokio::test]
async fn a_sign_in_does_not_replace_the_first_check_of_a_live_turn() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let request = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let target = session(&own, "one");
    ports.pin_if_absent(&target, id).await.unwrap();
    let ctrl = controller(&ports, 0);
    let profile = ports.load_profile(id).await.unwrap().unwrap();
    ctrl.sign_in_saved(&profile).await;
    ports
        .0
        .runtime_override
        .lock()
        .unwrap()
        .insert(id, (PrincipalHealth::SignedOut, true, None));
    let refused = ctrl
        .check_live_session_turn_policy(
            &request,
            &target,
            switchboard_account_contracts::PinnedModelLimit::WindowsOnly,
        )
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn concurrent_login_refusals_survive_ten_good_probes_until_one_saved_sign_in() {
    for harness in [Harness::Codex, Harness::Claude, Harness::Antigravity] {
        let ports = Ports::default();
        let (person, mut own) = scope(1);
        own.harness = harness;
        let request = personal_pool(&person, &own);
        let profile_id = add(&ports, &own, 3).await;
        let target = session(&own, "one");
        ports
            .0
            .session_harnesses
            .lock()
            .unwrap()
            .insert(target.clone(), harness);
        ports.pin_if_absent(&target, profile_id).await.unwrap();
        let ctrl = controller(&ports, 0);
        let epoch = DoorEpoch::initial().next().unwrap();
        ctrl.door_ready(profile_id, epoch);
        let initial = ctrl.sign_in_count(profile_id);
        assert_eq!(
            ctrl.login_refused(profile_id, DoorEpoch::initial(), initial)
                .await
                .unwrap(),
            None
        );
        let (first, second) = tokio::join!(
            ctrl.login_refused(profile_id, epoch, initial),
            ctrl.login_refused(profile_id, epoch, initial)
        );
        let explanation = first.unwrap().unwrap();
        assert_eq!(Some(explanation.clone()), second.unwrap());
        assert!(explanation.contains("sign in again") && explanation.contains("account \"3\""));
        assert!(!explanation.contains("quota") && !explanation.contains("unavailable"));
        for _ in 0..10 {
            let Err(ControllerError::Selection(reason)) =
                ctrl.select_for_new_session(&request).await
            else {
                panic!("refused profile selected")
            };
            assert!(matches!(reason, SelectionError::NoneAvailable(_)));
            assert!(
                crate::format_human_exhaustion_refusal(&own, &reason).contains("sign in again")
            );
        }
        let Err(error) = ctrl.acquire_pinned_session(&request, &target, true).await else {
            panic!("refused profile loaded")
        };
        assert_eq!(error.to_string(), explanation);
        assert_eq!(
            ctrl.check_live_session_turn_policy(
                &request,
                &target,
                switchboard_account_contracts::PinnedModelLimit::WindowsOnly
            )
            .await
            .unwrap_err()
            .to_string(),
            explanation
        );
        let snapshot = ctrl
            .pool_status_snapshot(&own, &person, None)
            .await
            .unwrap();
        assert_eq!(
            snapshot.profiles[0].principal_state_tag,
            ProfilePrincipalStateTag::ReauthRequired
        );
        let profile = ports.load_profile(profile_id).await.unwrap().unwrap();
        ctrl.sign_in_saved(&profile).await;
        assert_eq!(
            ctrl.pool_status_snapshot(&own, &person, None)
                .await
                .unwrap()
                .profiles[0]
                .principal_state_tag,
            ProfilePrincipalStateTag::Authenticated
        );
        assert_eq!(
            ctrl.login_refused(profile_id, epoch, initial)
                .await
                .unwrap(),
            None
        );
        assert!(ctrl.select_for_new_session(&request).await.is_ok());
        let current = ctrl.sign_in_count(profile_id);
        assert_eq!(current, initial + 1);
        assert_eq!(
            ctrl.login_refused(profile_id, epoch, current)
                .await
                .unwrap(),
            Some(explanation)
        );
        assert!(
            matches!(ports.0.events.lock().unwrap().as_slice(),[Event::AccountNeedsSignIn{profile_id:id,reason:Reason::ReauthRequired,..},Event::AccountSignedIn{profile_id:recovered,..}, Event::AccountNeedsSignIn{profile_id:again,..}] if *id==profile_id && *recovered==profile_id && *again==profile_id)
        );
    }
}

#[test]
fn account_refusals_hide_sensitive_labels_and_offer_a_nonterminal_action() {
    for label in [
        "fixture@example.invalid",
        "sk-test-fixture",
        "019abcde-f001-7a23-8b45-6789abcdef21",
    ] {
        let message = crate::account_refusal(
            &label.to_owned().try_into().unwrap(),
            Reason::ReauthRequired,
            None,
            None,
            true,
        );
        assert!(!message.contains(label));
        assert!(
            message.contains("Machines")
                && message.contains("Harnesses & accounts")
                && message.contains("The session stays with it.")
        );
    }
}

#[tokio::test]
async fn signed_out_and_transient_status_failures_never_start_an_episode_or_login_event() {
    let ports = Ports::default();
    let (person, own) = scope(1);
    let request = personal_pool(&person, &own);
    let id = add(&ports, &own, 1).await;
    let ctrl = controller(&ports, 0);
    for (principal, reason) in [
        (PrincipalHealth::SignedOut, Reason::SignedOut),
        (PrincipalHealth::Unavailable, Reason::AuthUnavailable),
    ] {
        ports
            .0
            .runtime_override
            .lock()
            .unwrap()
            .insert(id, (principal, true, None));
        let Err(ControllerError::Selection(SelectionError::NoneAvailable(details))) =
            ctrl.select_for_new_session(&request).await
        else {
            panic!("unavailable profile selected")
        };
        assert_eq!(details.per_profile_reasons.get(&id), Some(&reason));
    }
    ports.0.runtime_override.lock().unwrap().clear();
    assert!(ctrl.select_for_new_session(&request).await.is_ok());
    assert!(ports.0.events.lock().unwrap().is_empty());
}
