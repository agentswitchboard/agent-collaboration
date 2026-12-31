use std::time::Duration;

use super::{
    DecodeAnswerError, InvalidReason, PollAnswer, RefreshAnswer, SignInFailure,
    decode_device_authorization, decode_poll, decode_refresh, decode_start_failure,
};

const DEVICE: &[u8] = br#"{
  "device_code":"private-device-code",
  "user_code":"MACH-TEST",
  "verification_uri":"https://signin.example/device",
  "verification_uri_complete":"https://signin.example/device?user_code=MACH-TEST",
  "expires_in":600,
  "interval":5
}"#;
const GRANT: &str = r#"{
  "access_token":"opaque-access-token-not-jwt",
  "refresh_token":"private-refresh-token",
  "expires_in":3600,
  "expires_at":1795382400,
  "token_type":"Bearer",
  "scope":"offline_access",
  "machine_client_id":"019a0000-0000-7000-8000-000000000002"
}"#;

#[test]
fn device_start_reads_only_the_contract_fields() {
    let device = decode_device_authorization(DEVICE).expect("valid sign-in response");
    assert_eq!(device.instructions.user_code, "MACH-TEST");
    assert_eq!(
        device.instructions.verification_link.as_str(),
        "https://signin.example/device?user_code=MACH-TEST"
    );
    assert_eq!(
        (device.expires_in, device.interval),
        (Duration::from_secs(600), Duration::from_secs(5))
    );
    let leaked = br#"{
      "device_code":"private-device-code",
      "user_code":"private-device-code",
      "verification_uri":"https://signin.example/device",
      "verification_uri_complete":"https://signin.example/device?user_code=private-device-code",
      "expires_in":600,
      "interval":5
    }"#;
    assert!(matches!(
        decode_device_authorization(leaked),
        Err(DecodeAnswerError::Malformed)
    ));
}

