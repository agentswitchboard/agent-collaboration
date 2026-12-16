use super::*;

#[tokio::test]
async fn a_revocation_before_a_receipt_batch_commits_zero_receipts() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = revoke_at_boundary(&fixture, Boundary::BeforeBatch).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn a_revocation_between_receipt_frames_preserves_only_the_committed_frame() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = revoke_at_boundary(&fixture, Boundary::BetweenFrames).await;
    fixture.close().await?;
    result
}

enum Boundary {
    BeforeBatch,
    BetweenFrames,
}

async fn revoke_at_boundary(fixture: &Fixture, boundary: Boundary) -> Result<()> {
    use central_link_protocol::RequestPayload;
    use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult, MessageRefusal};
    let mut link = ConnectedLink::open_with_session(fixture).await?;
    let Caller::Session(target) = fixture::session_caller()? else {
        return Err("receipt fixture needs a session".into());
    };
    let mut messages = Vec::new();
    for request_id in [
        "019f0000-0000-7000-8000-00000000ce81",
        "019f0000-0000-7000-8000-00000000ce82",
    ] {
        let request = serde_json::from_value(serde_json::json!({
            "requestId":request_id,
            "operation": {
                "kind":"sendMessage","to":target,"body":"send before receipt","delivery":"auto",
                "replyTo":null,"sentAt":chrono::DateTime::from_timestamp(signed::NOW_SECONDS, 0).ok_or("fixture time")?,
            }
        }))?;
        let (_, replies) = link.batch(vec![RequestPayload::Mail(request)]).await?;
        let [DataFrame::Reply { result, .. }] = replies.as_slice() else {
            return Err("mail reply missing".into());
        };
        let ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued { message_id })) =
            result.as_ref()
        else {
            return Err("test send did not queue".into());
        };
        if !matches!(fixture::receive(&mut link.socket).await?, DataFrame::Deliver { message, .. } if message.message_id() == message_id)
        {
            return Err("test send did not produce its own offer".into());
        }
        messages.push(message_id.clone());
    }
    let central = fixture.runtime();
    let [first, second] = messages.as_slice() else {
        return Err("two queued messages required".into());
    };
    let correlation: CorrelationId = "019f0000-0000-7000-8000-00000000ce98".parse()?;
    let refuse = |id: &workspace_ids::MessageId| Receipt {
        message_id: id.clone(),
        kind: ReceiptKind::Refused {
            reason: MessageRefusal::UnknownSession,
        },
        target_generation: Some(central_link_protocol::AttachmentGeneration::INITIAL),
    };

    match boundary {
        Boundary::BeforeBatch => {
            let pause = "beforeReceiptTransaction";
            assert!(central.control::<bool>("hold-central", &pause).await?);
            let frame = DataFrame::Receipts {
                correlation_id: correlation.clone(),
                receipts: ReceiptBatch::new(vec![refuse(first), refuse(second)])?,
            };
            fixture::send(&mut link.socket, &frame).await?;
            assert!(
                central
                    .control::<bool>("until-held-central", &pause)
                    .await?
            );
            // The runtime owns the turn. Commit the enrollment end through the real store,
            // so only the transaction's recheck can cause the close.
            let ending = stored_ending_batch(MACHINE_ID, fixture.enrollment.as_str(), "owner")?;
            let written = central.statement_host().run_batch(ending).await;
            assert!(central.control::<bool>("release-central", &pause).await?);
            assert!(matches!(written?, BatchOutcome::Applied { .. }));
        }
        Boundary::BetweenFrames => {
            let origin = fixture.host.signin_origin();
            let person_url = super::person_admission::person_link_url(fixture.host.public_origin());
            let revocation = signed::RevocationJourney {
                private_client: &fixture.client,
                private_origin: &origin,
                person_client: &fixture.client,
                person_url: &person_url,
                organization: ORGANIZATION,
                now: signed::NOW_SECONDS,
            };
            let owner = revocation.prepare().await?;
            let hold = central
                .hold_engine(
                    "afterEngineCommit",
                    messages
                        .first()
                        .ok_or("the receipt prefix must have a message")?
                        .as_str(),
                )
                .await;

            let frame = DataFrame::Receipts {
                correlation_id: correlation.clone(),
                receipts: ReceiptBatch::new(vec![refuse(first)])?,
            };
            fixture::send(&mut link.socket, &frame).await?;
            central.until_held_engine(hold).await;
            let revoked = revocation
                .expect(
                    &owner,
                    fixture.enrollment.as_str(),
                    serde_json::json!({"result":"revoked"}),
                )
                .await;
            let next = DataFrame::Receipts {
                correlation_id: "019f0000-0000-7000-8000-00000000ce99".parse()?,
                receipts: ReceiptBatch::new(vec![refuse(second)])?,
            };
            let sent = fixture::send(&mut link.socket, &next).await;
            central.release_engine(hold).await;
            revoked?;
            sent?;
        }
    }
    let mut may_ack_first = matches!(boundary, Boundary::BetweenFrames);
    loop {
        let frame = read_fixture_frame(&mut link.socket, "revoked receipt close").await?;
        match frame {
            Some(Ok(Message::Close { code, .. }))
                if MachineLinkCloseCode::from_code(code.into())
                    == Some(MachineLinkCloseCode::Revoked) =>
            {
                break;
            }
            Some(Ok(Message::Text(text))) => match central_link_protocol::decode_text(
                &text,
                central_link_protocol::FrameDirection::ToRouter,
            )? {
                central_link_protocol::LinkFrame::Data(DataFrame::ReceiptResults {
                    correlation_id,
                    results,
                }) if may_ack_first
                    && correlation_id == correlation
                    && results == [ReceiptResult::Recorded] =>
                {
                    may_ack_first = false
                }
                central_link_protocol::LinkFrame::Data(DataFrame::Deliver { .. })
                    if matches!(boundary, Boundary::BetweenFrames) => {}
                other => return Err(format!("unexpected frame after revocation: {other:?}").into()),
            },
            other => return Err(format!("expected close 4101, got {other:?}").into()),
        }
    }
    fixture.host.c2_evict(&fixture.organization).await?;
    for id in [first, second] {
        let rows = central
            .read(Statement {
                sql: "SELECT state,failure_reason FROM mail_messages WHERE message_id=?",
                args: vec![SqlValue::Text(id.to_string())],
            })
            .await?;
        let expected = if id == first && matches!(boundary, Boundary::BetweenFrames) {
            vec![
                SqlValue::Text("refused".into()),
                SqlValue::Text("unknownSession".into()),
            ]
        } else {
            vec![SqlValue::Text("queued".into()), SqlValue::Null]
        };
        assert_eq!(rows.rows, [expected], "{id}");
    }
    Ok(())
}
