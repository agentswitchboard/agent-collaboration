//! Receipt results and committed storage observed through both machine sockets.
use super::super::{
    BoundSession, MACHINE_B, PortableSessionFixture, Result, WebSocket,
    advance_keeping_links_alive, call_central, queue_direct_mail_id, receive_delivery,
    receive_frame, register_ordinary, send_machine_frame, text, utc, uuid_key,
};
use super::{recipient, seed_notices, write_rows};
use central_link_protocol::{
    AttachmentGeneration, DataFrame, LinkFrame, Receipt, ReceiptBatch, ReceiptKind, ReceiptResult,
};
use central_storage::{SqlValue, Statement};
use workspace_ids::MessageId;
use workspace_model::{Timestamp, central_mail::MessageRefusal};

pub trait ReceiptFixture: PortableSessionFixture {
    fn counts(&self) -> impl Future<Output = Result<(usize, usize, Option<usize>)>>;
    fn arm_claim(&self, id: MessageId) -> impl Future<Output = Result<()>>;
    fn retained(&self) -> impl Future<Output = Result<bool>>;
    fn fail_step(&self) -> impl Future<Output = Result<()>>;
    fn lose_answer(&self) -> impl Future<Output = Result<()>>;
    fn alarm(&self) -> impl Future<Output = Result<Option<i64>>>;
    fn drop_alarm(&self) -> impl Future<Output = Result<()>>;
}

struct Mailbox {
    target: BoundSession,
    socket: WebSocket,
    ids: Vec<MessageId>,
    now: Timestamp,
}

impl Mailbox {
    async fn open(fixture: &impl ReceiptFixture, direct: u32) -> Result<Self> {
        let target = recipient(fixture).await?;
        let mut socket = fixture
            .connect_machine(&fixture.machine_a()?.bearer, &[])
            .await?;
        let machine = fixture
            .enroll_machine(MACHINE_B, &uuid_key(0xf607), true)
            .await?;
        let mut sender_socket = fixture.connect_machine(&machine.bearer, &[]).await?;
        let sender = register_ordinary(
            &mut sender_socket,
            &fixture.organization_id()?,
            &fixture.workspace_id()?,
            &machine,
            "sender",
            0xf608,
        )
        .await?;
        let now = utc(fixture.now_seconds())?;
        let mut ids = vec![];
        for index in 0..direct {
            let id = queue_direct_mail_id(
                &mut sender_socket,
                &sender,
                &target.address,
                "batch",
                now,
                0x13000 + index * 2,
            )
            .await?;
            let (message, generation) = receive_delivery(&mut socket).await?;
            assert_eq!(message.message_id(), &id);
            assert_eq!(generation, Some(target.generation));
            ids.push(id);
        }
        // Seed after welcome so these rows cannot be mistaken for claimed direct offers.
        seed_notices(fixture, &target, 1, 4, true).await?;
        write_rows(fixture,"UPDATE mail_messages SET message_kind='wake',body=?1,source_change_id=NULL,recipient_actor=NULL,source_workspace_id=NULL,source_thread_id=NULL WHERE message_id=?2",
            vec![text(&serde_json::json!({"kind":"wake","wakeId":uuid_key(0xb001),"text":"batch wake"}).to_string()),text(&uuid_key(4))],1).await?;
        Ok(Self {
            target,
            socket,
            ids,
            now,
        })
    }

