use super::*;
use serde_json::json;

#[test]
fn secrets_have_one_spelling_and_debug_redacts_them() {
    let secret = SessionSecret::from_bytes(&[0xff; 32]);
    let encoded = secret.expose_secret();
    assert_eq!(encoded, "__________________________________________8");
    assert!(!format!("{secret:?}").contains(encoded));
    assert_eq!(serde_json::to_value(&secret).unwrap(), json!(encoded));
    assert_eq!(
        serde_json::from_value::<SessionSecret>(json!(encoded)).unwrap(),
        secret
    );

    let prefix = encoded.strip_suffix('8').unwrap();
    for invalid in [
        format!("{encoded}="),
        format!("{prefix}9"),
        encoded.replace('_', "/"),
        prefix.to_owned(),
        format!("{encoded}\n"),
    ] {
        assert!(serde_json::from_value::<SessionSecret>(json!(invalid)).is_err());
    }
}

#[test]
fn central_times_require_fixed_width_utc_milliseconds() {
    let canonical = json!("2026-11-22T20:01:02.003Z");
    let time: SessionTime = serde_json::from_value(canonical.clone()).unwrap();
    assert_eq!(serde_json::to_value(time).unwrap(), canonical);

    for invalid in [
        "2026-11-22T20:01:02.003+00:00",
        "2026-11-22T20:01:02Z",
        "2026-11-22T20:01:02.0030Z",
        "2026-02-30T20:01:02.003Z",
        "+10000-11-22T20:01:02.003Z",
    ] {
        assert!(
            serde_json::from_value::<SessionTime>(json!(invalid)).is_err(),
            "{invalid}"
        );
    }
}
