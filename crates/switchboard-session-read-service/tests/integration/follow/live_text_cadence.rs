use super::*;
#[tokio::test]
async fn saves_of_other_items_never_send_an_open_parts_text_ahead_of_its_cadence() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("cadence", Some(&a), true).await;
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened {
                item: reply("reply", 1, ""),
            },
        )
        .await;
    rig.writer
        .begin_live_part(
            &session.key,
            &"reply".parse().expect("item"),
            &"text".parse().expect("part"),
            LivePartKind::Text,
            1,
        )
        .expect("part");
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let mut follow = follow_after(&connection, &reader, &session, page.history_id, opened).await;
    let mut teller = Teller {
        rig: &rig,
        session: &session,
        told: String::new(),
    };

    // One second of injected time: a piece every 10 ms, another item saved every 30 ms.
    let mut unrelated_saves = 0;
    for index in 0..100_u64 {
        teller.tell(&format!("p{index} "));
        if index % 3 == 0 {
            rig.save(
                &session,
                finished(&format!("other-{index}"), 2 + index, "other"),
            )
            .await;
            unrelated_saves += 1;
        }
        rig.clock
            .advance(Duration::from_millis(10))
            .expect("advance");
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
    }
    let source = teller.told.clone();
    let finish = rig
        .save(
            &session,
            SessionLogEventPayload::ItemFinished {
                item: reply("reply", 1, &source),
            },
        )
        .await;

    let mut view = Rebuilt::new(None);
    view.until(&mut follow, &rig, finish).await;
    assert_eq!(view.text, source);
    assert_eq!(view.finished_body.as_deref(), Some(source.as_str()));
    assert!(
        view.additions <= 12,
        "about ten sends in one second, not one per unrelated save: {} sends, {unrelated_saves} \
         unrelated saves",
        view.additions
    );
}

/// Scheduler turns a stream gets to say something it has ready.
const PROMPT_TURNS: usize = 64;

#[tokio::test]
async fn an_approval_wait_for_the_open_item_never_sends_its_text_ahead_of_its_cadence() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("waiting", Some(&a), true).await;
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened {
                item: reply("reply", 1, ""),
            },
        )
        .await;
    rig.writer
        .begin_live_part(
            &session.key,
            &"reply".parse().expect("item"),
            &"text".parse().expect("part"),
            LivePartKind::Text,
            1,
        )
        .expect("part");
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let mut follow = follow_after(&connection, &reader, &session, page.history_id, opened).await;
    let mut view = Rebuilt::new(None);
    // The part was already open, empty, when this reader joined.
    view.apply(follow.next_frame().await.expect("the join's open text"));
    assert_eq!((view.open_texts, view.text.as_str()), (1, ""));
    let mut teller = Teller {
        rig: &rig,
        session: &session,
        told: String::new(),
    };
    teller.tell("Hel");
    assert_eq!(
        next_within_turns(&mut follow, PROMPT_TURNS).await,
        None,
        "told text waits for its send deadline"
    );

    // The item is still open while it waits for an approval: the wait records name it, and
    // neither sends its waiting text before the deadline.
    let wait = || ApprovalWaitRecord {
        private_ref: "wait-ref-reply".to_owned(),
        turn_id: Some("turn-1".parse().expect("turn")),
        item_id: Some("reply".parse().expect("item")),
    };
    let input = SessionLogSessionInput {
        session_key: session.key.clone(),
        agent_kind: None,
        agent_session_id: None,
    };
    rig.writer
        .force_wait_open(input, wait(), RUN.to_owned())
        .await
        .expect("wait opened");
    assert_wait_hint(&mut follow, opened + 1).await;
    assert_eq!(
        next_within_turns(&mut follow, PROMPT_TURNS).await,
        None,
        "a wait opened for the open item sends nothing early"
    );
    rig.writer
        .record_wait_closed(wait())
        .await
        .expect("wait closed");
    assert_wait_hint(&mut follow, opened + 2).await;
    assert_eq!(
        next_within_turns(&mut follow, PROMPT_TURNS).await,
        None,
        "a wait closed for the open item sends nothing early"
    );

    // At the deadline the waiting text is sent, once, from where the reader stands.
    rig.clock.advance(STEP).expect("advance");
    let sent = follow
        .next_frame()
        .await
        .expect("the text is sent at its deadline");
    assert!(
        matches!(&sent, FollowFrame::TextAddition { from_byte: 0, text, .. } if text == "Hel"),
        "{sent:?}"
    );
    view.apply(sent);

    teller.tell("lo");
    let source = teller.told.clone();
    let finish = rig
        .save(
            &session,
            SessionLogEventPayload::ItemFinished {
                item: reply("reply", 1, &source),
            },
        )
        .await;
    view.until(&mut follow, &rig, finish).await;
    assert_eq!(view.text, source);
    assert_eq!(view.finished_body.as_deref(), Some(source.as_str()));
    assert_eq!(
        view.additions, 2,
        "one send at the deadline, one at the finish"
    );
}

