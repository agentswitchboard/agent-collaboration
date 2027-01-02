use std::time::Duration;

use axum::http::StatusCode;
use switchboard_machine_enrollment::{
    AccessRequest, BindingGeneration, ConditionalWrite, CredentialStore, EnrollmentBinding,
    EnrollmentContext, EnrollmentEnd, InvalidReason, LeaseConfigurationFault, LeaseUnavailable,
    RefreshCredential, SecretValue, StoredEnrollment,
};

use super::scripted_sign_in::{
    ENROLLMENT_ID, INITIAL_REFRESH, ROTATED_ACCESS, ROTATED_REFRESH, Reply, ScriptStore,
    SignInScript, machine_id, organization_id, token_reply,
};

#[tokio::test]
async fn a_success_for_another_enrollment_never_replaces_or_releases_credentials() {
    let mut script = SignInScript::token_responses([Reply::new(
        StatusCode::OK,
        serde_json::json!({
            "access_token": ROTATED_ACCESS, "refresh_token": ROTATED_REFRESH,
            "expires_in": 60, "expires_at": 60,
            "token_type": "Bearer", "scope": "offline_access",
            "machine_client_id": "019a0000-0000-7000-8000-00000000000a"
        })
        .to_string(),
    )])
    .await;
    let (store, binding) = enrolled_store(&script).await;
    let owner = script
        .client
        .refresh_owner(store.clone(), machine_id(), organization_id());

    let expected =
        Err(LeaseConfigurationFault::InvalidAnswer(InvalidReason::WrongEnrollment).into());
    assert_eq!(owner.lease(AccessRequest::Usable).await, expected);
    assert_eq!(store.snapshot(), StoredEnrollment::Active(binding.clone()));
    assert_eq!(owner.lease(AccessRequest::Usable).await, expected);
    script
        .observations
        .try_recv()
        .expect("observed refresh")
        .assert_refresh(INITIAL_REFRESH);
    script.assert_exhausted();
    assert_eq!(
        owner
            .end_enrollment(&binding.key(), EnrollmentEnd::Revoked)
            .await,
        Ok(ConditionalWrite::Applied)
    );
    assert!(
        matches!(store.snapshot(), StoredEnrollment::Ended { key, why: EnrollmentEnd::Revoked, .. } if key == binding.key())
    );
}

pub async fn enrolled_store(script: &SignInScript) -> (ScriptStore, EnrollmentBinding) {
    let context = EnrollmentContext {
        organization_id: organization_id(),
        deployment: script.client.deployment().clone(),
        machine_id: machine_id(),
    };
    let binding = EnrollmentBinding {
        generation: BindingGeneration::from_persisted(1).expect("fixture generation"),
        context,
        credential: RefreshCredential {
            enrollment_id: ENROLLMENT_ID.parse().expect("old enrollment"),
            refresh_token: SecretValue::new(INITIAL_REFRESH.to_owned()).expect("old secret"),
        },
        owner_person_id: None,
    };
    let store = ScriptStore::default();
    assert_eq!(
        store.replace(BindingGeneration::EMPTY, &binding).await,
        Ok(ConditionalWrite::Applied)
    );
    (store, binding)
}

