use super::*;

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "propagate fixture and transport errors while keeping assertion diffs for observed receipts and storage"
)]
async fn one_receipt_frame_earns_one_four_pass_budget() -> Result<()> {
    use central_link_protocol::{Receipt, ReceiptBatch, ReceiptKind, ReceiptResult};
    use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult, MessageRefusal};

    let fixture = Fixture::new().await?;
    let runtime = fixture.runtime();
    let mut link = ConnectedLink::open_with_session(&fixture).await?;
    let workspace_model::Caller::Session(target) = super::super::fixture::session_caller()? else {
        return Err("no fixture session".into());
    };
    let mut applying_receipts = Vec::new();
    for receipt_number in 76..78 {
        let mail: CentralMailRequest = serde_json::from_value(serde_json::json!({
            "requestId": format!("019f0000-0000-7000-8000-{receipt_number:012}"),
            "operation": {"kind":"sendMessage", "to":target, "body":"reply due receipt", "delivery":"auto",
                "replyTo": null, "sentAt":fixture.clock.utc_now()},
        }))?;
        let (_, replies) = link.batch(vec![RequestPayload::Mail(mail)]).await?;
        let [DataFrame::Reply { result, .. }] = replies.as_slice() else {
            return Err("expected a mail reply".into());
        };
        let ReplyPayload::Mail(mail) = result.as_ref() else {
            return Err("expected a mail result".into());
        };
        let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = mail else {
            return Err("fixture mail did not queue".into());
        };
        let DataFrame::Deliver {
            message,
            target_generation,
            ..
        } = super::super::fixture::receive(&mut link.socket).await?
        else {
            return Err("expected delivery".into());
        };
        assert_eq!(message.message_id().as_str(), message_id.as_str());
        applying_receipts.push(Receipt {
            target_generation,
            message_id: message_id.clone(),
            kind: ReceiptKind::Refused {
                reason: MessageRefusal::UnknownSession,
            },
        });
    }
    let key: uuid::Uuid = "019f0000-0000-7000-8000-00000000db37".parse()?;
    let due = fixture.clock.utc_now() + chrono::Duration::seconds(5);
    for row_number in 0..1_250 {
        let probe_id: uuid::Uuid = format!("019f0000-0000-7000-8000-{row_number:012}").parse()?;
        runtime
            .seed_probe(SeedProbe {
                key: probe_id,
                group: key,
                due: Some(due),
                claim: probe_id.to_string(),
            })
            .await?;
    }
    let fourth_key = format!("019f0000-0000-7000-8000-{:012}", 750);
    let fourth_pass = runtime.hold_engine("afterEngineLoad", &fourth_key).await;
    let before: Vec<usize> = runtime.control("discoveries-at-each-reply", &()).await?;

    let activity: (u64, u64) = runtime.control("raw-reply-due-activity", &()).await?;
    let _: bool = runtime.control("hold-central", &BEFORE_DEFERRED).await?;
    let correlation_id: central_link_protocol::CorrelationId =
        "019f0000-0000-7000-8000-00000000db38".parse()?;
    let frame = DataFrame::Receipts {
        correlation_id: correlation_id.clone(),
        receipts: ReceiptBatch::new(applying_receipts)?,
    };
    super::super::fixture::send(&mut link.socket, &frame).await?;
    assert!(
        matches!(super::super::fixture::receive(&mut link.socket).await?, DataFrame::ReceiptResults { correlation_id: answered, results }
        if answered == correlation_id && results == [ReceiptResult::Recorded; 2])
    );
    let _: bool = runtime
        .control("until-held-central", &BEFORE_DEFERRED)
        .await?;
    let store = &*runtime;
    let effects = || async {
        store
            .read(Statement {
                sql: "SELECT effect_count FROM engine_probe_groups WHERE group_id=?",
                args: vec![SqlValue::Text(key.to_string())],
            })
            .await
            .map(|answer| answer.rows)
    };
    assert_eq!(effects().await?, [vec![SqlValue::Integer(0.try_into()?)]]);
    let _: bool = runtime.control("release-central", &BEFORE_DEFERRED).await?;
    runtime.until_held_engine(fourth_pass).await;
    let during: Vec<usize> = runtime.control("discoveries-at-each-reply", &()).await?;
    assert_eq!(during.len(), before.len() + 1);
    runtime.release_engine(fourth_pass).await;
    assert!(
        observe_event(|| async {
            Ok(runtime
                .control::<(u64, u64)>("raw-reply-due-activity", &())
                .await?
                == (activity.0 + 1, 0))
        })
        .await?
    );
    assert_eq!(
        effects().await?,
        [vec![SqlValue::Integer(1000.try_into()?)]]
    );
    sign_in_digest(&fixture).await?;
    assert!(
        observe_event(|| async {
            Ok(runtime
                .control::<(u64, u64)>("raw-reply-due-activity", &())
                .await?
                == (activity.0 + 2, 0))
        })
        .await?
    );
    assert_eq!(
        effects().await?,
        [vec![SqlValue::Integer(1250.try_into()?)]]
    );
    fixture.close().await
}
