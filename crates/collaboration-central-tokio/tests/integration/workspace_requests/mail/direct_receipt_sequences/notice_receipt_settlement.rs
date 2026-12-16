use super::*;

#[tokio::test]
async fn a_seen_receipt_cannot_settle_a_notice_and_ambiguous_session_keeps_its_reason() {
    let fixture = Fixture::new().await;
    let central = runtime(&fixture).await;
    let now = fixture.clock.utc_now();
    let notice_id: workspace_ids::MessageId = id(981005);
    let recipient = session(&fixture.caller);
    // A queued notice keeps the canonical 24-hour delivery window Central stores.
    let window_ends_at =
        (now + chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    raw(&central,
        "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,?,?,?,?,?,?)",
        vec![
            text(&notice_id),
            text(serde_json::to_string(&MessageSender::Central).unwrap()),
            text(&recipient.machine_id),
            text(serde_json::to_string(&recipient).unwrap()),
            text("notice"),
            text(serde_json::to_string(&MessageBody::Notice { items: vec![] }).unwrap()),
            text("queued"),
            text(now.to_rfc3339()),
            text(now.to_rfc3339()),
            text(window_ends_at),
        ],
    ).await;
    let stored_state = || async {
        central
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT state,failure_reason FROM mail_messages WHERE message_id=?",
                args: vec![text(&notice_id)],
            })
            .await
            .unwrap()
            .rows
    };
    let submit = async |message_id: workspace_ids::MessageId, receipt| {
        crate::workspace_requests::support::settle_one_receipt(
            &central,
            &fixture.caller.connection().attachment(),
            &message_id,
            fleet_mail::MailReceiptPayload {
                kind: receipt,
                target_generation: None,
            },
        )
        .await
        .unwrap()
    };
    assert_eq!(
        submit(notice_id.clone(), ReceiptKind::Seen { completed_at: now }).await,
        MailReceiptSettlement::Stop(ReceiptResult::NotApplicable)
    );
    assert_eq!(
        stored_state().await,
        [vec![text("queued"), central_storage::SqlValue::Null]]
    );
    assert_eq!(
        submit(
            notice_id.clone(),
            ReceiptKind::Refused {
                reason: MessageRefusal::AmbiguousSession
            }
        )
        .await,
        MailReceiptSettlement::Applied
    );
    assert_eq!(
        stored_state().await,
        [vec![text("failed"), text("ambiguousSession")]]
    );
    assert_eq!(
        submit(
            notice_id.clone(),
            ReceiptKind::Refused {
                reason: MessageRefusal::AmbiguousSession
            }
        )
        .await,
        MailReceiptSettlement::Stop(ReceiptResult::Recorded)
    );
    assert_eq!(
        submit(
            notice_id.clone(),
            ReceiptKind::Delivered { arrived_at: now }
        )
        .await,
        MailReceiptSettlement::Stop(ReceiptResult::AlreadySettled)
    );
    assert_eq!(
        stored_state().await,
        [vec![text("failed"), text("ambiguousSession")]]
    );
    for (tag, reason) in [("failed", ""), ("cancelled", "ambiguousSession")] {
        raw(
            &central,
            "UPDATE mail_messages SET state=?,failure_reason=? WHERE message_id=?",
            vec![text(tag), text(reason), text(&notice_id)],
        )
        .await;
        assert_eq!(
            submit(notice_id.clone(), ReceiptKind::Seen { completed_at: now }).await,
            MailReceiptSettlement::Stop(ReceiptResult::NotApplicable)
        );
        let receipt = fleet_mail::MailReceiptPayload {
            kind: ReceiptKind::Delivered { arrived_at: now },
            target_generation: None,
        };
        let rejected = crate::workspace_requests::support::settle_one_receipt(
            &central,
            &fixture.caller.connection().attachment(),
            &notice_id,
            receipt,
        )
        .await;
        assert!(
            matches!(rejected, Err(StoreFailure::Corrupt { .. })),
            "{rejected:?}"
        );
        assert_eq!(stored_state().await, [vec![text(tag), text(reason)]]);
    }
    fixture.host.close().await;
}
