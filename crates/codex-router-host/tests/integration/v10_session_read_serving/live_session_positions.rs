use super::*;
/// V10 case 2 on real positions (Verifier R1 F1): the run a live session was read in before a
/// restart, and a second real session's history, are each answered with one start-again and
/// no session record after the restart; no read creates a session. (Resuming with no record
/// repeated or lost needs item frames, which wait on G15.)
#[tokio::test]
async fn real_positions_from_a_run_before_a_restart_or_another_session_start_again() {
    use super::super::read_client::ticket_credential;
    use serde_json::{Value, json};
    use switchboard_session_calls::{FollowRequest, FollowStart, ReadContractVersion};

    let mut stack = V10Stack::start_live().await;
    let ticket = ticket_credential(&stack.owner_ticket().await);
    stack.inspect_when_ready(&ticket).await;
    let first = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f011").await;
    prompt(
        &stack,
        &first,
        "019f0000-0000-7000-8000-00000000f012",
        "first",
    )
    .await;
    let second = create_live_session(&stack, "019f0000-0000-7000-8000-00000000f013").await;
    prompt(
        &stack,
        &second,
        "019f0000-0000-7000-8000-00000000f014",
        "second",
    )
    .await;
    let before_restart = readiness_of(&stack, &ticket, &first).await;
    assert_eq!(before_restart["kind"], "live", "{before_restart}");
    let issued_run = before_restart["routerRunId"].clone();
    let second_history = readiness_of(&stack, &ticket, &second).await["historyId"].clone();
    let registered = registered_sessions(&stack).await;

    stack.restart().await;
    stack.inspect_when_ready(&ticket).await;
    let after_restart = readiness_of(&stack, &ticket, &first).await;
    assert_eq!(after_restart["kind"], "savedNotLoaded", "{after_restart}");

    let address = serde_json::to_value(live_address(&stack, &first)).expect("address");
    for (position, reason) in [
        (
            json!({"kind": "inMemoryRun", "routerRunId": issued_run, "event": "1"}),
            "runRestarted",
        ),
        (
            json!({"kind": "savedHistory", "historyId": second_history, "event": "1"}),
            "positionUnknown",
        ),
    ] {
        let mut request = serde_json::to_value(FollowRequest {
            side_lease_id: None,
            address: live_address(&stack, &first),
            start: FollowStart::BaselineAsOf { as_of: None },
            max_bytes: (1_u32 << 20).try_into().expect("bytes"),
            read_version: ReadContractVersion::SERVED,
        })
        .expect("follow request");
        request["start"] = json!({"kind": "afterPosition", "position": position});
        let answered = stack
            .reader
            .follow_events(&request, &ticket, 1)
            .await
            .expect("follow");
        assert_eq!(
            answered
                .iter()
                .map(|message| message["result"]["structuredContent"].clone())
                .collect::<Vec<Value>>(),
            vec![json!({"kind": "end", "ordinal": 1, "end": {
                "kind": "ended",
                "ending": {"kind": "startAgain", "address": address, "reason": reason},
                "lastPosition": null,
            }})],
            "{reason}"
        );
    }
    assert_eq!(
        registered_sessions(&stack).await,
        registered,
        "no read created a session"
    );
    stack.stop().await;
}
