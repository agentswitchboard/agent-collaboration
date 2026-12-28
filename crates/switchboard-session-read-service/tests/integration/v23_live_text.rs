//! V23 (R37, D22, D39): live text coalesces without being saved. Readers joining
//! at different times reconstruct each part once, with a 16 KiB tool window.
//! Neither saves nor approval waits may advance the live text cadence.

use std::sync::Arc;
use std::time::Duration;

use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, ReadContractVersion, SessionPosition,
};
use switchboard_session_events::{
    ApprovalWaitRecord, LivePartKind, LiveTextAddition, LiveTextRefusal,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogSessionInput};
use switchboard_session_payloads::{ItemId, PartId, SessionEventPayload};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};
use workspace_ids::HistoryId;

use crate::support::{
    RUN, Rig, TestSession, body_of, finished, limit, newest_page, next_stepping_clock,
    next_within_turns, person, reply, text_of, ticket_reader, workspace,
};

const STEP: Duration = Duration::from_millis(100);
const TOOL_WINDOW: usize = 16 * 1024;

async fn follow_after(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    history_id: HistoryId,
    as_of: u64,
) -> ReadFollow {
    connection
        .follow(
            principal,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::AfterPage {
                    history_id,
                    as_of: as_of.into(),
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

/// What one reader holds of the item "reply"'s part "text", rebuilt from its frames by
/// absolute byte offset. A windowed part (a running tool's output) keeps only its newest
/// bytes, and a later start offset means older bytes were dropped.
struct Rebuilt {
    window: Option<usize>,
    text: String,
    end: usize,
    revision: Option<u32>,
    open_texts: usize,
    additions: usize,
    finished_body: Option<String>,
}

impl Rebuilt {
    fn new(window: Option<usize>) -> Self {
        Self {
            window,
            text: String::new(),
            end: 0,
            revision: None,
            open_texts: 0,
            additions: 0,
            finished_body: None,
        }
    }

    fn check_ids(item_id: &ItemId, part_id: &PartId) {
        assert_eq!(
            item_id.as_str(),
            "reply",
            "the text belongs to the item it was told for"
        );
        assert_eq!(part_id.as_str(), "text", "and to its part");
    }

    fn keep_window(&mut self) {
        if let Some(window) = self.window
            && self.text.len() > window
        {
            let mut start = self.text.len() - window;
            while !self.text.is_char_boundary(start) {
                start += 1;
            }
            self.text = self.text.split_off(start);
        }
    }

    fn apply(&mut self, frame: FollowFrame) -> Option<u64> {
        match frame {
            FollowFrame::OpenText {
                item_id,
                part_id,
                part_revision,
                text,
                ..
            } => {
                Self::check_ids(&item_id, &part_id);
                self.open_texts += 1;
                self.revision = Some(part_revision);
                self.text = text.text().to_owned();
                self.end = text.full_bytes().map_or(self.text.len(), |full| {
                    usize::try_from(full.get()).expect("size")
                });
                None
            }
            FollowFrame::TextAddition {
                item_id,
                part_id,
                part_revision,
                from_byte,
                text,
                ..
            } => {
                Self::check_ids(&item_id, &part_id);
                if self.revision != Some(part_revision) {
                    self.revision = Some(part_revision);
                    self.text.clear();
                    self.end = 0;
                }
                let from = usize::try_from(from_byte).expect("offset");
                if self.window.is_none() {
                    assert_eq!(
                        from, self.end,
                        "every addition continues where the text ends"
                    );
                }
                assert!(
                    from >= self.end,
                    "no addition repeats text the reader holds"
                );
                if from > self.end {
                    // Older bytes of a windowed part were dropped before this send.
                    self.text.clear();
                }
                self.text.push_str(&text);
                self.end = from + text.len();
                self.keep_window();
                self.additions += 1;
                None
            }
            FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                record,
                ..
            } => {
                let SessionEventPayload::Item { item } = record.payload else {
                    return Some(event.get());
                };
                if item.id.as_str() == "reply" {
                    self.finished_body = Some(text_of(&item).to_owned());
                }
                Some(event.get())
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }

    /// Applies frames until saved event `through` arrives.
    async fn until(&mut self, follow: &mut ReadFollow, rig: &Rig, through: u64) {
        while self.apply(next_stepping_clock(follow, &rig.clock, STEP).await) != Some(through) {}
    }
}

fn addition(revision: u32, from: usize, text: &str) -> LiveTextAddition {
    LiveTextAddition {
        item_id: "reply".parse().expect("item"),
        part_id: "text".parse().expect("part"),
        part_revision: revision,
        from_byte: u32::try_from(from).expect("offset"),
        text: text.to_owned(),
    }
}

/// Tells pieces of one part's text in order.
struct Teller<'rig> {
    rig: &'rig Rig,
    session: &'rig TestSession,
    told: String,
}

impl Teller<'_> {
    fn tell(&mut self, piece: &str) {
        self.rig
            .writer
            .append_live_text(&self.session.key, addition(1, self.told.len(), piece))
            .expect("told");
        self.told.push_str(piece);
    }
}

#[tokio::test]
async fn a_reader_from_the_start_and_one_joining_mid_item_rebuild_the_same_text_once() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("live", Some(&a), true).await;
    let item: ItemId = "reply".parse().expect("item");
    let part: PartId = "text".parse().expect("part");
    let early = rig.connect();
    let empty_page = body_of(newest_page(&early, &reader, &session, 5).await);
    let mut first = follow_after(&early, &reader, &session, empty_page.history_id, 0).await;

    // Text told before the item's opening event is saved is held, not lost (D39).
    rig.writer
        .begin_live_part(&session.key, &item, &part, LivePartKind::Text, 1)
        .expect("part");
    let mut teller = Teller {
        rig: &rig,
        session: &session,
        told: String::new(),
    };
    teller.tell("Hel");
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened {
                item: reply("reply", 1, ""),
            },
        )
        .await;
    for piece in ["lo", ", w", "or"] {
        teller.tell(piece);
    }

    // The second reader pages: the page never shows text in progress.
    let late = Arc::new(rig.connect());
    let page = body_of(newest_page(&late, &reader, &session, 5).await);
    assert_eq!(page.as_of.get(), opened);
    assert_eq!(
        text_of(&page.items[0]),
        "",
        "a pinned page never merges in text being written"
    );
    // Text between its page and its join is in the join's whole text.
    teller.tell("ld");
    // Text inside its join, after the writer's cut and before its stream starts, comes on the
    // stream once.
    let held = rig.gate.follow_join_hold().hold().await;
    let joining = {
        let (late, reader, session) = (Arc::clone(&late), reader.clone(), session.clone());
        let history_id = page.history_id.clone();
        tokio::spawn(
            async move { follow_after(&late, &reader, &session, history_id, opened).await },
        )
    };
    rig.gate.follow_join_hold().until_waiting(1).await;
    teller.tell(" — ");
    drop(held);
    let mut second = joining.await.expect("task");
    for piece in ["fine", "!"] {
        teller.tell(piece);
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

    let mut from_start = Rebuilt::new(None);
    from_start.until(&mut first, &rig, finish).await;
    let mut joined = Rebuilt::new(None);
    joined.until(&mut second, &rig, finish).await;

    assert_eq!(
        from_start.open_texts, 0,
        "a reader there from the start needs no whole text"
    );
    assert_eq!(
        joined.open_texts, 1,
        "a reader joining mid-item gets the whole text once"
    );
    for (who, rebuilt) in [
        ("from the start", &from_start),
        ("joined mid-item", &joined),
    ] {
        assert_eq!(rebuilt.text, source, "{who}: nothing lost or doubled");
        assert_eq!(
            rebuilt.finished_body.as_deref(),
            Some(source.as_str()),
            "{who}"
        );
        assert!(
            rebuilt.additions < 8,
            "{who}: additions are coalesced ({} sends for 8 pieces)",
            rebuilt.additions
        );
    }
    assert_eq!(
        rig.writer
            .append_live_text(&session.key, addition(1, source.len(), "late")),
        Err(LiveTextRefusal::ItemFinished),
        "text for a finished item is refused"
    );
    assert_eq!(
        rig.writer
            .begin_live_part(&session.key, &item, &part, LivePartKind::Text, 1),
        Err(LiveTextRefusal::ItemFinished)
    );
}

/// The newest `window` bytes of `text`.
fn newest(text: &str, window: usize) -> &str {
    text.get(text.len().saturating_sub(window)..)
        .expect("the test's text is ASCII")
}

#[tokio::test]
async fn a_running_tools_output_keeps_its_newest_16_kib_for_attached_and_late_readers() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("tool", Some(&a), true).await;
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
            LivePartKind::ToolOutput,
            1,
        )
        .expect("part");
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let mut attached = follow_after(
        &connection,
        &reader,
        &session,
        page.history_id.clone(),
        opened,
    )
    .await;
    let mut attached_view = Rebuilt::new(Some(TOOL_WINDOW));
    // The part was already open, empty, when this reader joined.
    attached_view.apply(next_stepping_clock(&mut attached, &rig.clock, STEP).await);
    assert_eq!(
        (attached_view.open_texts, attached_view.text.as_str()),
        (1, "")
    );
    let mut teller = Teller {
        rig: &rig,
        session: &session,
        told: String::new(),
    };
    // Unequal chunks, each told whole and each recognizable by its letter and its marker.
    let chunk =
        |letter: char, bytes: usize| format!("<{letter}>{}", letter.to_string().repeat(bytes));
    for (letter, bytes) in [('a', 3_000), ('b', 5_000), ('c', 7_000), ('d', 9_000)] {
        teller.tell(&chunk(letter, bytes));
        // The attached reader takes each send before the next chunk.
        let frame = next_stepping_clock(&mut attached, &rig.clock, STEP).await;
        attached_view.apply(frame);
        assert_eq!(
            attached_view.text,
            newest(&teller.told, TOOL_WINDOW),
            "after <{letter}>"
        );
    }

    // A reader joining after the cap gets the newest window, marked cut at its full size.
    let mut late = follow_after(&rig.connect(), &reader, &session, page.history_id, opened).await;
    let mut late_view = Rebuilt::new(Some(TOOL_WINDOW));
    let open = next_stepping_clock(&mut late, &rig.clock, STEP).await;
    late_view.apply(open);
    assert_eq!(late_view.open_texts, 1);
    assert_eq!(
        late_view.end,
        teller.told.len(),
        "the window ends where the whole output ends"
    );
    assert_eq!(late_view.text, newest(&teller.told, TOOL_WINDOW));

    teller.tell(&chunk('e', 2_000));
    let finish = rig
        .save(
            &session,
            SessionLogEventPayload::ItemFinished {
                item: reply("reply", 1, "done"),
            },
        )
        .await;
    attached_view.until(&mut attached, &rig, finish).await;
    late_view.until(&mut late, &rig, finish).await;

    for (who, view) in [("attached", &attached_view), ("late", &late_view)] {
        assert_eq!(
            view.text,
            newest(&teller.told, TOOL_WINDOW),
            "{who}: exactly the newest 16 KiB, not the first"
        );
        assert!(
            view.text.contains("<e>") && !view.text.contains("<a>"),
            "{who}"
        );
        assert_eq!(view.finished_body.as_deref(), Some("done"), "{who}");
    }
}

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
