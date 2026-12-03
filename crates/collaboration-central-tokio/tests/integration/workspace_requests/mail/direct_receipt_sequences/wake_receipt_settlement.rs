use super::*;

/// The columns a wake delivery's reconcile reads as session hand-over evidence.
const EVIDENCE: &str =
    "SELECT state,failure_reason,seen_completed_at FROM mail_messages WHERE message_id=?";

#[tokio::test]
async fn a_wake_records_router_custody_then_its_session_hand_over_through_the_receipt_handler() {
    // Arrange: two queued wake messages inside their 24-hour delivery window.
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let now = fixture.clock.utc_now();
    let recipient = session(&fixture.caller);
    let window_ends_at =
        (now + chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let held: workspace_ids::MessageId = id(981101);
    let direct: workspace_ids::MessageId = id(981102);
    for message in [&held, &direct] {
        let body = MessageBody::Wake {
            wake_id: id(981103),
            text: "check the build".to_owned().try_into().unwrap(),
        };
        raw(&central,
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
    let evidence = |message: &workspace_ids::MessageId| {
        let message = message.clone();
        let central = &central;
        async move {
            central
                .runtime()
                .statement_host()
                .read(Statement {
                    sql: EVIDENCE,
                    args: vec![text(&message)],
                })
                .await
                .unwrap()
                .rows
        }
    };
    let submit = async |message_id: &workspace_ids::MessageId, receipt| {
        central
            .apply_delivery_receipt(
                &fixture.caller.connection().attachment(),
                message_id,
                receipt,
            )
            .await
            .unwrap()
    };
    let seen_at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let null = central_storage::SqlValue::Null;

    // Act and assert: the Router's inbox custody is recorded alone first.
    assert_eq!(
        submit(&held, ReceiptKind::Delivered { arrived_at: now }).await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&held).await,
        [vec![text("delivered"), null.clone(), null.clone()]],
        "custody is not the session's acceptance"
    );
    // The session's hand-over then settles the message the Router already holds.
    assert_eq!(
        submit(&held, ReceiptKind::Seen { completed_at: now }).await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&held).await,
        [vec![text("seen"), null.clone(), text(seen_at.clone())]]
    );
    assert_eq!(
        submit(&held, ReceiptKind::Seen { completed_at: now }).await,
        MailReceiptSettlement::Stop(ReceiptResult::Recorded)
    );
    assert_eq!(
        submit(&held, ReceiptKind::Delivered { arrived_at: now }).await,
        MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
    );
    // A hand-over reported without a separate custody receipt settles a queued wake too.
    assert_eq!(
        submit(&direct, ReceiptKind::Seen { completed_at: now }).await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        evidence(&direct).await,
        [vec![text("seen"), null, text(seen_at)]]
    );
    fixture.host.close().await;
}
