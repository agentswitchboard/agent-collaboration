use super::{NativeAntigravityCli, parse_status, parse_usage};
#[test]
fn status_and_usage_are_bounded_to_the_native_format() {
    assert_eq!(
        parse_status("Signed in as fixture (Google OAuth)\n")
            .unwrap()
            .as_deref(),
        Some("fixture")
    );
    assert!(parse_status("Error: not signed in").unwrap().is_none());
    assert!(parse_status("Signed in as ").is_err());
    let usage=parse_usage(br#"{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-12T21:52:32Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":1,"disabled":true}]}]}"#).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini[0].remaining_fraction, 0.0);
    assert!(gemini[1].disabled);
    assert!(usage.third_party.is_none());
    assert!(
        parse_usage(
            br#"[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":2}]}]"#
        )
        .is_err()
    );
    let launch = NativeAntigravityCli {
        executable: "agy".into(),
    }
    .launch(std::path::Path::new("/fixture"))
    .unwrap();
    assert!(matches!(
        launch.env_policy,
        acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist
    ));
    assert!(
        launch
            .environment
            .contains(&("HOME".into(), "/fixture".into()))
    );
}
