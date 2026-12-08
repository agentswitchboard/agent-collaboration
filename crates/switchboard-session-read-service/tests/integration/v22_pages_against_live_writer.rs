//! V22 (R38, R52, R53, R54, M20): pages as of a pin and follows from a page, against a real
//! writer and an independent model of every saved event, while saves, corrections, live drafts,
//! finishes, history replacements and Router restarts keep arriving.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use hegel::generators as gs;
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FollowStart, PageBody,
    PageRequest, PageResponse, PageSelector, ReadContractVersion, SessionCallResponse,
    SessionPosition, SessionReadEnding, StartAgainReason,
};
use switchboard_session_events::{LivePartKind, LiveTextAddition};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{ItemOrder, SessionEventPayload};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};

use crate::support::{
    Rig, TestSession, body_of, finished, limit, newest_page, next_stepping_clock, person, reply,
    text_of, ticket_reader, workspace,
};

const STEP: Duration = Duration::from_millis(100);

/// The independent saved-event log of the session's current history: each event's number,
/// place and text.
#[derive(Default)]
struct SavedModel {
    events: Vec<(u64, u64, String)>,
}

impl SavedModel {
    fn head(&self) -> u64 {
        self.events.last().map_or(0, |event| event.0)
    }

    /// Every item's text as of event `as_of`, by place.
    fn as_of(&self, as_of: u64) -> BTreeMap<u64, String> {
        let mut view = BTreeMap::new();
        for (number, place, text) in &self.events {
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
            .map(|event| (event.0, event.2.clone()))
            .collect()
    }
}

fn page_view(items: &[switchboard_session_payloads::Item]) -> BTreeMap<u64, String> {
    items
        .iter()
        .map(|item| (item.order.get(), text_of(item).to_owned()))
        .collect()
}

pub(crate) async fn older_page_reply(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    pin: &PageBody,
) -> PageResponse {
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
        .await
}

pub(crate) async fn older_page(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    pin: &PageBody,
) -> PageBody {
    body_of(older_page_reply(connection, principal, session, pin).await)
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
    Baseline,
    /// Follow from a pin, apply only some of what is offered, drop the link, and resume from
    /// what was applied.
    ResumeApplied(u8, u8),
    /// The open item finishes with a body other than its draft text.
    FinishDraft,
    ReplaceHistory,
    Restart,
}

struct HeldPin {
    connection: Option<ReadConnection>,
    page: PageBody,
    /// The Router restarted since: the pin is gone, though its saved position is not.
    pin_gone: bool,
    /// The history the pin cut was replaced since.
    history_replaced: bool,
}

/// Draft text pieces start with this, so a page holding any of it is caught.
const DRAFT_MARK: &str = "dtxt";

/// Against the model: a page under pin N equals the model as of N and reads identically while
/// later saves and drafts arrive, never holds draft text; a follow from it sends exactly the
/// model's events after N, each once and in order, with nothing after the last (a save racing
/// its join included); a fresh baseline is the model's latest view; a reader that resumes from
/// what it applied gets exactly the rest; a replaced history or a restart starts old pins again
/// while a saved position outlives the restart. Every drawn step acts.
#[hegel::test(test_cases = 25)]
fn pages_and_follows_agree_with_an_independent_saved_event_model(case: hegel::TestCase) {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<u8>().min_value(4).max_value(24)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(11)) {
            0 => Step::Save,
            1 => Step::Correct(case.draw(gs::integers::<u8>())),
            2 => Step::Draft,
            3 => Step::Pin,
            4 => Step::Reread(case.draw(gs::integers::<u8>())),
            5 => Step::Follow(case.draw(gs::integers::<u8>())),
            6 => Step::SaveDuringJoin(case.draw(gs::integers::<u8>())),
            7 => Step::Baseline,
            8 => Step::ResumeApplied(
                case.draw(gs::integers::<u8>()),
                case.draw(gs::integers::<u8>()),
            ),
            9 => Step::FinishDraft,
            10 => Step::ReplaceHistory,
            _ => Step::Restart,
        })
        .collect();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(Schedule::run(steps));
}

