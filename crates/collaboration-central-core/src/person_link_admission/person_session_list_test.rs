//! V21's frame bound: Central's whole reply frame for a person's session page
//! stays within the link's egress limit, so the answer is never replaced by
//! `CentralFault`, and paging still reaches every session once.
use super::{fill_reply_frame, reply_frame_len};
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, LINK_MAX_EGRESS_TEXT_BYTES, LinkFrame,
    TypedCallResult, encode_central_egress,
    person_link_rpc::{
        ListPersonSessionsRpc, PERSON_SESSION_PAGE_LIMIT, PersonSessionPage, PersonSessionState,
        PersonSessionSummary,
    },
};
use fleet_identity_protocol::{AttachmentGeneration, HarnessKind, OrganizationId, SessionTitle};
use fleet_rpc::Envelope;
use hegel::generators as gs;
use workspace_ids::{MachineId, SessionId, SessionRef};

#[cfg(not(target_arch = "wasm32"))]
#[path = "person_session_refill_test.rs"]
mod refill;

const ORGANIZATION: &str = "019ac19f-aa00-7000-8000-0000000000aa";
const CORRELATION: &str = "019ac19f-aa00-7000-8000-0000000000cc";

fn organization() -> OrganizationId {
    ORGANIZATION.to_owned().try_into().unwrap()
}

fn correlation() -> CorrelationId {
    CORRELATION.parse().unwrap()
}

fn id(prefix: u16, suffix: u64) -> String {
    format!("019ac19f-aa00-7000-{prefix:04x}-{suffix:012x}")
}

/// Session `n`, newest first by registration, with an agent session id of
/// `id_bytes` bytes and a title of `title` (or none).
fn session(n: u64, id_bytes: usize, title: Option<String>) -> PersonSessionSummary {
    PersonSessionSummary {
        // Descending ids so the walk order is the vector order.
        central_session_id: id(0x8000, 0xffff_ffff - n).parse().unwrap(),
        read_address: SessionRef {
            machine_id: id(0x8001, n % 3).parse::<MachineId>().unwrap(),
            session_id: SessionId::try_from("s".repeat(id_bytes.max(1))).unwrap(),
        },
        attachment_generation: AttachmentGeneration::INITIAL,
        workspace_id: id(0x8002, n % 2).parse().unwrap(),
        agent_program: HarnessKind::Codex,
        title: title.map(|title| SessionTitle::try_from(title).unwrap()),
        working_folder: None,
        summary: None,
        closed_at: None,
        session_state: PersonSessionState::Active,
        registered_at: "2030-03-17T17:00:00.000Z".to_owned().try_into().unwrap(),
        settled_at: None,
    }
}

/// The largest summary the wire allows: a 4096-byte agent session id of
/// characters JSON escapes to two bytes, a 1 KiB title of control
/// characters JSON escapes to six bytes apiece, and the largest generation.
fn largest(n: u64) -> PersonSessionSummary {
    let mut summary = session(n, 1, Some("\u{1}".repeat(1024)));
    summary.read_address.session_id = SessionId::try_from("\"".repeat(4096)).unwrap();
    summary.working_folder = Some("\"".repeat(4096).try_into().unwrap());
    summary.summary = Some("\"".repeat(1024).try_into().unwrap());
    summary.attachment_generation =
        AttachmentGeneration::try_from(AttachmentGeneration::MAX).unwrap();
    summary.session_state = PersonSessionState::Ended;
    summary.settled_at = Some("2030-03-17T17:00:01.000Z".to_owned().try_into().unwrap());
    summary
}

fn reply_frame(page: PersonSessionPage) -> LinkFrame {
    LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: correlation(),
        result: Box::new(TypedCallResult::Answered {
            reply: ListPersonSessionsRpc::reply(Envelope {
                target: organization(),
                body: page,
            }),
        }),
    })
}

fn frame_len(page: &PersonSessionPage) -> usize {
    reply_frame_len(&correlation(), &organization(), page).unwrap()
}

