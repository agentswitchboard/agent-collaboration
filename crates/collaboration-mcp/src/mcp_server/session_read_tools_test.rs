//! A follow's HTTP body and the caller's byte budget (`session-stream/R39`; Reviewer R2 F2), over
//! a real admitted follow of a real session log: the body holds one frame at a time and never
//! more than the budget, so a reader that stops reading is cut off by its own follow's queue
//! while the writer and another reader carry on; and a frame larger than the whole budget is
//! never queued, the reader being cut off instead.

use axum::body::Body;
use axum::http::HeaderMap;
use futures_util::{FutureExt as _, StreamExt as _};
use rmcp::model::RequestId;
use serde_json::Value;
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FollowStart, FrameOrdinal,
    ReadContractVersion,
};
use switchboard_session_ports::{GuardedSessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::test_support::{OneSessionReader, next_within_turns};
use tokio_util::sync::CancellationToken;

use super::{FollowTransport, follow_stream};
use crate::SessionReadAdmission;
use crate::read_ticket_fixture::{MACHINE, OWNER, ReadTicketFixture, workspace};
use crate::session_read_admission::{
    SessionReadTool, VerifiedHttpCaller, verify_request_credentials,
};

/// Live replies the writer saves while the slow reader reads nothing.
const SAVED_REPLIES: u64 = 12;

struct FollowRig {
    session: OneSessionReader,
    principal: VerifiedReadPrincipal,
    _feed: ReadTicketFixture,
    _directory: tempfile::TempDir,
}

impl FollowRig {
    /// The owner, admitted by their ticket, and the session bound to their workspace 2.
    async fn open() -> Self {
        let feed = ReadTicketFixture::synced(4);
        let directory = tempfile::tempdir().expect("tempdir");
        let session = OneSessionReader::open(
            directory.path(),
            MACHINE.parse().expect("machine"),
            &workspace(2).parse().expect("workspace"),
            std::sync::Arc::clone(feed.gate.gate()),
            feed.clock.clone(),
        )
        .await
        .expect("session log");
        let admission = SessionReadAdmission::new(
            std::sync::Arc::clone(&feed.gate),
            ReadTicketFixture::binding(),
            switchboard_ticket_authority::LocalOwnerProofAuthority::new(501)
                .expect("proof key")
                .verifier(),
            MACHINE.parse().expect("machine"),
            feed.clock.clone(),
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("SwitchboardTicket {}", ReadTicketFixture::ticket(OWNER, 2))
                .parse()
                .expect("header"),
        );
        let Ok(VerifiedHttpCaller::Reader(reader)) =
            verify_request_credentials(&headers, None, Some(&admission)).await
        else {
            panic!("the owner's ticket admits a reader");
        };
        let principal = reader
            .principal_for(SessionReadTool::Follow)
            .cloned()
            .expect("the owner's ticket reads its workspace");
        Self {
            session,
            principal,
            _feed: feed,
            _directory: directory,
        }
    }

    fn request(&self, max_bytes: u32) -> FollowRequest {
        FollowRequest {
            address: self.session.address().clone(),
            start: FollowStart::BaselineAsOf { as_of: None },
            max_bytes: max_bytes.try_into().expect("budget"),
            read_version: ReadContractVersion::SERVED,
        }
    }

    /// A follow served the way `/mcp/session` serves it, on its own reader connection.
    async fn served_follow(&self, max_bytes: u32) -> Body {
        let request = self.request(max_bytes);
        let address = request.address.clone();
        let follow = self
            .session
            .connect()
            .follow_guarded(&self.principal, request)
            .await;
        let transport = FollowTransport {
            follow,
            address,
            max_bytes: usize::try_from(max_bytes).expect("budget"),
        };
        follow_stream(
            RequestId::Number(1),
            Some(transport),
            (),
            CancellationToken::new(),
        )
        .await
        .into_body()
    }
}

/// The frame one SSE event carries: a notification's frame, or the end frame as the result.
fn event_frame(event: &str) -> Value {
    let data = event
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("an SSE data line");
    let message: Value = serde_json::from_str(data).expect("JSON-RPC");
    if message["result"].is_null() {
        message["params"]["frame"].clone()
    } else {
        message["result"]["structuredContent"].clone()
    }
}

fn events(text: &str) -> Vec<Value> {
    text.split("\n\n")
        .filter(|event| !event.trim().is_empty())
        .map(event_frame)
        .collect()
}

#[tokio::test]
async fn a_reader_that_stops_reading_is_cut_off_without_holding_up_the_writer_or_another_reader() {
    // Arrange: A's follow is served with a budget that fits its baseline and a few replies; B
    // follows the same session on its own connection.
    let rig = FollowRig::open().await;
    let budget: u32 = 2_048;
    let mut slow = rig.served_follow(budget).await.into_data_stream();
    let mut other = rig
        .session
        .connect()
        .follow_guarded(&rig.principal, rig.request(1 << 20))
        .await;
    assert!(matches!(
        next_within_turns(&mut other).await,
        Some(FollowFrame::Baseline { .. })
    ));

    // Act: the writer saves more than A's budget while A reads nothing.
    for place in 0..SAVED_REPLIES {
        rig.session
            .save_reply(&format!("r{place}"), place + 2, &"x".repeat(400))
            .await
            .expect("the writer is never held up");
    }

    // Assert: B gets every reply.
    for place in 0..SAVED_REPLIES {
        assert!(
            matches!(
                next_within_turns(&mut other).await,
                Some(FollowFrame::Event { .. })
            ),
            "B's reply {place}"
        );
    }
    // A's body holds exactly the one frame it was given, within the budget.
    let mut held = Vec::new();
    while let Some(Some(chunk)) = slow.next().now_or_never() {
        held.push(chunk.expect("chunk"));
    }
    assert_eq!(held.len(), 1, "one frame at a time");
    assert!(held[0].len() <= budget as usize, "{} bytes", held[0].len());
    assert_eq!(
        event_frame(std::str::from_utf8(&held[0]).expect("text"))["kind"],
        "baseline"
    );
    // Reading on, A finds it was cut off before it got every reply. Every data frame it was
    // sent, framing included, was within the budget; only the one end frame is not bounded by
    // it (Verifier F7).
    let mut frames = Vec::new();
    while let Some(chunk) = slow.next().await {
        let chunk = chunk.expect("chunk");
        let frame = event_frame(std::str::from_utf8(&chunk).expect("text"));
        if frame["kind"] != "end" {
            assert!(
                chunk.len() <= budget as usize,
                "a {} byte data frame",
                chunk.len()
            );
        }
        frames.push(frame);
    }
    let (end, replies) = frames.split_last().expect("frames after the baseline");
    assert_eq!(end["kind"], "end", "{end}");
    assert_eq!(end["end"]["kind"], "ended", "{end}");
    assert!(
        (replies.len() as u64) < SAVED_REPLIES,
        "cut off after {} replies",
        replies.len()
    );
}

#[tokio::test]
async fn a_frame_larger_than_the_whole_budget_is_never_queued() {
    // Arrange: a budget smaller than the session's baseline frame.
    let rig = FollowRig::open().await;

    // Act: the follow's first frame, then whatever follows it.
    let mut stream = rig.served_follow(64).await.into_data_stream();
    let first = stream.next().await.expect("a first frame").expect("bytes");

    // Assert: the first frame is the end frame at the baseline's ordinal, the cut-off a
    // follow's own queue sends a reader past its budget, and the stream ends with it.
    let cut_off = FollowFrame::End {
        ordinal: FrameOrdinal::FIRST,
        end: FollowEnd::Ended {
            ending: AuthorizedSessionEnding::CancelledOrTimedOut {
                address: rig.session.address().clone(),
            },
            last_position: None,
        },
    };
    assert_eq!(
        events(std::str::from_utf8(&first).expect("text")),
        vec![serde_json::to_value(cut_off).expect("frame")]
    );
    assert!(stream.next().await.is_none(), "nothing follows the end");
}