/// One run of a generated schedule against the real writer and the model.
struct Schedule {
    /// Taken only while a restart replaces it.
    rig: Option<Rig>,
    reader: VerifiedReadPrincipal,
    session: TestSession,
    model: SavedModel,
    next_place: u64,
    /// Finished items of the current history, by id and place.
    finished: Vec<(String, u64)>,
    /// The open item whose live text is being drafted, and how much was told.
    drafting: (String, u64),
    draft_len: usize,
    pins: Vec<HeldPin>,
}

impl Schedule {
    async fn run(steps: Vec<Step>) {
        let rig = Rig::open().await;
        let a = workspace(1);
        let reader = ticket_reader(person(2), &[&a]);
        let session = rig.add_session("model", Some(&a), true).await;
        let mut schedule = Self {
            rig: Some(rig),
            reader,
            session,
            model: SavedModel::default(),
            next_place: 1,
            finished: Vec::new(),
            drafting: (String::new(), 0),
            draft_len: 0,
            pins: Vec::new(),
        };
        schedule.open_drafting().await;
        let drawn = steps.len();
        let mut acted = 0;
        for step in steps {
            schedule.act(step).await;
            acted += 1;
        }
        assert_eq!(acted, drawn, "every drawn step acted; none was skipped");
    }

    fn rig(&self) -> &Rig {
        self.rig.as_ref().expect("rig")
    }

    fn place(&mut self) -> u64 {
        let place = self.next_place;
        self.next_place += 1;
        place
    }

    async fn save(&mut self, payload: SessionLogEventPayload, place: u64, text: String) -> u64 {
        let number = self.rig().save(&self.session, payload).await;
        assert_eq!(
            number,
            self.model.head() + 1,
            "numbers have no gap and no repeat"
        );
        self.model.events.push((number, place, text));
        number
    }

    async fn save_finished(&mut self, label: &str) -> u64 {
        let place = self.place();
        let id = format!("item-{place}");
        let text = format!("{label} {place}");
        let number = self.save(finished(&id, place, &text), place, text).await;
        self.finished.push((id, place));
        number
    }

    /// Opens a new item whose live text is drafted and never reaches a page.
    async fn open_drafting(&mut self) {
        let place = self.place();
        let id = format!("drafting-{place}");
        self.save(
            SessionLogEventPayload::ItemOpened {
                item: reply(&id, place, ""),
            },
            place,
            String::new(),
        )
        .await;
        self.rig()
            .writer
            .begin_live_part(
                &self.session.key,
                &id.parse().expect("item"),
                &"text".parse().expect("part"),
                LivePartKind::Text,
                1,
            )
            .expect("part");
        self.drafting = (id, place);
        self.draft_len = 0;
    }

    fn draft(&mut self) {
        let piece = format!("{DRAFT_MARK}{} ", self.draft_len);
        self.rig()
            .writer
            .append_live_text(
                &self.session.key,
                LiveTextAddition {
                    item_id: self.drafting.0.parse().expect("item"),
                    part_id: "text".parse().expect("part"),
                    part_revision: 1,
                    from_byte: u32::try_from(self.draft_len).expect("offset"),
                    text: piece.clone(),
                },
            )
            .expect("draft");
        self.draft_len += piece.len();
    }

    /// A fresh pin; its page must equal the model as of the head and hold no draft text.
    async fn take_pin(&mut self) -> usize {
        let connection = self.rig().connect();
        let page = body_of(newest_page(&connection, &self.reader, &self.session, 1_000).await);
        assert_eq!(page.as_of.get(), self.model.head());
        assert_eq!(page_view(&page.items), self.model.as_of(page.as_of.get()));
        assert!(
            !format!("{page:?}").contains(DRAFT_MARK),
            "a page never holds draft text"
        );
        if self.pins.len() >= 6 {
            self.pins.remove(0);
        }
        self.pins.push(HeldPin {
            connection: Some(connection),
            page,
            pin_gone: false,
            history_replaced: false,
        });
        self.pins.len() - 1
    }

    /// A held pin, taking one first when none is held.
    async fn pick_pin(&mut self, pick: u8) -> usize {
        if self.pins.is_empty() {
            return self.take_pin().await;
        }
        usize::from(pick) % self.pins.len()
    }

