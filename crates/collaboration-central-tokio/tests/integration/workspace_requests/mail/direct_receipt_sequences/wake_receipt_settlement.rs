use super::super::engine_probe_support::Runtime as Central;
use super::*;

/// The columns a wake delivery's reconcile reads as session hand-over evidence.
const EVIDENCE: &str =
    "SELECT state,failure_reason,seen_completed_at FROM mail_messages WHERE message_id=?";

/// Queue wake messages for the fixture's session inside their 24-hour delivery window.
async fn queue_wakes(central: &Central, fixture: &Fixture, messages: &[&workspace_ids::MessageId]) {
    let now = fixture.clock.utc_now();
    let recipient = session(&fixture.caller);
    let window_ends_at =
        (now + chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    for message in messages {
        let body = MessageBody::Wake {
            wake_id: id(981103),
            text: "check the build".to_owned().try_into().unwrap(),
            delivery: None,
            generation_guard: None,
        };
        raw(central,
            "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
            vec![
                text(message),
                text(serde_json::to_string(&MessageSender::Central).unwrap()),
                text(&recipient.machine_id),
                text(serde_json::to_string(&recipient).unwrap()),
                text("wake"),
                text(serde_json::to_string(&body).unwrap()),
                text("queued"),
                text(now.to_rfc3339()),
                text(now.to_rfc3339()),
                text(window_ends_at.clone()),
            ],
        ).await;
    }
}

async fn evidence(
    central: &Central,
    message: &workspace_ids::MessageId,
) -> Vec<Vec<central_storage::SqlValue>> {
    central
        .runtime()
        .statement_host()
        .read(Statement {
            sql: EVIDENCE,
            args: vec![text(message)],
        })
        .await
        .unwrap()
        .rows
}

async fn submit(
    central: &Central,
    fixture: &Fixture,
    message: &workspace_ids::MessageId,
    receipt: ReceiptKind,
) -> MailReceiptSettlement {
    central
        .apply_delivery_receipt(
            &fixture.caller.connection().attachment(),
            message,
            fleet_mail::MailReceiptPayload {
                kind: receipt,
                target_generation: None,
            },
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn a_wake_records_router_custody_then_its_session_hand_over_through_the_receipt_handler() {
    // Arrange: two queued wake messages inside their 24-hour delivery window.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let now = fixture.clock.utc_now();
    let held: workspace_ids::MessageId = id(981101);
    let direct: workspace_ids::MessageId = id(981102);
    queue_wakes(&central, &fixture, &[&held, &direct]).await;
    let seen_at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let null = central_storage::SqlValue::Null;

    // Act and assert: the Router's inbox custody is recorded alone first.
    assert_eq!(
        submit(
            &central,
            &fixture,
            &held,
            ReceiptKind::Delivered { arrived_at: now }
        )
        .await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&central, &held).await,
        [vec![text("delivered"), null.clone(), null.clone()]],
        "custody is not the session's acceptance"
    );
    // The session's hand-over then settles the message the Router already holds.
    assert_eq!(
        submit(
            &central,
            &fixture,
            &held,
            ReceiptKind::Seen { completed_at: now }
        )
        .await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&central, &held).await,
        [vec![text("seen"), null.clone(), text(seen_at.clone())]]
    );
    assert_eq!(
        submit(
            &central,
            &fixture,
            &held,
            ReceiptKind::Seen { completed_at: now }
        )
        .await,
        MailReceiptSettlement::Stop(ReceiptResult::Recorded)
    );
    assert_eq!(
        submit(
            &central,
            &fixture,
            &held,
            ReceiptKind::Delivered { arrived_at: now }
        )
        .await,
        MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
    );
    // A hand-over reported without a separate custody receipt settles a queued wake too.
    assert_eq!(
        submit(
            &central,
            &fixture,
            &direct,
            ReceiptKind::Seen { completed_at: now }
        )
        .await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&central, &direct).await,
        [vec![text("seen"), null, text(seen_at)]]
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_hand_over_outside_centrals_portable_range_writes_nothing_and_a_valid_one_then_settles() {
    // Arrange: one wake still queued and one the Router already holds.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let now = fixture.clock.utc_now();
    let queued: workspace_ids::MessageId = id(981111);
    let held: workspace_ids::MessageId = id(981112);
    queue_wakes(&central, &fixture, &[&queued, &held]).await;
    assert_eq!(
        submit(
            &central,
            &fixture,
            &held,
            ReceiptKind::Delivered { arrived_at: now }
        )
        .await,
        MailReceiptSettlement::Applied
    );
    let out_of_range: workspace_model::Timestamp = "2500-01-01T00:00:00.000Z".parse().unwrap();
    let seen_at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let null = central_storage::SqlValue::Null;

    for (message, prior) in [(&queued, "queued"), (&held, "delivered")] {
        // Act: a hand-over time Central could never read back.
        let refused = submit(
            &central,
            &fixture,
            message,
            ReceiptKind::Seen {
                completed_at: out_of_range,
            },
        )
        .await;

        // Assert: answered as not applicable, with the row exactly as it was.
        assert_eq!(
            refused,
            MailReceiptSettlement::Stop(ReceiptResult::NotApplicable)
        );
        assert_eq!(
            evidence(&central, message).await,
            [vec![text(prior), null.clone(), null.clone()]],
            "an out-of-range hand-over leaves the {prior} wake untouched"
        );

        // Act: the valid hand-over that follows.
        let settled = submit(
            &central,
            &fixture,
            message,
            ReceiptKind::Seen { completed_at: now },
        )
        .await;

        // Assert: it settles the wake with its own time.
        assert_eq!(settled, MailReceiptSettlement::Applied);
        assert_eq!(
            evidence(&central, message).await,
            [vec![text("seen"), null.clone(), text(seen_at.clone())]]
        );
    }
    fixture.host.close().await;
}
