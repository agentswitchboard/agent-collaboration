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
#[tokio::test]
async fn existing_target_restores_old_token_on_every_pre_save_exit() {
    for reason in [
        "confirm", "save", "cancel", "replace", "deadline", "shutdown",
    ] {
        let mut fixture = Fixture::new().await;
        let controls = fixture.controls.clone();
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
        write_token(&controls, id, "previous");
        let mut request = fixture.begin(30);
        request.target_profile_id = Some(String::from(id).try_into().expect("target"));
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
            "deadline" => fixture
                .clock
                .advance(Duration::from_secs(11))
                .expect("deadline"),
            "shutdown" => {}
            _ => panic!("unknown scenario"),
        }
        if matches!(reason, "confirm" | "save") {
            for _ in 0..10000 {
                fixture.pump();
                if !fixture.settlements.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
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
