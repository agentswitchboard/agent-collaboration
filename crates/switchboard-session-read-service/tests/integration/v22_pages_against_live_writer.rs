//! V22 (R38, R52, R53, R54, M20): pages as of a pin and follows from a page, against a real
//! writer and an independent model of every saved event, while saves, corrections, live drafts,
//! finishes, history replacements and Router restarts keep arriving.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use hegel::generators as gs;
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FollowStart, PageBody,
    PageEdge, PageRequest, PageResponse, PageSelector, ReadContractVersion, SessionCallResponse,
    SessionPosition, SessionReadEnding, StartAgainReason,
};
use switchboard_session_events::{LivePartKind, LiveTextAddition};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{Item, ItemOrder, SessionEventPayload};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{ReadConnection, ReadFollow};

use crate::support::{
    Rig, TestSession, body_of, finished, limit, newest_page, person, reply, text_of, ticket_reader,
    workspace,
};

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

/// The next frame of a follow, waiting on the stream alone. No injected time passes while
/// waiting: saved events and endings never wait on the clock, so how long the host takes to
/// write and read SQLite cannot age a pin or a deadline.
pub(crate) async fn next_frame_without_time(follow: &mut ReadFollow) -> FollowFrame {
    follow
        .next_frame()
        .await
        .expect("a frame before the stream ended")
}