    async fn fire_wake(&mut self, fixture: &impl ReceiptFixture) -> Result<MessageId> {
        use central_link_protocol::{
            CentralLinkRpc, TypedCallResult,
            wake_rpc::{WakeCommandRpc, WakeSessionCall},
        };
        use workspace_model::s4a_wake_wire::{WakeAnswer, WakeResult};
        let due = (fixture.now_seconds().div_euclid(300) + 2) * 300;
        let request = WakeSessionCall {
            session_id: self.target.central_session_id.clone(),
            secret: self.target.secret.clone(),
            input: serde_json::from_value(serde_json::json!({
                "kind":"send", "operationId":uuid_key(0xd328), "target":self.target.address,
                "timing":{"kind":"at","at":utc(due)?}, "expiry":{"kind":"none"},
                "text":"receipt handover", "deliveryMode":"auto","onExisting":"refuse"
            }))?,
        };
        let TypedCallResult::Answered { reply } = call_central::<WakeCommandRpc>(
            &mut self.socket,
            fixture.organization_id()?,
            request,
            0xd32a,
        )
        .await?
        else {
            return Err("wake request was not answered".into());
        };
        let response = WakeCommandRpc::take_reply(reply).ok_or("expected wake reply")?;
        let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) = response.body.result else {
            return Err("expected a new wake".into());
        };
        let machine = fixture.machine_a()?;
        advance_keeping_links_alive(fixture, due, &mut [(&machine, &mut self.socket)]).await?;
        fixture.observe_due_alarm().await?;
        self.now = utc(fixture.now_seconds())?;
        let (message, generation) = receive_delivery(&mut self.socket).await?;
        assert_eq!(generation, Some(self.target.generation));
        let id = message.message_id().clone();
        let rows=fixture.read(Statement{
            sql:"SELECT state FROM automation_wake_deliveries WHERE wake_id=?1 AND mail_message_id=?2",
            args:vec![text(&wake_id.to_string()),text(id.as_str())],
        }).await?;
        assert_eq!(rows.rows, [[text("dispatching")]]);
        Ok(id)
    }

    fn receipt(&self, id: MessageId, kind: ReceiptKind) -> Receipt {
        Receipt {
            message_id: id,
            kind,
            target_generation: Some(AttachmentGeneration::INITIAL),
        }
    }

    fn delivered(&self, id: MessageId) -> Receipt {
        self.receipt(
            id,
            ReceiptKind::Delivered {
                arrived_at: self.now,
            },
        )
    }

    fn seen(&self, id: MessageId) -> Receipt {
        self.receipt(
            id,
            ReceiptKind::Seen {
                completed_at: self.now,
            },
        )
    }

    fn refused(&self, id: MessageId) -> Receipt {
        self.receipt(
            id,
            ReceiptKind::Refused {
                reason: MessageRefusal::UnknownSession,
            },
        )
    }

    async fn submit(&mut self, items: Vec<Receipt>, key: u32) -> Result<Vec<ReceiptResult>> {
        let correlation = uuid_key(key).parse::<central_link_protocol::CorrelationId>()?;
        send_machine_frame(
            &mut self.socket,
            LinkFrame::Data(DataFrame::Receipts {
                correlation_id: correlation.clone(),
                receipts: ReceiptBatch::new(items)?,
            }),
        )
        .await?;
        let LinkFrame::Data(DataFrame::ReceiptResults {
            correlation_id,
            results,
        }) = receive_frame(&mut self.socket).await?
        else {
            return Err("receipt results missing".into());
        };
        assert_eq!(correlation_id, correlation);
        Ok(results)
    }
}

async fn state(fixture: &impl ReceiptFixture, id: &MessageId) -> Result<Vec<SqlValue>> {
    let mut rows=fixture.read(Statement {
        sql:"SELECT state,failure_reason,delivered_arrived_at,seen_completed_at,deadline_settled_at,updated_at,(SELECT COUNT(*) FROM mail_messages o WHERE o.message_kind='deliveryOutcome' AND json_extract(o.body,'$.messageId')=m.message_id),(SELECT COUNT(*) FROM engine_due_entries d WHERE d.subject_key=m.message_id) FROM mail_messages m WHERE message_id=?",
        args:vec![text(id.as_str())],
    }).await?.rows;
    rows.pop().ok_or_else(|| "missing receipt row".into())
}

