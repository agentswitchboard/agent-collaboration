use super::*;

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "propagate fixture and transport errors while keeping assertion diffs for observed receipts and storage"
)]
async fn one_receipt_frame_earns_one_four_pass_budget() -> Result<()> {
    use central_link_protocol::{
        DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind, ReceiptResult,
    };
    use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult, MessageRefusal};

    let fixture = start_fixture().await?;
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let mut socket = fixture.connect().await?;
    receive(&mut socket).await?;
    let target = workspace_ids::SessionRef {
        machine_id: super::super::fixture::INSTALLATION.parse()?,
        session_id: "reply-due-receipt".to_owned().try_into()?,
    };
    let proof =
        super::super::delivery::register_delivery_session(&fixture, &mut socket, &target).await?;
    let mut applying_receipts = Vec::new();
    for receipt_number in 76..78 {
        let mail = super::super::delivery::mail_reply(
            &mut socket,
            &target,
            &proof,
            receipt_number,
            serde_json::json!({
                "kind":"sendMessage", "to":target, "body":"reply due receipt", "delivery":"auto",
                "replyTo":null, "sentAt":fixture.clock.utc_now(),
            }),
        )
        .await?;
        let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = mail else {
            return Err("fixture mail did not queue".into());
        };
        let LinkFrame::Data(DataFrame::Deliver {
            message,
            target_generation,
            ..
        }) = receive(&mut socket).await?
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
    let mut fourth_pass = runtime
        .runtime()
        .pause_points()
        .hold_engine(PausePoint::AfterEngineLoad, &fourth_key);
    let before = runtime
        .runtime()
        .due_batches()
        .discoveries_at_each_reply()
        .len();

    let mut held = runtime
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeDeferredDueWork);
    let correlation_id: central_link_protocol::CorrelationId =
        "019f0000-0000-7000-8000-00000000db38".parse()?;
    let frame = DataFrame::Receipts {
        correlation_id: correlation_id.clone(),
        receipts: ReceiptBatch::new(applying_receipts)?,
    };
    send(&mut socket, &LinkFrame::Data(frame)).await?;
    assert!(
        matches!(receive(&mut socket).await?, LinkFrame::Data(DataFrame::ReceiptResults { correlation_id: answered, results })
        if answered == correlation_id && results == [ReceiptResult::Recorded; 2])
    );
    held.until_held().await;
    let store = runtime.runtime().statement_host();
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
    held.release();
    fourth_pass.until_held().await;
    assert_eq!(
        runtime
            .runtime()
            .due_batches()
            .discoveries_at_each_reply()
            .len(),
        before + 1
    );
    fourth_pass.release();
    runtime.runtime().until_reply_drains_settle().await;
    assert_eq!(
        effects().await?,
        [vec![SqlValue::Integer(1000.try_into()?)]]
    );
    sign_in_digest(&fixture).await?;
    runtime.runtime().until_reply_drains_settle().await;
    assert_eq!(
        effects().await?,
        [vec![SqlValue::Integer(1250.try_into()?)]]
    );
    fixture.close().await
}