/// The saved events a follow sends up to `through`, skipping live text frames.
pub(crate) async fn saved_events_through(
    follow: &mut ReadFollow,
    through: u64,
) -> Vec<(u64, String)> {
    let mut seen = Vec::new();
    while seen.last().is_none_or(|(number, _)| *number < through) {
        match next_frame_without_time(follow).await {
            FollowFrame::Event {
                position: SessionPosition::SavedHistory { event, .. },
                record,
                ..
            } => {
                let SessionEventPayload::Item { item } = record.payload else {
                    panic!("only item events are saved here");
                };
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
    OlderBaseline(u8),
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

/// The harder outcomes a run reached, each counted only after its assertions passed.
#[derive(Clone, Copy, Debug, Default)]
struct Reach {
    /// A pin of a replaced history, reread: `StartAgain { HistoryReplaced }`.
    stale_reread_after_replacement: usize,
    /// A follow from a pin of a replaced history: ends `StartAgain { HistoryReplaced }`.
    stale_follow_after_replacement: usize,
    /// A pin from before a restart, reread: `StartAgain { PinExpired }`.
    gone_pin_after_restart: usize,
    /// A follow from a saved position from before a restart: exactly the model's later events.
    saved_resume_after_restart: usize,
    /// A reader that applied strictly fewer events than were offered resumes with exactly the
    /// rest.
    lagging_apply: usize,
    /// A pin's page walked by its older cursor at least once, each page read twice alike, the
    /// whole equal to the pin's page and the model.
    cursor_walks: usize,
    /// A held page's older baseline, followed by every later event through a live sentinel.
    older_baselines: usize,
}

impl Reach {
    /// Every drawn step of a kind reached its own outcome.
    fn assert_covers(&self, steps: &[Step]) {
        let drawn = |kind: fn(&Step) -> bool| steps.iter().filter(|step| kind(step)).count();
        let replacements = drawn(|step| matches!(step, Step::ReplaceHistory));
        let restarts = drawn(|step| matches!(step, Step::Restart));
        assert!(
            self.stale_reread_after_replacement >= replacements
                && self.stale_follow_after_replacement >= replacements,
            "each replacement reached its stale reread and follow: {self:?} for {replacements}"
        );
        assert!(
            self.gone_pin_after_restart >= restarts && self.saved_resume_after_restart >= restarts,
            "each restart reached its gone pin and saved resume: {self:?} for {restarts}"
        );
        assert_eq!(
            self.lagging_apply,
            drawn(|step| matches!(step, Step::ResumeApplied(..))),
            "each resume applied strictly less than it was offered"
        );
        assert_eq!(
            self.cursor_walks,
            drawn(|step| matches!(step, Step::Reread(_))),
            "each reread walked a page by a real cursor"
        );
        assert_eq!(
            self.older_baselines,
            drawn(|step| matches!(step, Step::OlderBaseline(_))),
            "each older baseline replayed the later saves exactly once"
        );
    }
}

/// Against the model: a page under pin N equals the model as of N and reads identically while
/// later saves and drafts arrive, never holds draft text, and walks by its cursor to the same
/// items; a follow from it sends exactly the model's events after N, each once and in order,
/// with nothing after the last (a save racing its join included); a fresh baseline is the
/// model's latest view; a reader that applied strictly less than it was offered resumes with
/// exactly the rest; a replaced history or a restart starts old pins again while a saved
/// position outlives the restart. Every drawn step acts and reaches its outcome, and across
/// the campaign a restart, a history replacement, a delayed apply, a sparse cursor walk
/// and a baseline older than its join were each reached.
#[test]
fn pages_and_follows_agree_with_an_independent_saved_event_model() {
    let campaign = CampaignReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| campaign.record(&run_generated_schedule(&case)))
        .settings(hegel::Settings::new().test_cases(25))
        .run();
    for (outcome, counter) in [
        ("restart", &campaign.restart),
        ("history replacement", &campaign.history_replacement),
        ("delayed apply", &campaign.delayed_apply),
        ("sparse cursor walk", &campaign.cursor_walks),
        ("older baseline", &campaign.older_baselines),
    ] {
        let hits = counter.load(Ordering::Relaxed);
        eprintln!("V22 {outcome}: {hits}");
        assert!(hits >= 1, "the campaign never reached a {outcome}");
    }
}

/// Outcomes reached across the whole campaign, counted from each case's [`Reach`] only after
/// that case's assertions passed.
#[derive(Default)]
struct CampaignReach {
    /// A restart whose gone pin and saved resume were both asserted.
    restart: AtomicUsize,
    /// A replacement whose stale reread and stale follow were both asserted.
    history_replacement: AtomicUsize,
    /// A resume that applied strictly fewer events than were offered.
    delayed_apply: AtomicUsize,
    cursor_walks: AtomicUsize,
    older_baselines: AtomicUsize,
}

impl CampaignReach {
    fn record(&self, reach: &Reach) {
        self.restart.fetch_add(
            reach
                .gone_pin_after_restart
                .min(reach.saved_resume_after_restart),
            Ordering::Relaxed,
        );
        self.history_replacement.fetch_add(
            reach
                .stale_reread_after_replacement
                .min(reach.stale_follow_after_replacement),
            Ordering::Relaxed,
        );
        self.delayed_apply
            .fetch_add(reach.lagging_apply, Ordering::Relaxed);
        self.cursor_walks
            .fetch_add(reach.cursor_walks, Ordering::Relaxed);
        self.older_baselines
            .fetch_add(reach.older_baselines, Ordering::Relaxed);
    }
}

/// Draws one schedule and runs it; the returned reach has passed its per-case assertions.
fn run_generated_schedule(case: &hegel::TestCase) -> Reach {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<u8>().min_value(4).max_value(24)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(12)) {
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
            11 => Step::Restart,
            _ => Step::OlderBaseline(case.draw(gs::integers::<u8>())),
        })
        .collect();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(Schedule::run(steps))
}

/// One fixed schedule reaches every harder outcome at least once, whatever the generator draws.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fixed_schedule_reaches_every_harder_outcome() {
    let reach = Schedule::run(vec![
        Step::Save,
        Step::Draft,
        Step::Save,
        Step::Pin,
        Step::Correct(0),
        Step::Reread(3),
        Step::OlderBaseline(0),
        Step::ResumeApplied(0, 0),
        Step::ResumeApplied(1, 7),
        Step::Follow(1),
        Step::Restart,
        Step::Follow(0),
        Step::Reread(0),
        Step::SaveDuringJoin(2),
        Step::FinishDraft,
        Step::ReplaceHistory,
        Step::Reread(5),
        Step::Follow(2),
        Step::Baseline,
    ])
    .await;
    for (outcome, count) in [
        (
            "stale reread after replacement",
            reach.stale_reread_after_replacement,
        ),
        (
            "stale follow after replacement",
            reach.stale_follow_after_replacement,
        ),
        ("gone pin after restart", reach.gone_pin_after_restart),
        (
            "saved resume after restart",
            reach.saved_resume_after_restart,
        ),
        ("strictly lagging apply", reach.lagging_apply),
        ("cursor walk", reach.cursor_walks),
        ("older baseline", reach.older_baselines),
    ] {
        assert!(count >= 1, "{outcome} was reached and asserted: {reach:?}");
    }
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
    reach: Reach,
}