pub async fn mixed_frame(fixture: &impl ReceiptFixture) -> Result<()> {
    use ReceiptResult::{AlreadySettled, NoSuchMessage, NotApplicable, Recorded};
    let mut batch = Mailbox::open(fixture, 12).await?;
    let wake = batch.fire_wake(fixture).await?;
    let mut items = vec![];
    for (index, id) in batch.ids.iter().enumerate() {
        items.push(if index % 2 == 0 {
            batch.delivered(id.clone())
        } else {
            batch.refused(id.clone())
        });
    }
    let notice: MessageId = uuid_key(1).parse()?;
    items.extend([
        batch.seen(batch.ids.get(1).ok_or("second message")?.clone()),
        batch.delivered(wake.clone()),
        batch.seen(wake.clone()),
        batch.delivered(uuid_key(2).parse()?),
        batch.seen(notice.clone()),
        batch.seen(uuid_key(99).parse()?),
    ]);
    let mut expected = vec![Recorded; 12];
    expected.extend([
        AlreadySettled,
        Recorded,
        Recorded,
        Recorded,
        NotApplicable,
        NoSuchMessage,
    ]);
    fixture.arm_claim(notice.clone()).await?;
    let before = fixture.counts().await?;
    assert_eq!(batch.submit(items, 0xd001).await?, expected);
    let after = fixture.counts().await?;
    assert_eq!(after.0 - before.0, 1);
    assert_eq!(after.1 - before.1, 1);
    if let (Some(start), Some(end)) = (before.2, after.2) {
        assert!(end - start <= 1);
    }
    assert!(fixture.retained().await?);
    assert_eq!(
        state(fixture, &notice).await?.first(),
        Some(&text("queued"))
    );
    assert_eq!(state(fixture, &wake).await?.first(), Some(&text("seen")));
    let delivery = fixture
        .read(Statement {
            sql: "SELECT state FROM automation_wake_deliveries WHERE mail_message_id=?",
            args: vec![text(wake.as_str())],
        })
        .await?;
    assert_eq!(delivery.rows, [[text("accepted")]]);
    eprintln!("mixed receipts=18 counts {before:?} -> {after:?}");
    Ok(())
}

pub async fn corrupt_prefix(fixture: &mut impl ReceiptFixture) -> Result<()> {
    use reqwest_websocket::Message;
    let mut batch = Mailbox::open(fixture, 4).await?;
    let bad = batch.ids.get(2).ok_or("missing corrupt target")?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET sender=x'01' WHERE message_id=?1",
        vec![text(bad.as_str())],
        1,
    )
    .await?;
    let items = batch
        .ids
        .iter()
        .map(|id| batch.refused(id.clone()))
        .collect();
    let before = fixture.counts().await?;
    send_machine_frame(
        &mut batch.socket,
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id: uuid_key(0xd002).parse()?,
            receipts: ReceiptBatch::new(items)?,
        }),
    )
    .await?;
    let close =
        crate::fixture_link_reader::read_fixture_frame(&mut batch.socket, "corrupt receipt")
            .await?;
    assert!(
        matches!(close, Some(Ok(Message::Close{code,..})) if u16::from(code)==1011),
        "{close:?}"
    );
    let after = fixture.counts().await?;
    assert_eq!((after.0 - before.0, after.1 - before.1), (4, 1));
    drop(batch.socket);
    fixture.reopen_store().await?;
    for (index, id) in batch.ids.iter().enumerate() {
        let row = state(fixture, id).await?;
        let committed = index < 2;
        assert_eq!(
            row.first(),
            Some(&text(if committed { "refused" } else { "queued" }))
        );
        assert_eq!(
            row.get(6),
            Some(&SqlValue::Integer(i64::from(committed).try_into()?))
        );
    }
    Ok(())
}

pub async fn transient_retry(fixture: &impl ReceiptFixture) -> Result<()> {
    let mut batch = Mailbox::open(fixture, 3).await?;
    let items = batch
        .ids
        .iter()
        .map(|id| batch.refused(id.clone()))
        .collect();
    fixture.fail_step().await?;
    let before = fixture.counts().await?;
    assert_eq!(
        batch.submit(items, 0xd003).await?,
        [ReceiptResult::Recorded; 3]
    );
    let after = fixture.counts().await?;
    assert_eq!((after.0 - before.0, after.1 - before.1), (4, 1));
    for id in &batch.ids {
        let row = state(fixture, id).await?;
        assert_eq!(row.first(), Some(&text("refused")));
        assert_eq!(row.get(6), Some(&SqlValue::Integer(1_i64.try_into()?)));
    }
    Ok(())
}

