//! A non-UTC calendar automation across New York's spring-forward, through
//! workerd's admission, its Durable Object storage and its actual alarm.
//!
//! On 2029-03-11 New York's local 02:00 EST jumps to 03:00 EDT, so a daily 02:30
//! does not exist that day: it fires once, as the gap ends at 07:00Z, and the
//! next day's 02:30 EDT is 06:30Z. The same case runs on the Tokio host.
use super::*;

fn utc(value: &str) -> m::Timestamp {
    chrono::DateTime::parse_from_rfc3339(value)
        .unwrap()
        .with_timezone(&chrono::Utc)
}

#[tokio::test]
async fn a_new_york_daily_cron_fires_as_the_spring_gap_ends_and_then_on_daylight_time() {
    // Arrange: admitted the day before the spring gap, with the signed authority
    // relocated to that day.
    let mut f = Fixture::new().await;
    advance_to(&f, utc("2029-03-10T12:02:00Z"));
    f.caller = relocate_authority(&f.host, &f.caller).await;
    let target = session(&f.caller);
    let timing = serde_json::from_value(serde_json::json!({
        "kind": "cron",
        "expression": "30 2 * * *",
        "timezone": "America/New_York",
    }))
    .unwrap();

    // Act
    let set = request(
        &f,
        &f.caller,
        47000,
        Op::SetAutomation {
            target: target.clone(),
            timing,
            text: body(),
        },
    )
    .await;
    let Result::Done(Answer::AutomationSet {
        automation_id,
        next_due_at: Some(first),
        ..
    }) = set
    else {
        panic!("the New York cron was not admitted: {set:?}")
    };
    dispatch_to(&f, first).await;

    // Assert
    assert_eq!(
        first,
        utc("2029-03-11T07:00:00Z"),
        "the skipped 02:30 did not fire as the spring gap ended"
    );
    let r = f.host.central(&f.caller.organization_id).await;
    let batch = r.queued_for_session(&target).await.unwrap();
    let fired: Vec<_> = batch
        .messages
        .iter()
        .filter(|message| {
            matches!(&message.body, MessageBody::Automation { automation_id: id, .. } if id == &automation_id)
        })
        .collect();
    assert_eq!(fired.len(), 1, "the automation did not fire exactly once");
    assert_eq!(fired[0].created_at, first);
    let next = r
        .statement_host()
        .read(Statement {
            sql: "SELECT next_due_at FROM automation_schedules WHERE automation_id=?",
            args: vec![text(&automation_id)],
        })
        .await
        .unwrap();
    assert_eq!(
        next.rows,
        vec![vec![text("2029-03-12T06:30:00.000Z")]],
        "the day after the gap is not 02:30 EDT"
    );
    drop(r);
    f.host.close().await;
}
