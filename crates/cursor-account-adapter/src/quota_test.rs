use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use serde_json::json;

#[test]
fn rate_limits_keep_exact_retry_deadlines_without_plan_windows() {
    let mut reach = ReachTracker::new(&["deadline", "overflow"]);
    hegel::Hegel::new(|case| {
        let now = case.draw(gs::integers::<i64>().min_value(0));
        let retry = case.draw(gs::integers::<u64>());
        let bytes = json!({"status":429,"retry_after_secs":retry}).to_string();
        let parsed = parse_cursor_rate_limit_error(bytes.as_bytes(), now);
        let expected = i128::from(now) + i128::from(retry) * 1000;
        if let Ok(ms) = i64::try_from(expected) {
            let health = parsed.unwrap();
            assert_eq!(health.reset_at_ms, Some(ms));
            assert_eq!(
                health.rate_limit_reached_type,
                Some(RateLimitReachedType::AccountQuota)
            );
            assert!(health.windows.is_empty());
            reach.mark("deadline");
        } else {
            assert_eq!(parsed, Err(Error::InvalidQuota));
            reach.mark("overflow");
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
    assert!(parse_cursor_rate_limit_error(br#"{"status":200}"#, 1).is_err());
    let spend = parse_cursor_rate_limit_error(
        br#"{"error":{"code":"spend_limit_exceeded","reset":"1970-01-01T00:00:05Z"}}"#,
        2,
    )
    .unwrap();
    assert_eq!(spend.reset_at_ms, Some(5000));
    assert_eq!(spend.spend_control_reached, Some(true));
}

#[test]
fn cursor_identity_must_agree_with_status() {
    use switchboard_account_contracts::{
        AuthProbeResult as Auth, LocalPrincipalDigest, PrincipalSlotId,
    };
    let slot = PrincipalSlotId::new_v7(5, [1; 10]);
    let mut reach = ReachTracker::new(&["valid", "conflict", "missing", "malformed"]);
    hegel::Hegel::new(|case|{
let user=case.draw(gs::integers::<u64>()).to_string();
let flag=case.draw(gs::booleans());
let key=match case.draw(gs::integers::<u8>().max_value(2)){0=>"userId",1=>"accountId",_=>"email"};
let wire=json!({"status":"authenticated","isAuthenticated":flag,(key):user}).to_string();
let status=crate::parse_cursor_status(wire.as_bytes(),slot);
if flag{assert!(matches!(status,Auth::Authenticated{local_digest,principal_slot_id,..} if local_digest==LocalPrincipalDigest::try_from(user.clone()).unwrap() && principal_slot_id==slot));reach.mark("valid");}
else{assert_eq!(status,Auth::Unavailable);reach.mark("conflict");}
let invalid=json!({"status":"authenticated","isAuthenticated":true,"message":user}).to_string();
assert_eq!(crate::parse_cursor_status(invalid.as_bytes(),slot),Auth::Unavailable);
reach.mark("missing");
assert_eq!(crate::parse_cursor_status(user.as_bytes(),slot),Auth::Unavailable);
reach.mark("malformed");
}).settings(hegel::Settings::new().test_cases(300)).run();
    reach.assert_all_reached();
    assert_eq!(
        crate::parse_cursor_status(
            br#"{"status":"unauthenticated","isAuthenticated":false}"#,
            slot
        ),
        Auth::SignedOut
    );
    assert!(matches!(
        crate::parse_cursor_status(br#"{"status":"expired"}"#, slot),
        Auth::ReauthRequired { .. }
    ));
}
