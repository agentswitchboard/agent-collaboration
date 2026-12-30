use super::*;
fn status(thread: &str, state: &str) -> Value {
    json!({"method":"thread/status/changed","params":{"threadId":thread,"status":{"type":state}}})
}

#[test]
fn shared_and_other_account_servers_cannot_start_an_account_watch() {
    let profile = AccountProfileId::new_v7(1, [1; 10]);
    assert!(!account_server(profile, None));
    assert!(!account_server(
        profile,
        Some(AccountProfileId::new_v7(2, [2; 10]).as_uuid())
    ));
    assert!(account_server(profile, Some(profile.as_uuid())));
}

#[test]
fn work_tracks_one_deadline_and_classifies_errors_for_the_original_login() {
    let mut work = ActiveThreads::default();
    let now = ClockInstant::ZERO;
    let deadline = now.after(Duration::from_secs(300));
    assert_eq!(
        work.observe(status("a", "active"), 7, now),
        WatchAction::None
    );
    assert_eq!(
        work.observe(
            status("b", "active"),
            8,
            now.after(Duration::from_secs(299))
        ),
        WatchAction::None
    );
    assert_eq!(work.next_read, Some(deadline));
    assert_eq!(work.periodic(deadline), UsageReadReason::Work);
    assert_eq!(work.next_read, Some(now.after(Duration::from_secs(600))));
    assert_eq!(
        work.observe(status("a", "systemError"), 9, deadline),
        WatchAction::CheckError {
            thread: "a".into(),
            began_with: 7
        }
    );
    assert!(work.next_read.is_some());
    assert_eq!(
        work.observe(status("b", "idle"), 9, deadline),
        WatchAction::Read(UsageReadReason::Work)
    );
    assert!(work.next_read.is_none());
    assert_eq!(work.observe(json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"spendControlReached":true}}}),9,deadline),WatchAction::Read(UsageReadReason::Refusal));
    assert_eq!(
        work.observe(
            json!({"method":"item/agentMessage/delta","params":{"delta":"systemError"}}),
            9,
            deadline
        ),
        WatchAction::None
    );
}

#[test]
fn typed_quota_refusals_and_an_unreadable_last_turn_read_immediately() {
    for code in ["usageLimitExceeded", "rateLimitExceeded", "unauthorized"] {
        let turns: LastTurns = serde_json::from_value(json!({"data":[{"error":{
            "message":"opaque","codexErrorInfo":code,"additionalDetails":null
        }}]}))
        .unwrap();
        let reason = usage_after_system_error(turns.data[0].error.as_ref());
        if code == "unauthorized" {
            assert_eq!(reason, None);
        } else {
            assert_eq!(reason, Some(UsageReadReason::Refusal));
        }
    }
    assert_eq!(
        usage_after_system_error(None),
        Some(UsageReadReason::Refusal)
    );
}