/// Pages through `all` as Central does: up to `limit` sessions after the
/// cursor, with the store's lookahead saying whether more follow.
fn page_through(all: &[PersonSessionSummary], limit: usize) -> Vec<PersonSessionPage> {
    let mut pages = Vec::new();
    let mut start = 0;
    loop {
        let fetched: Vec<_> = all.iter().skip(start).take(limit).cloned().collect();
        let more = all.len() > start + limit;
        let page = fill_reply_frame(fetched, more, None, &correlation(), &organization()).unwrap();
        assert!(
            !page.sessions.is_empty() || all.len() == start,
            "a page must move forward"
        );
        start += page.sessions.len();
        let next = page.next.clone();
        pages.push(page);
        match next {
            Some(cursor) => assert_eq!(
                Some(cursor),
                all.get(start - 1).map(PersonSessionSummary::cursor),
                "the cursor names the last session sent"
            ),
            None => {
                assert_eq!(start, all.len(), "the walk ends only after every session");
                return pages;
            }
        }
    }
}

fn assert_sent_whole(page: PersonSessionPage) -> usize {
    let (text, oversized) = encode_central_egress(
        &reply_frame(page),
        central_link_protocol::EgressReader::Person,
    )
    .unwrap()
    .into_parts();
    assert_eq!(oversized, None, "the reply frame was replaced by a fault");
    assert!(text.len() <= LINK_MAX_EGRESS_TEXT_BYTES, "{}", text.len());
    text.len()
}

/// A full page of the largest sessions the wire allows is far beyond one link
/// frame, so the page stops early and the walk still reaches every session
/// once, each reply frame sent as it is.
#[test]
fn a_full_page_of_largest_sessions_splits_under_the_whole_reply_frame() {
    // Arrange
    let all: Vec<_> = (0..250).map(largest).collect();
    let unbounded = PersonSessionPage {
        unreadable_records: None,
        sessions: all.iter().take(100).cloned().collect(),
        next: None,
    };
    assert!(serde_json::to_vec(&unbounded).unwrap().len() > LINK_MAX_EGRESS_TEXT_BYTES);

    // Act
    let pages = page_through(&all, usize::from(PERSON_SESSION_PAGE_LIMIT));

    // Assert
    assert!(pages.len() > 3, "{}", pages.len());
    let visited: Vec<_> = pages
        .iter()
        .flat_map(|page| {
            page.sessions
                .iter()
                .map(|session| session.central_session_id.clone())
        })
        .collect();
    let expected: Vec<_> = all
        .iter()
        .map(|session| session.central_session_id.clone())
        .collect();
    assert_eq!(visited, expected);
    for page in pages {
        assert!(page.sessions.len() < 100);
        assert_sent_whole(page);
    }
}

/// Wrong-build falsifier: budgeting only the page body against the link limit,
/// ignoring the frame around it, overflows the frame. The whole-frame budget
/// is what keeps the reply out of `CentralFault`.
#[test]
fn budgeting_only_the_page_body_would_overflow_the_reply_frame() {
    // Arrange: sessions whose page body, with its cursor, lands inside the
    // bytes the reply frame adds around it. Plain ASCII ids and titles grow a
    // session by exactly one byte per character, so the last session is sized
    // to put the body there.
    let empty = PersonSessionPage {
        unreadable_records: None,
        sessions: Vec::new(),
        next: None,
    };
    let around_page = frame_len(&empty) - serde_json::to_vec(&empty).unwrap().len();
    let target = LINK_MAX_EGRESS_TEXT_BYTES - around_page / 2;
    let mut all = Vec::new();
    let mut n = 0;
    let body = |sessions: &[PersonSessionSummary]| {
        let next = sessions.last().map(PersonSessionSummary::cursor);
        serde_json::to_vec(&PersonSessionPage {
            unreadable_records: None,
            sessions: sessions.to_vec(),
            next,
        })
        .unwrap()
        .len()
    };
    let largest_bytes = serde_json::to_vec(&largest(0)).unwrap().len() + 1;
    while body(&all) + largest_bytes + 400 < target {
        all.push(largest(n));
        n += 1;
    }
    let filler = |n| session(n, 2048, Some("a".repeat(512)));
    let filler_bytes = serde_json::to_vec(&filler(0)).unwrap().len() + 1;
    while body(&all) + filler_bytes + 400 <= target {
        all.push(filler(n));
        n += 1;
    }
    all.push(session(n, 1, Some("a".to_owned())));
    let short = body(&all);
    let grow = target - short;
    let (id_bytes, title_bytes) = (1 + grow.min(4095), 1 + grow.saturating_sub(4095));
    *all.last_mut().unwrap() = session(n, id_bytes, Some("a".repeat(title_bytes)));
    assert_eq!(body(&all), target);

    // Act
    let body_only =
        PersonSessionPage::fill_within(all.clone(), true, LINK_MAX_EGRESS_TEXT_BYTES).unwrap();
    let whole_frame =
        fill_reply_frame(all.clone(), true, None, &correlation(), &organization()).unwrap();

    // Assert: the body-only page carries every session yet its frame is over
    // the limit and is replaced by a fault; the whole-frame page is not.
    assert_eq!(body_only.sessions.len(), all.len());
    assert!(frame_len(&body_only) > LINK_MAX_EGRESS_TEXT_BYTES);
    let (_, oversized) = encode_central_egress(
        &reply_frame(body_only),
        central_link_protocol::EgressReader::Person,
    )
    .unwrap()
    .into_parts();
    assert!(oversized.is_some(), "the overflowing frame was sent whole");
    assert_eq!(whole_frame.sessions.len(), all.len() - 1);
    assert_sent_whole(whole_frame);
}

