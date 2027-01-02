//! Drive the command and page ports over the same real writer. The second case
//! supplies oversized historical rows directly, bypassing the new producer.
use crate::support::command_rig::{MACHINE, RUN, Rig, TestSession, auto, local_owner, person};
use std::{num::NonZeroU32, sync::Arc};
use switchboard_session_calls::{
    CommandEnding, PageBody, PageEdge, PageRequest, PageResponse, PageSelector,
    ReadContractVersion, SearchHitRef, SessionCallResponse, SessionTargetError,
};
use switchboard_session_events::ITEM_LIMIT_BYTES;
use switchboard_session_log::{
    CommandEvent, ReceiptAction, SessionLogEventPayload, StoredSessionLogEvent,
};
use switchboard_session_payloads::{BoundedText, FirstSeenAtMs, Item, ItemBody, UserBody};
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{
    ApprovalWaitDisclosure, ReadConnection, ReadServiceParts, SessionReadService,
};
use workspace_ids::ApprovalRequestId;

const CAP: u32 = 512 * 1024;
pub(crate) struct NoApprovals;
impl ApprovalWaitDisclosure for NoApprovals {
    fn destination_request(&self, _: &VerifiedReadPrincipal, _: &str) -> Option<ApprovalRequestId> {
        None
    }
}