#[test]
fn poll_decodes_every_answer_and_rejects_unknown_error() {
    assert!(matches!(
        decode_poll(400, None, br#"{"error":"authorization_pending"}"#),
        PollAnswer::Pending
    ));
    assert!(matches!(
        decode_poll(400, None, br#"{"error":"slow_down"}"#),
        PollAnswer::SlowDown
    ));
    assert!(matches!(
        decode_poll(400, None, br#"{"error":"access_denied"}"#),
        PollAnswer::Denied
    ));
    assert!(matches!(
        decode_poll(400, None, br#"{"error":"expired_token"}"#),
        PollAnswer::Expired
    ));
    for (body, expected) in [
        (
            r#"{"error":"invalid_grant","reason":"spent"}"#,
            InvalidReason::GrantRefused,
        ),
        (
            r#"{"error":"invalid_client"}"#,
            InvalidReason::InvalidClient,
        ),
        (
            r#"{"error":"invalid_request"}"#,
            InvalidReason::InvalidRequest,
        ),
        (r#"{"error":"new_error"}"#, InvalidReason::UnknownError),
    ] {
        let PollAnswer::Invalid { reason } = decode_poll(400, None, body.as_bytes()) else {
            panic!("expected invalid for {body}");
        };
        assert_eq!(reason, expected);
    }
    let retry = Duration::from_secs(11);
    assert!(matches!(
        decode_poll(503, Some(retry), br#"{"error":"temporarily_unavailable"}"#),
        PollAnswer::Unavailable { retry_after: Some(delay) } if delay == retry
    ));
    assert!(matches!(
        decode_poll(429, Some(retry), b""),
        PollAnswer::Unavailable { retry_after: Some(delay) } if delay == retry
    ));
}

#[test]
fn token_grant_trusts_the_body_and_keeps_it_closed() {
    let PollAnswer::Enrolled(grant) = decode_poll(200, None, GRANT.as_bytes()) else {
        panic!("expected a valid grant");
    };
    assert_eq!(
        grant.access_token.expose_secret(),
        "opaque-access-token-not-jwt"
    );
    assert_eq!(
        grant.credential.refresh_token.expose_secret(),
        "private-refresh-token"
    );
    assert_eq!(
        grant.credential.enrollment_id.to_string(),
        "019a0000-0000-7000-8000-000000000002"
    );

    let extra = GRANT.replacen('{', r#"{"extra":"unexpected","#, 1);
    assert!(matches!(
        decode_poll(200, None, extra.as_bytes()),
        PollAnswer::Invalid {
            reason: InvalidReason::MalformedAnswer
        }
    ));
}

/// `initiative/D135`: an enrollment grant and a refresh rotation each carry the person the
/// access token's `sub` names; an opaque token still enrolls, naming no one.
#[test]
fn a_grant_carries_the_person_its_access_token_names() {
    use crate::access_token_subject::encode_base64url_for_test as encode;

    let PollAnswer::Enrolled(opaque) = decode_poll(200, None, GRANT.as_bytes()) else {
        panic!("an opaque access token still enrolls");
    };
    assert_eq!(opaque.owner_person_id, None);

    let person = "019a0000-0000-7000-8000-0000000000b7";
    let claims = encode(format!(r#"{{"sub":"{person}","aud":"machine"}}"#).as_bytes());
    let jwt = format!("eyJhbGciOiJFZERTQSJ9.{claims}.c2lnbmF0dXJl");
    let named = GRANT.replacen("opaque-access-token-not-jwt", &jwt, 1);
    let PollAnswer::Enrolled(enrolled) = decode_poll(200, None, named.as_bytes()) else {
        panic!("a JWT access token enrolls");
    };
    assert_eq!(
        enrolled.owner_person_id,
        Some(person.parse().expect("person"))
    );
    let RefreshAnswer::Rotated(rotated) = decode_refresh(200, None, named.as_bytes()) else {
        panic!("a JWT access token rotates");
    };
    assert_eq!(
        rotated.owner_person_id,
        Some(person.parse().expect("person"))
    );
}

#[test]
fn refresh_and_start_classify_their_own_failures() {
    assert!(matches!(
        decode_refresh(200, None, GRANT.as_bytes()),
        RefreshAnswer::Rotated(_)
    ));
    assert!(matches!(
        decode_refresh(400, None, br#"{"error":"invalid_grant"}"#),
        RefreshAnswer::Refused {
            reason: InvalidReason::GrantRefused
        }
    ));
    assert!(matches!(
        decode_refresh(503, None, br#"{"error":"temporarily_unavailable"}"#),
        RefreshAnswer::Unavailable { retry_after: None }
    ));
    assert_eq!(
        decode_start_failure(400, None, br#"{"error":"invalid_request"}"#),
        SignInFailure::Invalid {
            reason: InvalidReason::InvalidRequest
        }
    );
}

/// The statuses that never end an enrollment, written out independently of the decoder's own.
fn transient_statuses() -> impl Iterator<Item = u16> {
    std::iter::once(429).chain(500..=599)
}

fn transient_bodies() -> Vec<Vec<u8>> {
    vec![
        Vec::new(),
        b"<html><body><h1>502 Bad Gateway</h1></body></html>".to_vec(),
        b"upstream connect error or disconnect/reset before headers".to_vec(),
        br#"{"error":"temporarily_unavailable"}"#.to_vec(),
        // A JSON refusal that would retire the enrollment under a 400.
        br#"{"error":"invalid_grant"}"#.to_vec(),
        br#"{"error":"temporarily_unavailable","extra":"field"}"#.to_vec(),
        "<p>busy</p>".repeat(7 * 1024).into_bytes(),
    ]
}

#[test]
fn transient_statuses_are_unavailable_whatever_the_body_carries() {
    for status in transient_statuses() {
        for body in transient_bodies() {
            for retry in [None, Some(Duration::from_secs(17))] {
                assert!(
                    matches!(
                        decode_poll(status, retry, &body),
                        PollAnswer::Unavailable { retry_after } if retry_after == retry
                    ),
                    "poll {status} {retry:?} body of {} bytes",
                    body.len()
                );
                assert!(
                    matches!(
                        decode_refresh(status, retry, &body),
                        RefreshAnswer::Unavailable { retry_after } if retry_after == retry
                    ),
                    "refresh {status} {retry:?}"
                );
                assert_eq!(
                    decode_start_failure(status, retry, &body),
                    SignInFailure::Unavailable { retry_after: retry },
                    "start {status} {retry:?}"
                );
            }
        }
    }
}

#[test]
fn refusals_malformed_grants_and_excluded_statuses_stay_terminal() {
    let retry = Some(Duration::from_secs(5));
    for (body, reason) in [
        (r#"{"error":"invalid_grant"}"#, InvalidReason::GrantRefused),
        (
            r#"{"error":"invalid_client"}"#,
            InvalidReason::InvalidClient,
        ),
    ] {
        assert!(matches!(
            decode_poll(400, retry, body.as_bytes()),
            PollAnswer::Invalid { reason: found } if found == reason
        ));
        assert!(matches!(
            decode_refresh(400, retry, body.as_bytes()),
            RefreshAnswer::Refused { reason: found } if found == reason
        ));
        assert_eq!(
            decode_start_failure(400, retry, body.as_bytes()),
            SignInFailure::Invalid { reason }
        );
    }
    assert!(matches!(
        decode_refresh(200, retry, b"<html>not a grant</html>"),
        RefreshAnswer::Refused {
            reason: InvalidReason::MalformedAnswer
        }
    ));
    for status in [401, 403, 404, 408, 302, 428, 430, 499, 600] {
        for body in [
            &br#"{"error":"temporarily_unavailable"}"#[..],
            b"<html>gateway</html>",
            b"",
        ] {
            assert!(
                matches!(
                    decode_poll(status, retry, body),
                    PollAnswer::Invalid {
                        reason: InvalidReason::UnexpectedStatus
                    }
                ),
                "poll {status}"
            );
            assert!(
                matches!(
                    decode_refresh(status, retry, body),
                    RefreshAnswer::Refused {
                        reason: InvalidReason::UnexpectedStatus
                    }
                ),
                "refresh {status}"
            );
            assert_eq!(
                decode_start_failure(status, retry, body),
                SignInFailure::Invalid {
                    reason: InvalidReason::UnexpectedStatus
                },
                "start {status}"
            );
        }
    }
}

/// What the generated campaign actually drew, counted across every case.
#[derive(Debug, Default)]
struct GeneratedReach {
    rate_limited: usize,
    server_error: usize,
    non_transient: usize,
    retry_named: usize,
    retry_absent: usize,
}

/// Unseeded: every run explores new inputs, and the reach asserted below must
/// hold for any of them.
const CAMPAIGN_CASES: u64 = 300;

#[test]
fn generated_statuses_are_unavailable_exactly_for_the_transient_set() {
    // Act
    let mut reach = GeneratedReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| check_generated_status(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
        .run();

    // Assert: the campaign reached both kinds of transient status, a non-transient
    // status, and both a named and an absent `Retry-After`.
    eprintln!("generated decoder reach: {reach:?}");
    assert!(reach.rate_limited > 0, "{reach:?}");
    assert!(reach.server_error > 0, "{reach:?}");
    assert!(reach.non_transient > 0, "{reach:?}");
    assert!(reach.retry_named > 0, "{reach:?}");
    assert!(reach.retry_absent > 0, "{reach:?}");
}

fn check_generated_status(case: &hegel::TestCase, reach: &mut GeneratedReach) {
    use hegel::generators as gs;

    // A third each: the rate limit, any server error, and any status at all.
    let status = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => 429,
        1 => case.draw(gs::integers::<u16>().min_value(500).max_value(599)),
        _ => case.draw(gs::integers::<u16>().min_value(100).max_value(599)),
    };
    let body = case.draw(gs::vecs(gs::integers::<u8>()).max_size(512));
    let retry = case
        .draw(gs::booleans())
        .then(|| Duration::from_secs(case.draw(gs::integers::<u64>().max_value(86_400))));
    let expected = transient_statuses().any(|transient| transient == status);

    // A transient status is unavailable with exactly the named delay; any other
    // status is never unavailable, whatever delay it would carry.
    let poll = decode_poll(status, retry, &body);
    let refresh = decode_refresh(status, retry, &body);
    let start = decode_start_failure(status, retry, &body);
    if expected {
        assert!(
            matches!(poll, PollAnswer::Unavailable { retry_after } if retry_after == retry),
            "poll {status}: {poll:?}"
        );
        assert!(
            matches!(refresh, RefreshAnswer::Unavailable { retry_after } if retry_after == retry),
            "refresh {status}: {refresh:?}"
        );
        assert_eq!(
            start,
            SignInFailure::Unavailable { retry_after: retry },
            "start {status}"
        );
    } else {
        assert!(
            !matches!(poll, PollAnswer::Unavailable { .. }),
            "poll {status}: {poll:?}"
        );
        assert!(
            !matches!(refresh, RefreshAnswer::Unavailable { .. }),
            "refresh {status}: {refresh:?}"
        );
        assert!(
            !matches!(start, SignInFailure::Unavailable { .. }),
            "start {status}: {start:?}"
        );
    }

    // Counted last, so that a case whose checks failed proves no reach.
    match status {
        429 => reach.rate_limited += 1,
        500.. => reach.server_error += 1,
        _ => reach.non_transient += 1,
    }
    if retry.is_some() {
        reach.retry_named += 1;
    } else {
        reach.retry_absent += 1;
    }
}

#[test]
fn positional_arrays_are_rejected_at_every_response_object() {
    let discovery = br#"["019a0000-0000-7000-8000-000000000001","https://central.example/{organization_id}/link"]"#;
    assert!(matches!(
        crate::decode_discovery(discovery),
        Err(DecodeAnswerError::Malformed)
    ));
    let start = br#"["private-code","USER","https://signin.example/device","https://signin.example/device?user_code=USER",600,5]"#;
    assert!(matches!(
        decode_device_authorization(start),
        Err(DecodeAnswerError::Malformed)
    ));
    assert!(matches!(
        decode_poll(400, None, br#"["authorization_pending"]"#),
        PollAnswer::Invalid {
            reason: InvalidReason::MalformedAnswer
        }
    ));

    let envelope: serde_json::Value = serde_json::from_str(GRANT).expect("literal grant");
    let token_array = serde_json::json!([
        envelope["access_token"],
        envelope["refresh_token"],
        envelope["expires_in"],
        envelope["expires_at"],
        envelope["token_type"],
        envelope["scope"],
        envelope["machine_client_id"]
    ]);
    assert!(matches!(
        decode_poll(200, None, token_array.to_string().as_bytes()),
        PollAnswer::Invalid {
            reason: InvalidReason::MalformedAnswer
        }
    ));
}

#[test]
fn timestamps_reasons_and_access_lifetime_are_checked_before_use() {
    let mut grant: serde_json::Value = serde_json::from_str(GRANT).expect("literal grant");
    grant["expires_at"] = serde_json::json!("2026-11-22T12:00:00Z");
    assert!(matches!(
        decode_refresh(200, None, grant.to_string().as_bytes()),
        RefreshAnswer::Rotated(_)
    ));

    for malformed in [
        serde_json::json!(null),
        serde_json::json!(true),
        serde_json::json!([]),
        serde_json::json!({}),
    ] {
        grant["expires_at"] = malformed.clone();
        assert!(matches!(
            decode_refresh(200, None, grant.to_string().as_bytes()),
            RefreshAnswer::Refused {
                reason: InvalidReason::MalformedAnswer
            }
        ));
        let refused = serde_json::json!({"error": "authorization_pending", "reason": malformed});
        assert!(matches!(
            decode_poll(400, None, refused.to_string().as_bytes()),
            PollAnswer::Invalid {
                reason: InvalidReason::MalformedAnswer
            }
        ));
    }
    grant["expires_at"] = serde_json::json!(1795382400);
    for lifetime in [0, 3601] {
        grant["expires_in"] = serde_json::json!(lifetime);
        assert!(matches!(
            decode_refresh(200, None, grant.to_string().as_bytes()),
            RefreshAnswer::Refused {
                reason: InvalidReason::MalformedAnswer
            }
        ));
    }
}

#[test]
fn token_responses_refuse_the_removed_fleet_central_field() {
    let current = br#"{
        "access_token":"test-access", "refresh_token":"test-refresh",
        "expires_in":60, "expires_at":60,
        "token_type":"Bearer", "scope":"offline_access",
        "machine_client_id":"019a0000-0000-7000-8000-000000000002"
    }"#;
    let legacy = br#"{
        "access_token":"test-access", "refresh_token":"test-refresh",
        "expires_in":60, "expires_at":60,
        "token_type":"Bearer", "scope":"offline_access",
        "machine_client_id":"019a0000-0000-7000-8000-000000000002",
        "fleet_central":{"receiver":"019a0000-0000-7000-8000-000000000003","relay":"019a0000-0000-7000-8000-000000000004"}
    }"#;

    let PollAnswer::Enrolled(grant) = decode_poll(200, None, current) else {
        panic!("the current token response must decode without fleet_central");
    };
    assert_eq!(
        grant.credential.enrollment_id.to_string(),
        "019a0000-0000-7000-8000-000000000002"
    );
    assert!(matches!(
        decode_refresh(200, None, current),
        RefreshAnswer::Rotated(_)
    ));
    assert!(matches!(
        decode_poll(200, None, legacy),
        PollAnswer::Invalid {
            reason: InvalidReason::MalformedAnswer
        }
    ));
    assert!(matches!(
        decode_refresh(200, None, legacy),
        RefreshAnswer::Refused {
            reason: InvalidReason::MalformedAnswer
        }
    ));
}
