//! Timing admission rejects invalid shapes and horizons before any durable effect.
use super::*;

pub(super) async fn exercise_refusals(f: &Fixture, target: &workspace_ids::SessionRef) {
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let snapshot = || Statement {
        sql: collaboration_central_conformance::canonical_actor_readback!(
            "SELECT (SELECT json_group_array(json_array(automation_id,target,timing_rule,anchor_at,expires_at,evaluated_through_at,text,next_due_at,state,created_at,updated_at)) FROM automation_schedules),(SELECT json_group_array(json_array(wake_id,target,due_at,text,state,created_at,updated_at)) FROM automation_wakes),(SELECT json_group_array(json_array(message_id,sender,target_session,body,state,created_at,updated_at)) FROM mail_messages),(SELECT json_group_array(json_array(actor_identity_id,identity,notice_cadence,created_at,updated_at)) FROM canonical_actors),(SELECT json_group_array(json_array(request_id,caller,content_digest,answer,created_at,updated_at)) FROM runtime_request_log)"
        ),
        args: vec![],
    };
    // Work after an earlier reply may still set the alarm.
    runtime.runtime().until_reply_drains_settle().await;
    // So may the alarm of the mark the clock was just moved to: it has to start and to end.
    while runtime
        .runtime()
        .statement_host()
        .alarm()
        .is_some_and(|at| at.unix_millis() <= now(f).timestamp_millis())
    {
        tokio::task::yield_now().await;
    }
    drop(f.clock.hold_move().await);
    let before = runtime
        .runtime()
        .statement_host()
        .read(snapshot())
        .await
        .unwrap()
        .rows;
    let alarm_before = runtime.runtime().statement_host().alarm();
    for (index, (timing, field, requirement)) in [
        (
            serde_json::json!({"kind":"after","seconds":605_100}),
            "timing.seconds",
            TimingRequirement::WithinSevenDays,
        ),
        (
            serde_json::json!({"kind":"interval","seconds":605_100}),
            "timing.seconds",
            TimingRequirement::WithinSevenDays,
        ),
        (
            serde_json::json!({"kind":"after","seconds":31_622_700}),
            "timing.seconds",
            TimingRequirement::WithinSevenDays,
        ),
        (
            serde_json::json!({"kind":"interval","seconds":31_622_700}),
            "timing.seconds",
            TimingRequirement::WithinSevenDays,
        ),
        (
            serde_json::json!({"kind":"after","seconds":0}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"interval","seconds":0}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"after","seconds":299}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"interval","seconds":299}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"after","seconds":301}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"interval","seconds":301}),
            "timing.seconds",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"cron","expression":"* * * * *","timezone":"UTC"}),
            "timing.expression",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"cron","expression":"0,7 * * * *","timezone":"UTC"}),
            "timing.expression",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"cron","expression":"0-5 * * * *","timezone":"UTC"}),
            "timing.expression",
            TimingRequirement::FiveMinuteGrid,
        ),
        (
            serde_json::json!({"kind":"at","at":now(f) + chrono::Duration::nanoseconds(1)}),
            "timing.at",
            TimingRequirement::FiveMinuteGrid,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let result = request(
            f,
            &f.caller,
            42200 + u32::try_from(index).unwrap(),
            Op::SetAutomation {
                target: target.clone(),
                timing: serde_json::from_value(timing).unwrap(),
                text: body(),
            },
        )
        .await;
        assert_eq!(
            result,
            Result::Refused(Refusal::TimingViolation {
                field: field.to_owned(),
                requirement,
            }),
            "admission case {index}"
        );
        assert_eq!(
            runtime
                .runtime()
                .statement_host()
                .read(snapshot())
                .await
                .unwrap()
                .rows,
            before,
            "admission case {index} wrote durable state"
        );
        assert_eq!(
            runtime.runtime().statement_host().alarm(),
            alarm_before,
            "admission case {index} changed the alarm"
        );
    }
}
