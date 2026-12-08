//! V22 (R38, R52, R53, R54, M20): pages as of a pin and follows from a page, against a real
//! writer and an independent model of every saved event, while saves, corrections and live
//! drafts keep arriving.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use hegel::generators as gs;
use switchboard_session_calls::{
    FollowFrame, FollowRequest, FollowStart, PageBody, PageRequest, PageSelector,
    ReadContractVersion, SessionPosition,
};
use switchboard_session_events::{LivePartKind, LiveTextAddition};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{ItemOrder, SessionEventPayload};
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};

use crate::support::{
    Rig, TestSession, body_of, limit, newest_page, next_stepping_clock, person, reply, text_of,
    ticket_reader, workspace,
};

const STEP: Duration = Duration::from_millis(100);

/// The independent saved-event log: each event's number, item, place and text.
#[derive(Default)]
struct SavedModel {
    events: Vec<(u64, String, u64, String)>,
}

impl SavedModel {
    fn head(&self) -> u64 {
        self.events.last().map_or(0, |event| event.0)
    }

    /// Every item's text as of event `as_of`, by place.
    fn as_of(&self, as_of: u64) -> BTreeMap<u64, String> {
        let mut view = BTreeMap::new();
        for (number, _, place, text) in &self.events {
            if *number <= as_of {
                view.insert(*place, text.clone());
            }
        }
        view
    }

    fn after(&self, after: u64) -> Vec<(u64, String)> {
        self.events
            .iter()
            .filter(|event| event.0 > after)
            .map(|event| (event.0, event.3.clone()))
            .collect()
    }
}

fn page_view(page: &PageBody) -> BTreeMap<u64, String> {
    page.items
        .iter()
        .map(|item| (item.order.get(), text_of(item).to_owned()))
        .collect()
}

pub(crate) async fn older_page(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    pin: &PageBody,
) -> PageBody {
    body_of(
        connection
            .page(
                principal,
                PageRequest {
                    address: session.address.clone(),
                    selector: PageSelector::OlderThan {
                        pin_id: pin.pin_id.clone(),
                        before: ItemOrder::from(u64::MAX >> 1),
                    },
                    limit: limit(1_000),
                    max_bytes: limit(1 << 22),
                    read_version: ReadContractVersion::FIRST,
                },
            )
            .await,
    )
}

pub(crate) async fn follow_from(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    start: FollowStart,
    max_bytes: u32,
) -> ReadFollow {
    connection
        .follow(
            principal,
            FollowRequest {
                address: session.address.clone(),
                start,
                max_bytes: limit(max_bytes),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await
}

/// The saved events a follow sends up to `through`, skipping live text frames.
pub(crate) async fn saved_events_through(
    rig: &Rig,
    follow: &mut ReadFollow,
    through: u64,
) -> Vec<(u64, String)> {
    let mut seen = Vec::new();
    while seen.last().is_none_or(|(number, _)| *number < through) {
        match next_stepping_clock(follow, &rig.clock, STEP).await {
            FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                record,
                ..
            } => {
                let SessionEventPayload::Item { item } = record.payload;
                seen.push((event.get(), text_of(&item).to_owned()));
            }
            FollowFrame::OpenText { .. } | FollowFrame::TextAddition { .. } => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }
    seen
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Save,
    Correct(u8),
    Draft,
    Pin,
    Reread(u8),
    Follow(u8),
    SaveDuringJoin(u8),
}

/// Against the model: a page under pin N equals the model as of N, reads identically while
/// later saves and drafts arrive, never holds draft text, and a follow from it sends exactly
/// the model's events after N, each once and in order, including a save racing its join.
#[hegel::test(test_cases = 25)]
fn pages_and_follows_agree_with_an_independent_saved_event_model(case: hegel::TestCase) {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<u8>().min_value(4).max_value(24)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(6)) {
            0 => Step::Save,
            1 => Step::Correct(case.draw(gs::integers::<u8>())),
            2 => Step::Draft,
            3 => Step::Pin,
            4 => Step::Reread(case.draw(gs::integers::<u8>())),
            5 => Step::Follow(case.draw(gs::integers::<u8>())),
            _ => Step::SaveDuringJoin(case.draw(gs::integers::<u8>())),
        })
        .collect();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(run_schedule(steps));
}