    /// Reads exactly `expected` from `follow`, then saves a sentinel and requires it to be the
    /// very next saved event: nothing repeated past the last expected one.
    async fn expect_exactly(&mut self, follow: &mut ReadFollow, expected: Vec<(u64, String)>) {
        if let Some((through, _)) = expected.last() {
            assert_eq!(
                saved_events_through(self.rig(), follow, *through).await,
                expected
            );
        }
        let sentinel = self.save_finished("sentinel").await;
        let text = self.model.after(sentinel - 1);
        assert_eq!(
            saved_events_through(self.rig(), follow, sentinel).await,
            text,
            "the next saved event after the expected ones is the sentinel, once"
        );
    }

    async fn follow_pin(&self, index: usize, start: FollowStart) -> ReadFollow {
        let fresh;
        let connection = match &self.pins[index].connection {
            Some(connection) => connection,
            None => {
                fresh = self.rig().connect();
                &fresh
            }
        };
        follow_from(connection, &self.reader, &self.session, start, 1 << 22).await
    }

    fn after_pin(&self, index: usize) -> FollowStart {
        let page = &self.pins[index].page;
        FollowStart::AfterPage {
            history_id: page.history_id.clone(),
            as_of: page.as_of,
        }
    }

    async fn act(&mut self, step: Step) {
        match step {
            Step::Save => {
                self.save_finished("saved").await;
            }
            Step::Correct(pick) => {
                if self.finished.is_empty() {
                    self.save_finished("saved").await;
                }
                let (id, place) = self.finished[usize::from(pick) % self.finished.len()].clone();
                let text = format!("corrected {place} at {}", self.model.head() + 1);
                self.save(
                    SessionLogEventPayload::ItemCorrected {
                        item: reply(&id, place, &text),
                    },
                    place,
                    text,
                )
                .await;
            }
            Step::Draft => self.draft(),
            Step::Pin => {
                self.take_pin().await;
            }
            Step::Reread(pick) => self.reread(pick).await,
            Step::Follow(pick) => self.follow(pick).await,
            Step::SaveDuringJoin(pick) => self.save_during_join(pick).await,
            Step::Baseline => self.baseline().await,
            Step::ResumeApplied(pick, applied) => self.resume_applied(pick, applied).await,
            Step::FinishDraft => self.finish_draft().await,
            Step::ReplaceHistory => self.replace_history().await,
            Step::Restart => self.restart().await,
        }
    }

