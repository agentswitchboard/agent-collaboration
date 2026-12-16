use super::*;

#[tokio::test]
async fn a_revocation_before_a_receipt_batch_commits_zero_receipts() -> Result<()> {
    let fixture = start_fixture().await?;
    let result = revoke_at_boundary(&fixture, Boundary::BeforeBatch).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn a_revocation_between_receipt_frames_preserves_only_the_committed_frame() -> Result<()> {
    let fixture = start_fixture().await?;
    let result = revoke_at_boundary(&fixture, Boundary::BetweenFrames).await;
    fixture.close().await?;
    result
}

enum Boundary {
    BeforeBatch,
    BetweenFrames,
}

async fn revoke_at_boundary(fixture: &Fixture, boundary: Boundary) -> Result<()> {
    use workspace_model::central_mail::{CentralMailAnswer, MessageRefusal};
    let target = workspace_ids::SessionRef {
        machine_id: INSTALLATION.parse()?,
        session_id: "receipt-revocation".to_owned().try_into()?,
    };
    let mut socket = fixture.connect().await?;
    receive(&mut socket).await?;
    let proof = super::delivery::register_delivery_session(fixture, &mut socket, &target).await?;
    let mut messages = Vec::new();
    for index in [81, 82] {
        let queued = super::delivery::mail_reply(&mut socket, &target, &proof, index, serde_json::json!({
            "kind":"sendMessage", "to":target, "body":"send before receipt", "delivery":"auto", "replyTo":null,
            "sentAt": chrono::DateTime::from_timestamp(signed::NOW_SECONDS, 0).ok_or("fixture time")?,
        })).await?;
        let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = queued else {
            return Err("test send did not queue".into());
        };
        if !matches!(receive(&mut socket).await?, central_link_protocol::LinkFrame::Data(DataFrame::Deliver { message, .. }) if message.message_id() == &message_id)
        {
            return Err("test send did not produce its own offer".into());
        }
        messages.push(message_id);
    }
    let organization = signed::ORGANIZATION.to_owned().try_into()?;
    let central = fixture.host.central(&organization).await?;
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
            let mut hold = central
                .runtime()
                .pause_points()
                .hold_central(fleet_runtime::PausePoint::BeforeReceiptTransaction);
            let frame = DataFrame::Receipts {
                correlation_id: correlation.clone(),
                receipts: ReceiptBatch::new(vec![refuse(first), refuse(second)])?,
            };
            send(&mut socket, &LinkFrame::Data(frame)).await?;
            hold.until_held().await;
            // The runtime owns the turn. Commit the enrollment end through the real store,
            // so only the transaction's recheck can cause the close.
            let ending =
                stored_ending_batch(INSTALLATION, fixture.enrollment_id.as_str(), "owner")?;
            let written = central.runtime().statement_host().run_batch(ending).await;
            hold.release();
            assert!(matches!(written?, BatchOutcome::Applied { .. }));
        }
        Boundary::BetweenFrames => {
            let private = reqwest::Client::builder()
                .no_proxy()
                .unix_socket(fixture.signin_socket.clone())
                .build()?;
            let public = fixture.client()?;
            let person_url = fixture
                .url(signed::ORGANIZATION)
                .strip_suffix("/link")
                .map(|origin| format!("{origin}/ws/web"))
                .ok_or("machine route fixture")?;
            let revocation = signed::RevocationJourney {
                private_client: &private,
                private_origin: "http://localhost",
                person_client: &public,
                person_url: &person_url,
                organization: signed::ORGANIZATION,
                now: signed::NOW_SECONDS,
            };
            let owner = revocation.prepare().await?;
            let mut held = central.runtime().pause_points().hold_engine(
                fleet_runtime::PausePoint::AfterEngineCommit,
                messages
                    .first()
                    .ok_or("the receipt prefix must have a message")?
                    .as_str(),
            );

            let frame = DataFrame::Receipts {
                correlation_id: correlation.clone(),
                receipts: ReceiptBatch::new(vec![refuse(first)])?,
            };
            send(&mut socket, &LinkFrame::Data(frame)).await?;
            held.until_held().await;
            let revoked = revocation
                .expect(
                    &owner,
                    fixture.enrollment_id.as_str(),
                    serde_json::json!({"result":"revoked"}),
                )
                .await;
            let next = DataFrame::Receipts {
                correlation_id: "019f0000-0000-7000-8000-00000000ce99".parse()?,
                receipts: ReceiptBatch::new(vec![refuse(second)])?,
            };
            let sent = send(&mut socket, &LinkFrame::Data(next)).await;
            held.release();
            revoked?;
            sent?;
        }
    }
    let mut may_ack_first = matches!(boundary, Boundary::BetweenFrames);
    loop {
        let frame = read_fixture_frame(&mut socket, "revoked receipt close").await?;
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

    for id in [first, second] {
        let rows = central
            .runtime()
            .statement_host()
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