#[tokio::test]
async fn transient_refresh_answers_back_off_without_latching_then_rotate() {
    let mut script = SignInScript::token_responses([
        Reply::new(
            StatusCode::BAD_GATEWAY,
            "<html>bad gateway</html>".to_owned(),
        )
        .after("9"),
        Reply::new(StatusCode::TOO_MANY_REQUESTS, String::new()),
        Reply::chunked(StatusCode::GATEWAY_TIMEOUT, vec!["<p>".repeat(24_000)]),
        Reply::new(StatusCode::INTERNAL_SERVER_ERROR, "oops".to_owned()).after("0"),
        Reply::new(
            StatusCode::NOT_IMPLEMENTED,
            "<html>gateway</html>".to_owned(),
        ),
        Reply::new(StatusCode::HTTP_VERSION_NOT_SUPPORTED, String::new()),
        // A refusal that would end the enrollment under a 400.
        Reply::failure(StatusCode::NETWORK_AUTHENTICATION_REQUIRED, "invalid_grant"),
        token_reply(ROTATED_ACCESS, ROTATED_REFRESH),
    ])
    .await;
    let (store, binding) = enrolled_store(&script).await;
    let owner = script
        .client
        .refresh_owner(store.clone(), machine_id(), organization_id());
    let unreachable = |seconds: Option<u64>| {
        Err(LeaseUnavailable::SignInUnreachable {
            retry_after: seconds.map(Duration::from_secs),
        })
    };

    assert_eq!(
        owner.lease(AccessRequest::Usable).await,
        unreachable(Some(9))
    );
    // The named retry holds the next caller without another request.
    assert_eq!(
        owner.lease(AccessRequest::Usable).await,
        unreachable(Some(9))
    );
    script
        .clock
        .advance(Duration::from_secs(9))
        .expect("named retry");
    // A 429 with no Retry-After, a 70 KiB gateway page, a zero retry and each less common
    // server error leave the next caller free to ask again: nothing latched.
    for expected in [None, None, Some(0), None, None, None] {
        assert_eq!(
            owner.lease(AccessRequest::Usable).await,
            unreachable(expected)
        );
        assert_eq!(store.snapshot(), StoredEnrollment::Active(binding.clone()));
    }
    let lease = owner
        .lease(AccessRequest::Usable)
        .await
        .expect("the next refresh rotates");
    assert_eq!(lease.binding_generation.get(), 2);
    assert!(matches!(
        store.snapshot(),
        StoredEnrollment::Active(rotated)
            if rotated.credential.refresh_token.expose_secret() == ROTATED_REFRESH
    ));
    for _ in 0..8 {
        script
            .observations
            .try_recv()
            .expect("each attempted refresh")
            .assert_refresh(INITIAL_REFRESH);
    }
    script.assert_exhausted();
}

#[tokio::test]
async fn excluded_statuses_and_malformed_grants_latch_for_the_binding() {
    for (reply, reason) in [
        (
            Reply::new(StatusCode::FORBIDDEN, "<html>gateway</html>".to_owned()),
            InvalidReason::UnexpectedStatus,
        ),
        (
            Reply::new(StatusCode::OK, "<html>not a grant</html>".to_owned()),
            InvalidReason::MalformedAnswer,
        ),
    ] {
        let mut script = SignInScript::token_responses([reply]).await;
        let (store, binding) = enrolled_store(&script).await;
        let owner = script
            .client
            .refresh_owner(store.clone(), machine_id(), organization_id());
        let expected = Err(LeaseConfigurationFault::InvalidAnswer(reason).into());
        assert_eq!(owner.lease(AccessRequest::Usable).await, expected);
        // Latched: the same binding refuses again without asking Sign-in.
        assert_eq!(owner.lease(AccessRequest::Usable).await, expected);
        assert_eq!(store.snapshot(), StoredEnrollment::Active(binding));
        script
            .observations
            .try_recv()
            .expect("one refresh")
            .assert_refresh(INITIAL_REFRESH);
        script.assert_exhausted();
    }
}

#[tokio::test]
async fn oversized_rotation_reply_leaves_resolution_to_the_next_refresh() {
    let mut script = SignInScript::token_responses([
        Reply::chunked(StatusCode::OK, vec![" ".repeat(65_537)]),
        Reply::failure(StatusCode::BAD_REQUEST, "invalid_grant"),
    ])
    .await;
    let (store, binding) = enrolled_store(&script).await;
    let owner = script
        .client
        .refresh_owner(store.clone(), machine_id(), organization_id());

    assert_eq!(
        owner.lease(AccessRequest::Usable).await,
        Err(LeaseUnavailable::OversizedRefreshReply)
    );
    assert_eq!(store.snapshot(), StoredEnrollment::Active(binding.clone()));
    assert_eq!(
        owner.lease(AccessRequest::Usable).await,
        Err(LeaseUnavailable::Ended {
            why: EnrollmentEnd::RefreshRefused
        })
    );
    assert!(
        matches!(store.snapshot(), StoredEnrollment::Ended { key, why: EnrollmentEnd::RefreshRefused, .. } if key == binding.key())
    );
    for _ in 0..2 {
        script
            .observations
            .try_recv()
            .expect("each attempted refresh")
            .assert_refresh(INITIAL_REFRESH);
    }
    script.assert_exhausted();
}