async fn run_schedule(steps: Vec<Step>) {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("model", Some(&a), true).await;
    let mut model = SavedModel::default();
    // One item stays open the whole run; its live text must never reach a page.
    let draft_item = "drafting";
    let opened = rig
        .save(
            &session,
            SessionLogEventPayload::ItemOpened {
                item: reply(draft_item, 1, ""),
            },
        )
        .await;
    model
        .events
        .push((opened, draft_item.to_owned(), 1, String::new()));
    rig.writer
        .begin_live_part(
            &session.key,
            &draft_item.parse().expect("item"),
            &"text".parse().expect("part"),
            LivePartKind::Text,
            1,
        )
        .expect("part");
    let mut draft_len = 0;
    let mut finished: Vec<(String, u64)> = Vec::new();
    let mut pins: Vec<(ReadConnection, PageBody)> = Vec::new();
    for step in steps {
        match step {
            Step::Save | Step::SaveDuringJoin(_) if finished.len() >= 30 => {}
            Step::Save => {
                let place = 2 + u64::try_from(finished.len()).expect("count");
                let id = format!("item-{place}");
                let text = format!("saved {place}");
                let number = rig
                    .save(&session, crate::support::finished(&id, place, &text))
                    .await;
                model.events.push((number, id.clone(), place, text));
                finished.push((id, place));
            }
            Step::Correct(pick) if !finished.is_empty() => {
                let (id, place) = finished[usize::from(pick) % finished.len()].clone();
                let text = format!("corrected {place} at {}", model.head() + 1);
                let number = rig
                    .save(
                        &session,
                        SessionLogEventPayload::ItemCorrected {
                            item: reply(&id, place, &text),
                        },
                    )
                    .await;
                model.events.push((number, id, place, text));
            }
            Step::Draft => {
                let piece = format!("draft{draft_len} ");
                rig.writer
                    .append_live_text(
                        &session.key,
                        LiveTextAddition {
                            item_id: draft_item.parse().expect("item"),
                            part_id: "text".parse().expect("part"),
                            part_revision: 1,
                            from_byte: u32::try_from(draft_len).expect("offset"),
                            text: piece.clone(),
                        },
                    )
                    .expect("draft");
                draft_len += piece.len();
            }
            Step::Pin if pins.len() < 6 => {
                let connection = rig.connect();
                let page = body_of(newest_page(&connection, &reader, &session, 1_000).await);
                assert_eq!(page.as_of.get(), model.head());
                assert_eq!(page_view(&page), model.as_of(page.as_of.get()));
                assert!(
                    !format!("{page:?}").contains("draft0"),
                    "a page never holds draft text"
                );
                pins.push((connection, page));
            }
            Step::Reread(pick) if !pins.is_empty() => {
                let (connection, pin) = &pins[usize::from(pick) % pins.len()];
                let again = older_page(connection, &reader, &session, pin).await;
                assert_eq!(again.as_of, pin.as_of);
                assert_eq!(
                    again.items, pin.items,
                    "the same pin reads the same numbered page"
                );
            }
            Step::Follow(pick) if !pins.is_empty() => {
                let (connection, pin) = &pins[usize::from(pick) % pins.len()];
                let mut follow = follow_from(
                    connection,
                    &reader,
                    &session,
                    FollowStart::AfterPage {
                        history_id: pin.history_id.clone(),
                        as_of: pin.as_of,
                    },
                    1 << 22,
                )
                .await;
                let expected = model.after(pin.as_of.get());
                if let Some((through, _)) = expected.last() {
                    assert_eq!(
                        saved_events_through(&rig, &mut follow, *through).await,
                        expected
                    );
                }
            }
            Step::SaveDuringJoin(pick) if !pins.is_empty() => {
                let (connection, pin) = &pins[usize::from(pick) % pins.len()];
                let place = 2 + u64::try_from(finished.len()).expect("count");
                let id = format!("item-{place}");
                let text = format!("raced {place}");
                let save = {
                    let writer = Arc::clone(&rig.writer);
                    let key = session.key.clone();
                    let event = writer.new_event(crate::support::finished(&id, place, &text));
                    tokio::spawn(async move { writer.commit_events(key, None, vec![event]).await })
                };
                let mut follow = follow_from(
                    connection,
                    &reader,
                    &session,
                    FollowStart::AfterPage {
                        history_id: pin.history_id.clone(),
                        as_of: pin.as_of,
                    },
                    1 << 22,
                )
                .await;
                let number = save
                    .await
                    .expect("task")
                    .expect("saved")
                    .durable_end()
                    .expect("one");
                model.events.push((number, id.clone(), place, text));
                finished.push((id, place));
                assert_eq!(
                    saved_events_through(&rig, &mut follow, number).await,
                    model.after(pin.as_of.get()),
                    "a save racing the join arrives exactly once"
                );
            }
            Step::Correct(_)
            | Step::Pin
            | Step::Reread(_)
            | Step::Follow(_)
            | Step::SaveDuringJoin(_) => {}
        }
    }
}
