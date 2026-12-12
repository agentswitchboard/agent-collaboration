use super::{ErrorMessage, TrajectoryStep, decode_error, quota_banner, reset_delay};
use chrono::{DateTime, TimeDelta};
use prost::Message;

#[test]
fn native_shape_discriminates_error_from_planner_response() {
    let now = DateTime::from_timestamp(100, 0).unwrap();
    let body=br#"prefix {"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"metadata":{"quotaResetDelay":"1h2m3.5s","model":"gemini-4-neon-low"}}]}} suffix"#;
    let mut step = TrajectoryStep {
        kind: 17,
        error: Some(ErrorMessage {
            description: body.to_vec(),
        }),
    };
    let refusal = decode_error(&step.encode_to_vec(), now).unwrap().unwrap();
    assert_eq!(
        refusal.reset_at,
        Some(now + TimeDelta::milliseconds(3723500))
    );
    step.kind = 15;
    assert_eq!(decode_error(&step.encode_to_vec(), now).unwrap(), None);
    step.kind = 17;
    step.error.as_mut().unwrap().description =
        br#"{"error":{"code":503,"status":"RESOURCE_EXHAUSTED"}}"#.to_vec();
    assert_eq!(decode_error(&step.encode_to_vec(), now).unwrap(), None);
    assert!(decode_error(&[0xff], now).is_err());
    assert!(quota_banner(
        "\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 20h59m44s.\n"
    ));
    assert!(reset_delay("20h18m20.982472433s").is_some());
    assert!(!quota_banner("Individual quota reached"));
}

#[test]
#[ignore = "requires a private native AGY receipt supplied via AGY_STEP_RECEIPT"]
fn native_step_receipt() {
    let bytes = std::fs::read(std::env::var_os("AGY_STEP_RECEIPT").unwrap()).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let now = DateTime::from_timestamp(100, 0).unwrap();
    let read = |name: &str| hex::decode(data[name]["hex"].as_str().unwrap()).unwrap();
    let error = read("err");
    let clean = read("ok");
    assert_eq!((error.len(), clean.len()), (2870, 1219));
    let refusal = decode_error(&error, now).unwrap().unwrap();
    assert_eq!(refusal.model.as_deref(), Some("gemini-4-neon-low"));
    assert_eq!(
        refusal.reset_at,
        Some("2026-12-12T21:52:32Z".parse().unwrap())
    );
    assert_eq!(decode_error(&clean, now).unwrap(), None);
}
