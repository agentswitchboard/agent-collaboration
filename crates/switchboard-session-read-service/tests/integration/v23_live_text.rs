//! V23 (R37): live text is coalesced, never saved, and joins without a loss or a repeat. One
//! reader follows from before the item opened; a second joins mid-item after a page, while
//! text keeps arriving. Both rebuild exactly the source text, the page never shows text in
//! progress, the finish carries the whole body, and a running tool's output stops at its cap.

use std::time::Duration;

use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, ReadContractVersion, SessionPosition,
};
use switchboard_session_events::{LivePartKind, LiveTextAddition, LiveTextRefusal};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{ItemId, PartId, SessionEventPayload};
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};
use workspace_ids::HistoryId;

use crate::support::{
    Rig, TestSession, body_of, limit, newest_page, next_stepping_clock, person, reply, text_of,
    ticket_reader, workspace,
};

const STEP: Duration = Duration::from_millis(100);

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
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await
}

/// What one reader has rebuilt from its frames.
#[derive(Default)]
struct Rebuilt {
    text: String,
    revision: Option<u32>,
    additions: usize,
    finished_body: Option<String>,
}

impl Rebuilt {
    /// Applies frames until the item's finish event arrives.
    async fn until_finished(&mut self, follow: &mut ReadFollow, rig: &Rig, finish_event: u64) {
        loop {
            match next_stepping_clock(follow, &rig.clock, STEP).await {
                FollowFrame::OpenText {
                    part_revision,
                    text,
                    ..
                } => {
                    assert!(
                        self.revision.is_none(),
                        "the whole text so far is sent once"
                    );
                    self.revision = Some(part_revision);
                    self.text = text.text().to_owned();
                }
                FollowFrame::TextAddition {
                    part_revision,
                    from_byte,
                    text,
                    ..
                } => {
                    if self.revision != Some(part_revision) {
                        self.revision = Some(part_revision);
                        self.text.clear();
                    }
                    assert_eq!(
                        usize::try_from(from_byte).expect("offset"),
                        self.text.len(),
                        "every addition continues exactly where the reader's text ends"
                    );
                    self.text.push_str(&text);
                    self.additions += 1;
                }
                FollowFrame::Event {
                    position: SessionPosition::SavedHistory { event, .. },
                    record,
                    ..
                } => {
                    if event.get() == finish_event {
                        let SessionEventPayload::Item { item } = record.payload;
                        self.finished_body = Some(text_of(&item).to_owned());
                        return;
                    }
                }
                other => panic!("unexpected frame {other:?}"),
            }
        }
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

#[tokio::test]
async fn a_reader_from_the_start_and_one_joining_mid_item_rebuild_the_same_text_once() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("live", Some(&a), true).await;
    let item: ItemId = "reply".parse().expect("item");
    let part: PartId = "text".parse().expect("part");
    let pieces = ["Hel", "lo", ", w", "or", "ld", " — ", "fine", "!"];
    let source: String = pieces.concat();
    let early = rig.connect();
    let empty_page = body_of(newest_page(&early, &reader, &session, 5).await);
    let mut first = follow_after(&early, &reader, &session, empty_page.history_id, 0).await;

    // Text told before the item's opening event is saved is held, not lost (D39).
    rig.writer
        .begin_live_part(&session.key, &item, &part, LivePartKind::Text, 1)
        .expect("part");
    let mut offset = 0;
    let mut tell = |piece: &str| {
        rig.writer
            .append_live_text(&session.key, addition(1, offset, piece))
            .expect("told");
        offset += piece.len();
    };
    tell(pieces[0]);
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened {
                item: reply("reply", 1, ""),
            },
        )
        .await;
    for piece in &pieces[1..4] {
        tell(piece);
    }

    // The second reader pages (the page never shows text in progress), text arrives between
    // its page and its join and right after it, then it follows on.
    let late = rig.connect();
    let page = body_of(newest_page(&late, &reader, &session, 5).await);
    assert_eq!(page.as_of.get(), opened);
    assert_eq!(
        text_of(&page.items[0]),
        "",
        "a pinned page never merges in text being written"
    );
    tell(pieces[4]);
    let mut second =
        follow_after(&late, &reader, &session, page.history_id, page.as_of.get()).await;
    tell(pieces[5]);
    for piece in &pieces[6..] {
        tell(piece);
    }
    let finish = rig
        .save(
            &session,
            SessionLogEventPayload::ItemFinished {
                item: reply("reply", 1, &source),
            },
        )
        .await;

    let mut from_start = Rebuilt::default();
    from_start.until_finished(&mut first, &rig, finish).await;
    let mut joined = Rebuilt::default();
    joined.until_finished(&mut second, &rig, finish).await;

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
            rebuilt.additions < pieces.len(),
            "{who}: additions are coalesced ({} sends for {} pieces)",
            rebuilt.additions,
            pieces.len()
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

#[tokio::test]
async fn a_running_tools_output_is_sent_only_up_to_its_cap() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("tool", Some(&a), true).await;
    let item: ItemId = "reply".parse().expect("item");
    let part: PartId = "text".parse().expect("part");
    rig.save(
        &session,
        SessionLogEventPayload::ItemOpened {
            item: reply("reply", 1, ""),
        },
    )
    .await;
    rig.writer
        .begin_live_part(&session.key, &item, &part, LivePartKind::ToolOutput, 1)
        .expect("part");
    let chunk = "0123456789abcdef".repeat(256); // 4 KiB
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let mut follow = follow_after(
        &connection,
        &reader,
        &session,
        page.history_id,
        page.as_of.get(),
    )
    .await;
    for index in 0..6 {
        rig.writer
            .append_live_text(&session.key, addition(1, index * chunk.len(), &chunk))
            .expect("told");
    }
    let finish = rig
        .save(
            &session,
            SessionLogEventPayload::ItemFinished {
                item: reply("reply", 1, "done"),
            },
        )
        .await;

    let mut rebuilt = Rebuilt::default();
    rebuilt.until_finished(&mut follow, &rig, finish).await;
    assert_eq!(
        rebuilt.text.len(),
        16 * 1024,
        "24 KiB told, 16 KiB sent while running"
    );
    assert_eq!(rebuilt.finished_body.as_deref(), Some("done"));
}