const PAGING_CASES: u64 = 120;

/// Any mix of session sizes and page limits walks every session exactly once,
/// in order, with every reply frame inside the link limit.
#[test]
fn hegel_paging_reaches_every_session_once_within_every_frame() {
    let mut reach = ReachTracker::new(&[
        "split_by_bytes",
        "split_by_limit",
        "single_page",
        "largest_session_sent",
    ]);
    // More of the largest sessions than one reply frame holds, and fewer than
    // a full page: a walk of them at Central's page limit splits by bytes.
    let past_one_frame = u64::try_from(
        LINK_MAX_EGRESS_TEXT_BYTES / serde_json::to_vec(&largest(0)).unwrap().len() + 1,
    )
    .unwrap();
    assert!(past_one_frame < u64::from(PERSON_SESSION_PAGE_LIMIT));
    hegel::Hegel::new(|case: hegel::TestCase| {
        // Half the walks hold only the largest sessions, more than one frame
        // holds, at Central's page limit, so pages fill by bytes before they
        // fill by count. The rest mix sizes under any limit.
        let only_largest = case.draw(gs::booleans());
        let (count, limit) = if only_largest {
            (
                case.draw(
                    gs::integers::<u64>()
                        .min_value(past_one_frame)
                        .max_value(260),
                ),
                usize::from(PERSON_SESSION_PAGE_LIMIT),
            )
        } else {
            (
                case.draw(gs::integers::<u64>().max_value(260)),
                usize::from(case.draw(gs::integers::<u16>().min_value(1).max_value(100))),
            )
        };
        let all: Vec<_> = (0..count)
            .map(|n| match case.draw(gs::integers::<u8>().max_value(3)) {
                _ if only_largest => largest(n),
                0 => largest(n),
                1 => session(n, 1, None),
                2 => session(n, 4096, Some("a".repeat(1024))),
                _ => session(n, 37, Some(format!("title {n} %_\\"))),
            })
            .collect();

        let pages = page_through(&all, limit);

        for page in &pages {
            assert!(page.sessions.len() <= limit);
            assert_sent_whole(page.clone());
        }
        let visited: Vec<_> = pages
            .iter()
            .flat_map(|page| page.sessions.iter().cloned())
            .collect();
        assert_eq!(visited, all);
        if pages.len() == 1 {
            reach.mark("single_page");
        }
        if pages
            .iter()
            .any(|page| page.next.is_some() && page.sessions.len() < limit)
        {
            reach.mark("split_by_bytes");
        }
        if pages
            .iter()
            .any(|page| page.next.is_some() && page.sessions.len() == limit)
        {
            reach.mark("split_by_limit");
        }
        if visited.iter().any(|session| {
            session
                .title
                .as_ref()
                .is_some_and(|title| title.as_str().starts_with('\u{1}'))
        }) {
            reach.mark("largest_session_sent");
        }
    })
    .settings(hegel::Settings::new().test_cases(PAGING_CASES))
    .run();
    reach.assert_all_reached();
}
