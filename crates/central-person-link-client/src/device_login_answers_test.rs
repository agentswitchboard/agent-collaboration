use super::*;
use serde_json::{Value, json};

fn target() -> FleetTarget {
    FleetTarget::from_json(
        br#"{
        "issuer":"https://signin.example.invalid",
        "organizationId":"019f0000-0000-7000-8000-00000000b201",
        "centralAdminAudience":"https://central.example.invalid/admin",
        "centralPublicOrigin":"https://central.example.invalid",
        "ownerFleetCliClientId":"owner"
    }"#,
    )
    .unwrap()
}

fn start() -> Value {
    json!({
        "device_code":"private-fixture", "user_code":"TEST-ONLY",
        "verification_uri":"https://signin.example.invalid/device",
        "expires_in":600, "interval":5
    })
}

fn rejected(field: &str, value: Value) {
    let mut body = start();
    body[field] = value;
    assert!(
        matches!(
            decode_device_authorization(&serde_json::to_vec(&body).unwrap(), &target()),
            Err(FleetLoginError::InvalidDeviceResponse)
        ),
        "accepted invalid {field}"
    );
}

#[test]
fn only_the_issuers_bare_device_page_is_allowed() {
    for uri in [
        "http://signin.example.invalid/device",
        "https://other.example.invalid/device",
        "https://signin.example.invalid:8443/device",
        "https://signin.example.invalid/device/",
        "https://signin.example.invalid/other",
        "https://name:password@signin.example.invalid/device",
        "https://signin.example.invalid/device?user_code=test",
        "https://signin.example.invalid/device?",
        "https://signin.example.invalid/device#fragment",
    ] {
        rejected("verification_uri", json!(uri));
    }
}

#[test]
fn rejects_complete_uri_even_alongside_valid_instructions() {
    rejected(
        "verification_uri_complete",
        json!("https://signin.example.invalid/device"),
    );
    rejected("extra", Value::Null);
}

#[test]
fn device_secret_cannot_appear_in_display_code_or_debug() {
    rejected("user_code", json!("before-private-fixture-after"));
    let auth =
        decode_device_authorization(&serde_json::to_vec(&start()).unwrap(), &target()).unwrap();
    assert_eq!(
        format!("{:?}", auth.device_code),
        "DeviceCodeSecret([redacted])"
    );
}

#[test]
fn authorization_bounds_include_the_last_byte_and_second() {
    for field in ["device_code", "user_code"] {
        for value in ["", "blank space", "newline\n", "é"] {
            rejected(field, json!(value));
        }
    }
    rejected("device_code", json!("d".repeat(2049)));
    rejected("user_code", json!("u".repeat(65)));
    rejected("interval", json!(0));
    rejected("interval", json!(61));
    rejected("expires_in", json!(0));
    let mut body = start();
    body["device_code"] = json!("d".repeat(2048));
    body["user_code"] = json!("u".repeat(64));
    body["interval"] = json!(60);
    body["expires_in"] = json!(1);
    let mut bytes = serde_json::to_vec(&body).unwrap();
    bytes.resize(65536, b' ');
    assert!(decode_device_authorization(&bytes, &target()).is_ok());
    bytes.push(b' ');
    assert!(decode_device_authorization(&bytes, &target()).is_err());
}

#[test]
fn oauth_errors_ignore_descriptions_and_never_echo_arbitrary_responses() {
    for (word, expected) in [
        ("authorization_pending", Poll::Pending),
        ("slow_down", Poll::SlowDown),
        ("access_denied", Poll::Denied),
        ("expired_token", Poll::Expired),
        ("invalid_grant", Poll::Refused("invalid_grant")),
        ("invalid_client", Poll::Refused("invalid_client")),
        ("invalid_request", Poll::Refused("invalid_request")),
        ("invalid_dpop_proof", Poll::Refused("invalid_dpop_proof")),
        ("private-fixture", Poll::Refused("unknown error")),
    ] {
        let body = json!({"error":word,"error_description":"ignored","error_uri":"ignored","reason":"ignored"});
        assert_eq!(
            decode_poll_error(&serde_json::to_vec(&body).unwrap()),
            expected
        );
    }
    let mut bytes = br#"{"error":"authorization_pending"}"#.to_vec();
    bytes.resize(65537, b' ');
    for body in [bytes.as_slice(), b"{", b"{}"] {
        assert_eq!(decode_poll_error(body), Poll::Refused("invalid response"));
    }
}

#[test]
fn transient_status_and_retry_after_use_only_headers_and_injected_utc() {
    let now = SystemTime::UNIX_EPOCH;
    for status in [408, 429].into_iter().chain(500..=599) {
        assert_eq!(
            classify_status(StatusCode::from_u16(status).unwrap(), Some("0"), now),
            Poll::Unavailable {
                retry_after: Some(Duration::ZERO)
            }
        );
    }
    for status in (300..=499).filter(|status| !matches!(*status, 408 | 429)) {
        assert!(matches!(
            classify_status(StatusCode::from_u16(status).unwrap(), None, now),
            Poll::Refused(_)
        ));
    }
    let future = "Thu, 01 Jan 1970 00:00:40 GMT";
    assert_eq!(retry_delay(future, now), Some(Duration::from_secs(40)));
    assert_eq!(
        retry_delay(future, now + Duration::from_secs(41)),
        Some(Duration::ZERO)
    );
    assert_eq!(retry_delay("23", now), Some(Duration::from_secs(23)));
    assert_eq!(retry_delay("invalid", now), None);
}