async fn request(
    connection: &ReadConnection,
    session: &TestSession,
    selector: PageSelector,
    bytes: u32,
    count: u32,
) -> PageResponse {
    connection
        .page(
            &local_owner(person(1)),
            PageRequest {
                side_lease_id: None,
                address: session.address.clone(),
                selector,
                max_bytes: NonZeroU32::new(bytes).expect("budget"),
                limit: NonZeroU32::new(count).expect("count"),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

fn page(response: PageResponse) -> PageBody {
    assert!(serde_json::to_vec(&response).expect("wire").len() <= CAP as usize);
    let SessionCallResponse::Ok { body, .. } = response else {
        panic!("page blocked: {response:?}")
    };
    assert!(!body.items.is_empty());
    body
}

async fn check_pages(rig: &Rig, session: &TestSession, expected: &[Item], quote_revision: u64) {
    let connection = SessionReadService::new(ReadServiceParts {
        writer: rig.writer.clone(),
        directory: rig.directory.clone(),
        disclosure: Arc::new(NoApprovals),
        gate: rig.gate.clone(),
        clock: rig.clock.clone(),
        machine_id: MACHINE.parse().expect("machine"),
        router_run_id: RUN.parse().expect("run"),
        limits: Default::default(),
    })
    .connect();
    let newest = page(request(&connection, session, PageSelector::Newest, CAP, 64).await);
    assert_eq!(newest.items, expected);
    let mut cursor = page(request(&connection, session, PageSelector::Newest, CAP, 1).await);
    let pin = cursor.pin_id.clone();
    let history_id = cursor.history_id.clone();
    let mut seen = cursor.items.clone();
    while let PageEdge::More { from } = cursor.older {
        let selector = PageSelector::OlderThan {
            pin_id: pin.clone(),
            before: from,
        };
        cursor = page(request(&connection, session, selector, CAP, 1).await);
        assert_eq!(cursor.pin_id, pin);
        seen.splice(0..0, cursor.items.iter().cloned());
        assert!(seen.len() <= expected.len());
    }
    assert_eq!(seen, expected);
    let mut forward = cursor.items;
    while let PageEdge::More { from } = cursor.newer {
        let selector = PageSelector::NewerThan {
            pin_id: pin.clone(),
            after: from,
        };
        cursor = page(request(&connection, session, selector, CAP, 1).await);
        assert_eq!(cursor.pin_id, pin);
        forward.extend(cursor.items);
        assert!(forward.len() <= expected.len());
    }
    assert_eq!(forward, expected);

    let quoted = expected.get(2).expect("quoted prompt");
    let around = PageSelector::Around {
        target: SearchHitRef {
            history_id,
            item_id: quoted.id.clone(),
            place: quoted.order,
            revision: quote_revision.into(),
        },
    };
    let whole = page(request(&connection, session, around.clone(), CAP, 64).await);
    assert_eq!(whole.items, expected);
    let small = request(&connection, session, around.clone(), 1, 1).await;
    let SessionCallResponse::TargetError {
        error: SessionTargetError::ItemTooLarge { needed_bytes },
        ..
    } = small
    else {
        panic!("expected exact size")
    };
    assert!(needed_bytes.get() <= CAP);
    let exact = request(&connection, session, around, needed_bytes.get(), 1).await;
    assert_eq!(
        serde_json::to_vec(&exact).expect("wire").len(),
        needed_bytes.get() as usize
    );
    assert_eq!(page(exact).items, std::slice::from_ref(quoted));
}

fn cases() -> [(String, Option<String>); 4] {
    [
        ("before".into(), None),
        (
            "label".into(),
            Some(format!(
                "{}é{}",
                "a".repeat(255),
                "b".repeat(600 * 1024 - 257)
            )),
        ),
        ("\"".repeat(320 * 1024), None),
        ("after".into(), None),
    ]
}

fn expected_message(text: &str, alias: Option<&str>) -> ItemBody {
    let text = if text.len() == 320 * 1024 {
        BoundedText::cut("\"".repeat(160 * 1024), (320_u64 * 1024).into()).expect("cut")
    } else {
        BoundedText::whole(text)
    };
    ItemBody::User {
        body: UserBody::Message {
            text,
            display_alias: alias.map(|_| "a".repeat(255)),
            sender: person(1).to_string(),
            body_ref: None,
        },
    }
}

#[tokio::test]
async fn delivered_oversized_prompts_keep_whole_receipts_and_readable_neighbours() {
    let rig = Rig::open().await;
    let session = rig.add_session("delivered", None).await;
    let mut expected = Vec::new();
    let mut quote_revision = 0;
    for (words, alias) in cases() {
        let id = rig.new_request_id();
        let mut command = rig.command(&session, &id, auto(&words));
        command.display_alias.clone_from(&alias);
        let ending = rig.ending(&local_owner(person(1)), command).await;
        let CommandEnding::Started { item_id, .. } = ending else {
            panic!("not delivered: {ending:?}")
        };
        let sent = rig.agent.prompt_for(&id).expect("delivered");
        assert_eq!(sent.text, words);
        let events = rig
            .writer
            .request_events(&session.key, id.as_str())
            .await
            .expect("request");
        let receipt = events
            .iter()
            .find_map(|row| match &row.record.payload {
                SessionLogEventPayload::Command {
                    command: CommandEvent::Received { receipt },
                } => Some(receipt),
                _ => None,
            })
            .expect("original receipt");
        let ReceiptAction::Prompt { prompt } = &receipt.action else {
            panic!("prompt receipt")
        };
        assert_eq!(prompt.display_alias, alias);
        let (number, item) = events
            .into_iter()
            .find_map(|row| match row.record.payload {
                SessionLogEventPayload::ItemFinished { item } => Some((row.event_number, item)),
                _ => None,
            })
            .expect("saved user item");
        assert_eq!(item.id, item_id);
        assert_eq!(item.body, expected_message(&words, alias.as_deref()));
        let ItemBody::User {
            body:
                UserBody::Message {
                    text,
                    display_alias,
                    ..
                },
        } = &item.body
        else {
            panic!("user message")
        };
        assert_eq!(text, &sent.user_message.text);
        assert_eq!(display_alias, &sent.user_message.display_alias);
        assert!(serde_json::to_vec(&item).expect("item").len() <= ITEM_LIMIT_BYTES);
        if text.is_cut() {
            quote_revision = number;
        }
        expected.push(item);
        rig.end_turn(&session).await;
    }
    assert_ne!(quote_revision, 0);
    check_pages(&rig, &session, &expected, quote_revision).await;
}

async fn stored(rig: &Rig, session: &TestSession) -> Vec<StoredSessionLogEvent> {
    rig.writer
        .durable_cut(&session.key, 0)
        .await
        .expect("read")
        .expect("log")
        .events
}

#[tokio::test]
async fn already_saved_oversized_messages_stay_readable_without_rewriting_events() {
    let rig = Rig::open().await;
    let session = rig.add_session("legacy", None).await;
    let mut expected = Vec::new();
    let mut events = Vec::new();
    for (place, (words, alias)) in (1_u64..).zip(cases()) {
        let mut item = Item {
            id: format!("old-{place}").parse().expect("id"),
            turn: None,
            order: place.into(),
            first_seen_at_ms: FirstSeenAtMs::try_from(123).expect("time"),
            body: ItemBody::User {
                body: UserBody::Message {
                    text: BoundedText::whole(&words),
                    display_alias: alias.clone(),
                    sender: person(1).to_string(),
                    body_ref: None,
                },
            },
        };
        if matches!(place, 2 | 3) {
            assert!(serde_json::to_vec(&item).expect("item").len() > CAP as usize);
        }
        events.push(
            rig.writer
                .new_event(SessionLogEventPayload::ItemFinished { item: item.clone() }),
        );
        item.body = expected_message(&words, alias.as_deref());
        expected.push(item);
    }
    rig.writer
        .commit_events(session.key.clone(), None, events)
        .await
        .expect("direct save");
    let original = stored(&rig, &session).await;
    check_pages(&rig, &session, &expected, 3).await;
    assert_eq!(stored(&rig, &session).await, original);
}

#[tokio::test]
async fn a_recording_wait_refreshes_only_drivers_without_moving_the_saved_head() {
    use crate::support::command_rig::{driver, queue, reader, turn, workspace};
    use switchboard_session_calls::{
        FollowFrame, FollowRequest, FollowStart, RequestStatusOutcome, SessionPosition,
    };
    use switchboard_session_payloads::{CommandRefusalCode, SessionEventPayload, WaitingReason};
    use switchboard_session_ports::FollowFrames;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("recording", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let observer = reader(person(2), &shared);
    let connection = SessionReadService::with_waiting_reasons(
        ReadServiceParts {
            writer: rig.writer.clone(),
            directory: rig.directory.clone(),
            disclosure: Arc::new(NoApprovals),
            gate: rig.gate.clone(),
            clock: rig.clock.clone(),
            machine_id: MACHINE.parse().unwrap(),
            router_run_id: RUN.parse().unwrap(),
            limits: Default::default(),
        },
        Some(Arc::new(rig.service.clone())),
    )
    .connect();
    rig.agent.begin_turn(turn("busy"));
    let id = rig.new_request_id();
    assert!(matches!(
        rig.ending(&sender, rig.command(&session, &id, queue("keep")))
            .await,
        CommandEnding::Queued { .. }
    ));
    let page_request = |read_version| PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector: PageSelector::Newest,
        read_version,
        max_bytes: NonZeroU32::new(CAP).unwrap(),
        limit: NonZeroU32::MIN,
    };
    let SessionCallResponse::Ok {
        body,
        waiting_prompts,
        ..
    } = connection
        .page(&sender, page_request(ReadContractVersion::V2))
        .await
    else {
        panic!("page")
    };
    assert_eq!(waiting_prompts[0].reason, Some(WaitingReason::TurnRunning));
    let watch = |read_version| FollowRequest {
        side_lease_id: None,
        address: session.address.clone(),
        read_version,
        max_bytes: NonZeroU32::new(CAP).unwrap(),
        start: FollowStart::AfterPage {
            history_id: body.history_id.clone(),
            as_of: body.as_of,
        },
    };
    let mut live = connection
        .follow(&sender, watch(ReadContractVersion::V2))
        .await;
    let mut old = connection
        .follow(&sender, watch(ReadContractVersion::V1))
        .await;
    let mut restricted = connection
        .follow(&observer, watch(ReadContractVersion::V2))
        .await;
    rig.agent
        .refuse_new_work(CommandRefusalCode::RecordingBehind);
    rig.end_turn(&session).await;
    let hint = live.next_frame().await.unwrap();
    assert_eq!(
        serde_json::to_string(&hint).unwrap(),
        r#"{"kind":"waitingListChanged","ordinal":1}"#
    );
    let observed =
        switchboard_session_read_service::WaitingReasonPort::subscribe(&rig.service, &session.key);
    rig.service.dispatch_waiting(&session.key).await;
    assert!(!observed.has_changed().unwrap(), "duplicate recording wait");
    assert_eq!(rig.newest(&session).await, body.as_of.get());
    for (who, version, reason) in [
        (
            &sender,
            ReadContractVersion::V2,
            Some(WaitingReason::RecordingBehind),
        ),
        (&sender, ReadContractVersion::V1, None),
        (&observer, ReadContractVersion::V2, None),
    ] {
        let SessionCallResponse::Ok {
            waiting_prompts, ..
        } = connection.page(who, page_request(version)).await
        else {
            panic!("list")
        };
        assert_eq!(waiting_prompts[0].reason, reason);
        assert_eq!(waiting_prompts[0].version.get(), 1);
    }
    assert!(matches!(
        rig.outcome(&sender, &session, &id).await,
        RequestStatusOutcome::OnRecord {
            waiting_reason: Some(WaitingReason::RecordingBehind),
            ..
        }
    ));
    rig.agent.refuse_new_work(CommandRefusalCode::SessionEnded);
    rig.service.dispatch_waiting(&session.key).await;
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .unwrap()
            .unwrap()
            .refusal,
        Some(CommandRefusalCode::SessionEnded)
    );
    for (follow, anonymous) in [(&mut old, false), (&mut restricted, true)] {
        let Some(FollowFrame::Event {
            ordinal,
            position: SessionPosition::SavedHistory { event, .. },
            record,
        }) = follow.next_frame().await
        else {
            panic!("saved event only")
        };
        assert_eq!(u32::from(ordinal), 1);
        assert_eq!(event.get(), body.as_of.get() + 1);
        assert_eq!(
            matches!(record.payload, SessionEventPayload::ReceiptStep),
            anonymous
        );
    }
    // The same recording refusal cannot send a second invalidation before the next save.
    let mut hints = 0;
    for _ in 0..2 {
        match live.next_frame().await.unwrap() {
            FollowFrame::WaitingListChanged { .. } => hints += 1,
            FollowFrame::Event { .. } => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(hints <= 1);
}

#[derive(Default)]
struct StageMemory {
    pieces: usize,
    address: usize,
    length: usize,
    peak_capacity: usize,
    relocated_bytes: usize,
}

#[derive(Default)]
struct UploadProbe(std::sync::Mutex<StageMemory>);

impl switchboard_session_command_service::CommandStepProbe for UploadProbe {
    fn reached(&self, _: switchboard_session_command_service::CommandStep) {}

    fn stage_buffer(&self, address: usize, len: usize, capacity: usize) {
        let mut stats = self.0.lock().expect("statistics");
        if stats.address != address {
            stats.relocated_bytes += stats.length;
        }
        stats.address = address;
        stats.length = len;
        stats.peak_capacity = stats.peak_capacity.max(capacity);
        stats.pieces += 1;
    }
}

#[tokio::test]
async fn ten_mib_attachment_uses_linear_stage_memory_and_only_its_label_travels_in_pages() {
    use crate::support::command_rig::{count_rows, driver, turn, workspace};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let probe = Arc::new(UploadProbe::default());
    let rig = Rig::open_with_steps(probe.clone()).await;
    let shared = workspace(1);
    let session = rig.add_session("large-image", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let mut raw = b"\x89PNG\r\n\x1a\n".to_vec();
    raw.resize(10 * 1024 * 1024, 0);
    let id = crate::attachment_history::upload_bytes(&rig, &session, &sender, &raw).await;
    {
        let stats = probe.0.lock().expect("statistics");
        eprintln!(
            "attachment raw={} encoded={} pieces={} peak_stage_capacity={} relocated_prefix_bytes={}",
            raw.len(),
            stats.length,
            stats.pieces,
            stats.peak_capacity,
            stats.relocated_bytes
        );
        assert_eq!(stats.length, 13_981_016);
        assert_eq!(stats.pieces, 854);
        assert!(stats.peak_capacity >= stats.length && stats.peak_capacity <= 2 * stats.length);
        // Moving the entire prefix on every append would cost hundreds of file lengths.
        assert!(stats.relocated_bytes <= 2 * stats.length);
    }
    assert_eq!(
        count_rows(
            &rig.path,
            "SELECT count(*) FROM session_attachments WHERE length(body)=10485760"
        )
        .await,
        1
    );
    let connection = SessionReadService::new(ReadServiceParts {
        writer: rig.writer.clone(),
        directory: rig.directory.clone(),
        disclosure: Arc::new(NoApprovals),
        gate: rig.gate.clone(),
        clock: rig.clock.clone(),
        machine_id: MACHINE.parse().expect("machine"),
        router_run_id: RUN.parse().expect("run"),
        limits: Default::default(),
    })
    .connect();
    rig.agent.begin_turn(turn("running"));
    let request_id = rig.new_request_id();
    let command = rig.command(
        &session,
        &request_id,
        crate::attachment_history::action(&id, true),
    );
    assert!(matches!(
        rig.ending(&sender, command).await,
        CommandEnding::Queued { .. }
    ));
    for queued in [true, false] {
        if !queued {
            rig.end_turn(&session).await;
        }
        let response = connection
            .page(
                &sender,
                PageRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    selector: PageSelector::Newest,
                    read_version: ReadContractVersion::V2,
                    max_bytes: NonZeroU32::new(CAP).expect("cap"),
                    limit: NonZeroU32::MIN,
                },
            )
            .await;
        let wire = serde_json::to_string(&response).expect("page");
        assert!(wire.len() < CAP as usize);
        assert!(wire.contains("[image: image.png, 10.5 MB]"), "{wire}");
        assert!(!wire.contains("iVBORw0KGgo"));
        let SessionCallResponse::Ok {
            waiting_prompts,
            body,
            ..
        } = response
        else {
            panic!("page unavailable")
        };
        assert_eq!(waiting_prompts.len(), usize::from(queued));
        if !queued {
            assert!(!body.items.is_empty());
        }
    }
    let prompt = rig.agent.prompt_for(&request_id).expect("placed");
    let [file] = prompt.attachments.as_slice() else {
        panic!("missing image")
    };
    assert_eq!(
        STANDARD.decode(&file.encoded).expect("image").as_slice(),
        raw.as_slice()
    );
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}