    async fn reread(&mut self, pick: u8) {
        let index = self.pick_pin(pick).await;
        let held = &self.pins[index];
        let fresh;
        let connection = match &held.connection {
            Some(connection) => connection,
            None => {
                fresh = self.rig().connect();
                &fresh
            }
        };
        let reply = older_page_reply(connection, &self.reader, &self.session, &held.page).await;
        let start_again = |reason| SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::StartAgain {
                    address: self.session.address.clone(),
                    reason,
                },
            },
        };
        if held.pin_gone {
            // Pins are memory-only: one from an ended run is gone, whatever its history.
            assert_eq!(reply, start_again(StartAgainReason::PinExpired));
        } else if held.history_replaced {
            assert_eq!(reply, start_again(StartAgainReason::HistoryReplaced));
        } else {
            let again = body_of(reply);
            assert_eq!(again.as_of, held.page.as_of);
            assert_eq!(
                again.items, held.page.items,
                "the same pin reads the same page"
            );
        }
    }

    async fn follow(&mut self, pick: u8) {
        let index = self.pick_pin(pick).await;
        let mut follow = self.follow_pin(index, self.after_pin(index)).await;
        if self.pins[index].history_replaced {
            assert!(matches!(
                follow.next_frame().await,
                Some(FollowFrame::End {
                    end: FollowEnd::Ended {
                        ending: AuthorizedSessionEnding::StartAgain {
                            reason: StartAgainReason::HistoryReplaced,
                            ..
                        },
                        ..
                    },
                    ..
                })
            ));
            return;
        }
        // A saved position is honoured whether or not its pin outlived a restart.
        let expected = self.model.after(self.pins[index].page.as_of.get());
        self.expect_exactly(&mut follow, expected).await;
    }

    /// A held pin of the current history: a pin of a replaced history cannot be followed, so a
    /// fresh one is taken instead.
    async fn pick_current_history_pin(&mut self, pick: u8) -> usize {
        let index = self.pick_pin(pick).await;
        if self.pins[index].history_replaced {
            return self.take_pin().await;
        }
        index
    }

    async fn save_during_join(&mut self, pick: u8) {
        let index = self.pick_current_history_pin(pick).await;
        let place = self.place();
        let id = format!("item-{place}");
        let text = format!("raced {place}");
        let save = {
            let writer = Arc::clone(&self.rig().writer);
            let key = self.session.key.clone();
            let event = writer.new_event(finished(&id, place, &text));
            tokio::spawn(async move { writer.commit_events(key, None, vec![event]).await })
        };
        let mut follow = self.follow_pin(index, self.after_pin(index)).await;
        let number = save
            .await
            .expect("task")
            .expect("saved")
            .durable_end()
            .expect("one");
        assert_eq!(number, self.model.head() + 1);
        self.model.events.push((number, place, text));
        self.finished.push((id, place));
        let expected = self.model.after(self.pins[index].page.as_of.get());
        self.expect_exactly(&mut follow, expected).await;
    }

    async fn baseline(&mut self) {
        let connection = self.rig().connect();
        let mut follow = follow_from(
            &connection,
            &self.reader,
            &self.session,
            FollowStart::BaselineAsOf { as_of: None },
            1 << 22,
        )
        .await;
        match next_stepping_clock(&mut follow, &self.rig().clock, STEP).await {
            FollowFrame::Baseline { as_of, items, .. } => {
                assert_eq!(as_of.get(), self.model.head());
                assert_eq!(page_view(&items), self.model.as_of(self.model.head()));
            }
            other => panic!("a fresh follow starts with its baseline: {other:?}"),
        }
        self.expect_exactly(&mut follow, Vec::new()).await;
    }

    async fn resume_applied(&mut self, pick: u8, applied: u8) {
        let index = self.pick_current_history_pin(pick).await;
        // Two more events so something is offered beyond what is applied.
        self.save_finished("offered").await;
        self.save_finished("offered").await;
        let after = self.pins[index].page.as_of.get();
        let expected = self.model.after(after);
        let applied_count = usize::from(applied) % (expected.len() + 1);
        let offered = expected.len().min(applied_count + 2);
        let mut first = self.follow_pin(index, self.after_pin(index)).await;
        let offered_events = match expected.get(offered.saturating_sub(1)) {
            Some((through, _)) => saved_events_through(self.rig(), &mut first, *through).await,
            None => Vec::new(),
        };
        assert_eq!(offered_events, expected[..offered]);
        // The link drops; the reader's screen holds only what it applied.
        drop(first);
        let resume_after = match applied_count {
            0 => after,
            count => expected[count - 1].0,
        };
        let mut resumed = self
            .follow_pin(
                index,
                FollowStart::AfterPosition {
                    position: SessionPosition::SavedHistory {
                        history_id: self.pins[index].page.history_id.clone(),
                        event: resume_after.into(),
                    },
                },
            )
            .await;
        let rest = self.model.after(resume_after);
        self.expect_exactly(&mut resumed, rest).await;
    }

    async fn finish_draft(&mut self) {
        self.draft();
        let (id, place) = self.drafting.clone();
        let text = format!("final {place}");
        self.save(
            SessionLogEventPayload::ItemFinished {
                item: reply(&id, place, &text),
            },
            place,
            text,
        )
        .await;
        self.finished.push((id, place));
        let page_index = self.take_pin().await;
        assert!(
            page_view(&self.pins[page_index].page.items)
                .values()
                .any(|text| text.starts_with("final")),
            "the finish, not the draft, is what the page shows"
        );
        self.open_drafting().await;
    }

    async fn replace_history(&mut self) {
        self.rig()
            .writer
            .replace_history(&self.session.key, false)
            .await
            .expect("replace");
        for pin in &mut self.pins {
            pin.history_replaced = true;
        }
        self.model = SavedModel::default();
        self.finished.clear();
        self.open_drafting().await;
    }

    async fn restart(&mut self) {
        for pin in &mut self.pins {
            pin.connection = None;
            pin.pin_gone = true;
        }
        let rig = self.rig.take().expect("rig");
        self.rig = Some(rig.restart(true).await);
        // Restart repair closes the open drafting item with its last saved body.
        let (_, place) = self.drafting;
        let head = self.model.head() + 1;
        self.model.events.push((head, place, String::new()));
        self.open_drafting().await;
    }
}