impl Schedule {
    async fn run(steps: Vec<Step>) -> Reach {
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
            reach: Reach::default(),
        };
        schedule.open_drafting().await;
        let mut acted = 0;
        for step in &steps {
            schedule.act(*step).await;
            // No injected time passes in a schedule: a pin's lifetime and a call's deadline
            // never depend on how fast the host writes and reads SQLite.
            assert_eq!(
                schedule.rig().clock.monotonic_now(),
                ClockInstant::ZERO,
                "{step:?} moved the injected clock"
            );
            acted += 1;
        }
        assert_eq!(
            acted,
            steps.len(),
            "every drawn step acted; none was skipped"
        );
        schedule.reach.assert_covers(&steps);
        schedule.reach
    }

    fn rig(&self) -> &Rig {
        self.rig.as_ref().expect("rig")
    }

    fn place(&mut self) -> u64 {
        let place = self.next_place;
        // Leave a gap after each history's first place, then mix gaps and adjacent places.
        self.next_place += 1 + u64::from(self.model.events.is_empty() || place % 3 == 1);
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
            assert_eq!(saved_events_through(follow, *through).await, expected);
        }
        let sentinel = self.save_finished("sentinel").await;
        let text = self.model.after(sentinel - 1);
        assert_eq!(
            saved_events_through(follow, sentinel).await,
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
                self.correct(&id, place).await;
            }
            Step::Draft => self.draft(),
            Step::Pin => {
                self.take_pin().await;
            }
            Step::Reread(pick) => self.reread(pick).await,
            Step::Follow(pick) => self.follow(pick).await,
            Step::SaveDuringJoin(pick) => self.save_during_join(pick).await,
            Step::Baseline => self.baseline().await,
            Step::OlderBaseline(pick) => self.older_baseline(pick).await,
            Step::ResumeApplied(pick, applied) => self.resume_applied(pick, applied).await,
            Step::FinishDraft => self.finish_draft().await,
            Step::ReplaceHistory => self.replace_history().await,
            Step::Restart => self.restart().await,
        }
    }

    /// Rereads a held pin, then walks a live pin's page by its cursor.
    async fn reread(&mut self, pick: u8) {
        let index = self.pick_pin(pick).await;
        self.check_reread(index).await;
        self.cursor_walk(pick).await;
    }

    /// A held pin of the current run and history with at least two items, so a page smaller than
    /// it has a real older cursor; one is taken when none is held.
    async fn live_pin_with_two_items(&mut self, pick: u8) -> usize {
        let live: Vec<usize> = (0..self.pins.len())
            .filter(|index| {
                let held = &self.pins[*index];
                !held.pin_gone && !held.history_replaced && held.page.items.len() >= 2
            })
            .collect();
        if !live.is_empty() {
            return live[usize::from(pick) % live.len()];
        }
        while self.model.as_of(self.model.head()).len() < 2 {
            self.save_finished("saved").await;
        }
        self.take_pin().await
    }

    /// Walks a live pin's page a few items at a time by its older cursor, asking for every page
    /// twice: each answer repeats exactly, at least one real cursor is followed, and the walk
    /// together is the pin's page and the model as of its event.
    async fn cursor_walk(&mut self, pick: u8) {
        let index = self.live_pin_with_two_items(pick).await;
        let held = &self.pins[index];
        let connection = held.connection.as_ref().expect("a live pin's connection");
        let size = 1 + usize::from(pick) % (held.page.items.len() - 1);
        let request = |before: ItemOrder| PageRequest {
            address: self.session.address.clone(),
            selector: PageSelector::OlderThan {
                pin_id: held.page.pin_id.clone(),
                before,
            },
            limit: limit(u32::try_from(size).expect("size")),
            max_bytes: limit(1 << 22),
            read_version: ReadContractVersion::FIRST,
        };
        let mut before = ItemOrder::from(u64::MAX >> 1);
        let mut walked: Vec<Item> = Vec::new();
        let mut cursors = 0;
        for _ in 0..=held.page.items.len() {
            let first = body_of(connection.page(&self.reader, request(before)).await);
            let again = body_of(connection.page(&self.reader, request(before)).await);
            assert_eq!(
                again, first,
                "the same cursor under the same pin reads the same page"
            );
            assert_eq!(first.as_of, held.page.as_of);
            assert!(first.items.len() <= size, "a page keeps to its limit");
            // Each older page goes before what was walked so far.
            let mut older = first.items;
            older.append(&mut walked);
            walked = older;
            match first.older {
                PageEdge::More { from } => {
                    before = from;
                    cursors += 1;
                }
                PageEdge::Exhausted => break,
            }
        }
        assert!(
            cursors >= 1,
            "a page of {size} under {} items has a real cursor",
            held.page.items.len()
        );
        assert_eq!(walked, held.page.items, "the walk is the pin's page");
        assert!(
            walked
                .windows(2)
                .any(|pair| pair[1].order.get() > pair[0].order.get() + 1),
            "the cursor walk crossed a gap in the saved places"
        );
        assert_eq!(
            page_view(&walked),
            self.model.as_of(held.page.as_of.get()),
            "and the model as of its event"
        );
        self.reach.cursor_walks += 1;
    }

    /// Rereads a held pin by its standing: gone after a restart, of a replaced history, or the
    /// same page again.
    async fn check_reread(&mut self, index: usize) {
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
            self.reach.gone_pin_after_restart += 1;
        } else if held.history_replaced {
            assert_eq!(reply, start_again(StartAgainReason::HistoryReplaced));
            self.reach.stale_reread_after_replacement += 1;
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
        self.check_follow(index).await;
    }

    /// Follows from a held pin's saved position by its standing: a replaced history starts
    /// again; otherwise exactly the model's later events come, whether or not the pin itself
    /// outlived a restart.
    async fn check_follow(&mut self, index: usize) {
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
            self.reach.stale_follow_after_replacement += 1;
            return;
        }
        // A saved position is honoured whether or not its pin outlived a restart.
        let expected = self.model.after(self.pins[index].page.as_of.get());
        self.expect_exactly(&mut follow, expected).await;
        if self.pins[index].pin_gone {
            self.reach.saved_resume_after_restart += 1;
        }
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
        match next_frame_without_time(&mut follow).await {
            FollowFrame::Baseline { as_of, items, .. } => {
                assert_eq!(as_of.get(), self.model.head());
                assert_eq!(page_view(&items), self.model.as_of(self.model.head()));
            }
            other => panic!("a fresh follow starts with its baseline: {other:?}"),
        }
        self.expect_exactly(&mut follow, Vec::new()).await;
    }

    async fn correct(&mut self, id: &str, place: u64) {
        let text = format!("corrected {place} at {}", self.model.head() + 1);
        self.save(
            SessionLogEventPayload::ItemCorrected {
                item: reply(id, place, &text),
            },
            place,
            text,
        )
        .await;
    }

    async fn older_baseline(&mut self, pick: u8) {
        let index = self.live_pin_with_two_items(pick).await;
        let page = &self.pins[index].page;
        let requested = page.as_of;
        let (id, place) = self
            .finished
            .iter()
            .find(|(id, _)| page.items.iter().any(|item| item.id.as_str() == id))
            .expect("a finished item on the held page")
            .clone();
        self.save_finished("after the page").await;
        self.correct(&id, place).await;
        let expected = self.model.after(requested.get());
        assert!(expected.len() >= 2);

        let mut follow = self
            .follow_pin(
                index,
                FollowStart::BaselineAsOf {
                    as_of: Some(requested),
                },
            )
            .await;
        let FollowFrame::Baseline {
            history_id,
            as_of,
            items,
            ..
        } = next_frame_without_time(&mut follow).await
        else {
            panic!("expected the held page's baseline");
        };
        assert_eq!(history_id, self.pins[index].page.history_id);
        assert_eq!(as_of, requested);
        assert_eq!(items, self.pins[index].page.items);
        assert_eq!(page_view(&items), self.model.as_of(requested.get()));
        self.expect_exactly(&mut follow, expected).await;
        self.reach.older_baselines += 1;
    }

    async fn resume_applied(&mut self, pick: u8, applied: u8) {
        let index = self.pick_current_history_pin(pick).await;
        // Two more events so something is offered beyond what is applied.
        self.save_finished("offered").await;
        self.save_finished("offered").await;
        let after = self.pins[index].page.as_of.get();
        let expected = self.model.after(after);
        // At least the two saves above are offered; the screen applies strictly fewer.
        let applied_count = usize::from(applied) % expected.len();
        let offered = expected.len().min(applied_count + 2);
        assert!(
            applied_count < offered,
            "{applied_count} applied of {offered}"
        );
        let mut first = self.follow_pin(index, self.after_pin(index)).await;
        let offered_events = saved_events_through(&mut first, expected[offered - 1].0).await;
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
        self.reach.lagging_apply += 1;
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

    /// Replaces the history under a pin of this run taken just before, then rereads and follows
    /// from that pin: both start again.
    async fn replace_history(&mut self) {
        let stale = self.take_pin().await;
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
        self.check_reread(stale).await;
        self.check_follow(stale).await;
    }

    /// Restarts the Router under a pin taken just before, then rereads it (gone) and follows
    /// from its saved position (exactly the rest).
    async fn restart(&mut self) {
        let survivor = self.take_pin().await;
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
        self.check_reread(survivor).await;
        self.check_follow(survivor).await;
    }
}