async fn assert_wait_hint(follow: &mut ReadFollow, position: u64) {
    let FollowFrame::Event {
        position: SessionPosition::SavedHistory { event, .. },
        record,
        ..
    } = follow.next_frame().await.expect("saved wait change")
    else {
        panic!("expected wait change before text deadline")
    };
    assert_eq!(event.get(), position);
    assert_eq!(
        record.payload,
        SessionEventPayload::ApprovalsChanged {
            turn_id: Some("turn-1".parse().expect("turn")),
        }
    );
}

#[tokio::test]
async fn both_read_versions_replace_the_open_tool_before_its_first_output() {
    use switchboard_session_payloads::{
        AssistantBody, BoundedText, ItemBody, ToolAction, ToolCall, ToolKind, ToolState,
    };
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("describe", Some(&a), true).await;
    let mut item = reply("reply", 1, "");
    let ItemBody::Assistant { body, .. } = &mut item.body else {
        panic!("assistant")
    };
    *body = AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            kind: ToolKind::Execute,
            source_name: None,
            title: Some(BoundedText::whole("Terminal")),
            action: ToolAction::NotReported,
            state: ToolState::Pending,
            locations: vec![],
            omitted_locations: None,
        }),
    };
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened { item: item.clone() },
        )
        .await;
    let mut followers = Vec::new();
    for read_version in [ReadContractVersion::V1, ReadContractVersion::V2] {
        let connection = rig.connect();
        let page = body_of(newest_page(&connection, &reader, &session, 5).await);
        let follow = connection
            .follow(
                &reader,
                FollowRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    start: FollowStart::AfterPage {
                        history_id: page.history_id,
                        as_of: opened.into(),
                    },
                    max_bytes: limit(1 << 20),
                    read_version,
                },
            )
            .await;
        followers.push((connection, follow));
    }
    let ItemBody::Assistant {
        body: AssistantBody::ToolCall { call },
        ..
    } = &mut item.body
    else {
        panic!("tool")
    };
    call.action = ToolAction::Shell {
        command: BoundedText::whole("pwd"),
        folder: None,
    };
    call.title = Some(BoundedText::whole("pwd"));
    let updated = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened { item: item.clone() },
        )
        .await;
    rig.writer
        .begin_live_part(
            &session.key,
            &item.id,
            &"text".parse().unwrap(),
            LivePartKind::ToolOutput,
            1,
        )
        .unwrap();
    rig.writer
        .append_live_text(&session.key, addition(1, 0, "abc"))
        .unwrap();
    for (_connection, mut follow) in followers {
        let FollowFrame::Event {
            position: SessionPosition::SavedHistory { event, .. },
            record,
            ..
        } = next_stepping_clock(&mut follow, &rig.clock, STEP).await
        else {
            panic!("description must arrive first")
        };
        assert_eq!(event.get(), updated);
        assert_eq!(
            record.payload,
            SessionEventPayload::Item {
                item: Box::new(item.clone())
            }
        );
        let mut view = Rebuilt::new(Some(TOOL_WINDOW));
        view.apply(next_stepping_clock(&mut follow, &rig.clock, STEP).await);
        assert_eq!(view.text, "abc");
        assert_eq!(view.additions, 1);
    }
}