pub async fn answer_lost(fixture: &impl ReceiptFixture) -> Result<()> {
    let mut batch = Mailbox::open(fixture, 1).await?;
    // Expiry writes cancelled rows, so replay has no newly applied item.
    let now = batch
        .now
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    write_rows(
        fixture,
        "UPDATE mail_messages SET delivery_window_ends_at=?1 WHERE message_id IN (?2,?3)",
        vec![text(&now), text(&uuid_key(1)), text(&uuid_key(2))],
        2,
    )
    .await?;
    let expected = fixture.alarm().await?.ok_or("direct due alarm missing")?;
    fixture.drop_alarm().await?;
    assert_eq!(fixture.alarm().await?, None);
    fixture.lose_answer().await?;
    let before = fixture.counts().await?;
    let items = vec![
        batch.delivered(uuid_key(1).parse()?),
        batch.delivered(uuid_key(2).parse()?),
    ];
    assert_eq!(
        batch.submit(items, 0xd004).await?,
        [ReceiptResult::AlreadySettled; 2]
    );
    let after = fixture.counts().await?;
    assert_eq!((after.0 - before.0, after.1 - before.1), (3, 1));
    assert_eq!(fixture.alarm().await?, Some(expected));
    for n in 1..=2 {
        let row = state(fixture, &uuid_key(n).parse()?).await?;
        assert_eq!(row.first(), Some(&text("cancelled")));
        assert_eq!(row.get(1), Some(&text("expired24Hours")));
    }
    Ok(())
}

pub async fn receipt_parity(fixture: &impl ReceiptFixture, choices: &[u8]) -> Result<()> {
    let mut batch = Mailbox::open(fixture, 4).await?;
    write_rows(fixture,"UPDATE mail_messages SET message_kind='wake',body=?1,source_change_id=NULL,recipient_actor=NULL,source_workspace_id=NULL,source_thread_id=NULL WHERE message_id=?2",
        vec![text(&serde_json::json!({"kind":"wake","wakeId":uuid_key(0xb002),"text":"second wake"}).to_string()),text(&uuid_key(3))],1).await?;
    let [first, second, third, fourth] = batch.ids.as_slice() else {
        return Err("four direct messages".into());
    };
    let left = [
        first.clone(),
        second.clone(),
        uuid_key(1).parse()?,
        uuid_key(4).parse()?,
    ];
    let right = [
        third.clone(),
        fourth.clone(),
        uuid_key(2).parse()?,
        uuid_key(3).parse()?,
    ];
    let sequence = |[direct, other, notice, wake]: &[MessageId; 4]| -> Result<Vec<Receipt>> {
        let mut stale = batch.delivered(direct.clone());
        stale.target_generation = Some(AttachmentGeneration::try_from(2_i64)?);
        let alphabet = [
            batch.delivered(direct.clone()),
            batch.seen(direct.clone()),
            batch.refused(direct.clone()),
            batch.refused(other.clone()),
            batch.delivered(uuid_key(98).parse()?),
            stale,
            batch.seen(notice.clone()),
            batch.delivered(notice.clone()),
            batch.delivered(wake.clone()),
            batch.seen(wake.clone()),
            batch.refused(wake.clone()),
        ];
        choices
            .iter()
            .map(|n| {
                alphabet
                    .get(usize::from(*n))
                    .cloned()
                    .ok_or_else(|| "bad draw".into())
            })
            .collect()
    };
    let singletons = sequence(&left)?;
    let grouped = sequence(&right)?;
    let mut results = vec![];
    for (index, receipt) in singletons.into_iter().enumerate() {
        results.extend(
            batch
                .submit(vec![receipt], 0xe000 + u32::try_from(index)?)
                .await?,
        );
    }
    let actual = batch.submit(grouped, 0xe100).await?;
    assert_eq!(actual, results);
    for (one, many) in left.iter().zip(&right) {
        assert_eq!(state(fixture, one).await?, state(fixture, many).await?);
    }
    eprintln!("receipt choices {choices:?}, answers {actual:?}");
    Ok(())
}
