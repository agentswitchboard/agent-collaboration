use super::*;
use switchboard_credential_custody::{
    CoreDataKeyCustody, DataKeyCreation, HarnessToken, HarnessTokenContext, HarnessTokenSealer,
};

fn token_slot(
    controls: &Controls,
    id: AccountProfileId,
) -> (HarnessTokenSealer, HarnessTokenContext) {
    let key = CoreDataKeyCustody::new(
        controls.backend.as_ref(),
        CustodyStoreId::new_v7_from(1, [8; 10]),
    )
    .load(DataKeyCreation::MayCreate)
    .expect("data key");
    (
        HarnessTokenSealer::from_key(key),
        HarnessTokenContext::new(id, "claude", "setup-token", 1).expect("slot"),
    )
}
pub(super) fn write_token(controls: &Controls, id: AccountProfileId, token: &str) {
    let (sealer, context) = token_slot(controls, id);
    sealer
        .store_sealed_token(
            controls.backend.as_ref(),
            &context,
            &HarnessToken::copy_from(token).expect("token"),
        )
        .expect("seal");
}
fn assert_token(controls: &Controls, id: AccountProfileId, expected: &str) {
    let (sealer, context) = token_slot(controls, id);
    let token = sealer
        .load_sealed_token(controls.backend.as_ref(), &context)
        .expect("open")
        .expect("present");
    assert!(token.expose_secret() == expected);
}
/// A saved account whose sealed token is "previous", and a new sign-in for it.
async fn existing_target() -> (Fixture, AccountProfileId, BeginMachineOnboarding) {
    let fixture = Fixture::new().await;
    let id = AccountProfileId::new_v7(1, [5; 10]);
    let profile = AccountProfile {
        profile_id: id,
        label: "existing".to_owned().try_into().expect("label"),
        harness: AccountHarnessKind::Claude,
        owner_person_id: ID.parse().expect("owner"),
        auth_method: HarnessAuthMethod::SetupToken,
        local_principal_digest: None,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [7; 10])),
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    fixture
        .account
        .0
        .accounts
        .store()
        .save_profile(&profile)
        .await
        .expect("existing profile");
    write_token(&fixture.controls, id, "previous");
    let mut request = fixture.begin(30);
    request.target_profile_id = Some(String::from(id).try_into().expect("target"));
    (fixture, id, request)
}

#[tokio::test]
async fn no_clock_ends_a_check_after_the_code_was_sent_and_the_new_token_stays() {
    let (mut fixture, id, mut request) = existing_target().await;
    request.expires_at_ms =
        crate::wire_mapping::time(fixture.account.0.now() + 900_000).expect("fifteen minutes");
    let challenge = fixture.start_request(request).await;
    assert!(matches!(
        fixture.send_code(&challenge).await,
        SubmitMachineOnboardingEnvelopeReply::Accepted {}
    ));
    fixture.controls.sealed.notified().await;

    fixture.advance(901);
    tokio::task::yield_now().await;
    fixture.pump();
    assert!(fixture.settlements.is_empty());
    assert_token(&fixture.controls, id, "replacement");

    fixture.controls.release.notify_one();
    fixture
        .drive_until(|f| f.settlements.contains(&challenge.ceremony_id))
        .await;
    assert!(matches!(
        fixture.outcomes.get(&challenge.ceremony_id),
        Some(OnboardingSettlementWire::Completed { .. })
    ));
    assert_token(&fixture.controls, id, "replacement");
    fixture.stop().await;
}

#[tokio::test]
async fn time_that_runs_out_before_a_code_never_touches_the_old_token() {
    let (mut fixture, id, request) = existing_target().await;
    fixture.start_request(request).await;

    fixture.advance(11);
    // The sign-in leaves the book when its task has ended.
    fixture.drive_until(|f| f.active().is_none()).await;

    assert_token(&fixture.controls, id, "previous");
    // The program seals a token only after it has a code, and says so first.
    tokio::select! {
        biased;
        () = fixture.controls.sealed.notified() => panic!("a new token was sealed"),
        () = std::future::ready(()) => {}
    }
    assert!(fixture.settlements.is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn existing_target_restores_old_token_on_every_pre_save_exit() {
    for reason in ["confirm", "save", "cancel", "replace", "shutdown"] {
        let (mut fixture, id, mut request) = existing_target().await;
        let controls = fixture.controls.clone();
        let challenge = fixture.start_request(request.clone()).await;
        let envelope = test_support::answer(&fixture.public, &challenge.challenge, "one-use")
            .expect("seal")
            .expect("envelope");
        controls.failed.store(reason == "confirm", Ordering::SeqCst);
        assert!(matches!(
            fixture
                .account
                .submit(
                    fixture.target(),
                    SubmitMachineOnboardingEnvelope { envelope }
                )
                .await,
            Ok(SubmitMachineOnboardingEnvelopeReply::Accepted {})
        ));
        controls.sealed.notified().await;
        if reason != "confirm" {
            assert_token(&controls, id, "replacement");
        }
        match reason {
            "confirm" => {}
            "save" => {
                // Another write wins the store's update-time fence.
                fixture
                    .account
                    .0
                    .accounts
                    .store()
                    .set_credit_usage_policy(
                        id,
                        CreditUsagePolicy::Allow,
                        fixture.account.0.now() + 100,
                    )
                    .await
                    .expect("later update");
                controls.release.notify_one();
            }
            "cancel" => assert!(matches!(
                fixture
                    .account
                    .cancel(
                        fixture.target(),
                        CancelMachineOnboarding {
                            ceremony_id: request.ceremony_id
                        }
                    )
                    .await,
                Ok(CancelMachineOnboardingReply::Accepted {})
            )),
            "replace" => {
                request.ceremony_id = fixture.begin(31).ceremony_id;
                fixture.start_request(request).await;
                assert_token(&controls, id, "previous");
            }
            "shutdown" => {}
            _ => panic!("unknown scenario"),
        }
        if matches!(reason, "confirm" | "save") {
            while fixture.settlements.is_empty() {
                fixture.call_waiting().await;
                fixture.pump();
            }
            assert_eq!(fixture.settlements.len(), 1, "{reason}");
        }
        fixture.stop().await;
        assert_token(&controls, id, "previous");
        assert!(
            !controls
                .discarded
                .lock()
                .expect("discard map")
                .contains(&id)
        );
    }
}
