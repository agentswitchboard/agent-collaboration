use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;

const SESSION: &str = "019ac1b0-0000-7000-8000-000000000022";

fn session_id() -> CentralSessionId {
    SESSION.parse().unwrap()
}

fn generation(value: u64) -> AttachmentGeneration {
    AttachmentGeneration::try_from(value).unwrap()
}

fn title(text: &str) -> SessionTitle {
    SessionTitle::try_from(text.to_owned()).unwrap()
}

fn seq(value: u64) -> TitleSequence {
    TitleSequence::try_from(value).unwrap()
}

/// Central's stored title for one session, deciding updates as the
/// `update_session_title.sql` fence does: the current attachment only, and a
/// number past the stored one.
#[derive(Clone, Debug)]
struct CentralTitle {
    generation: AttachmentGeneration,
    title_seq: TitleSequence,
    title: Option<SessionTitle>,
}

impl CentralTitle {
    fn registered(title: Option<SessionTitle>) -> Self {
        Self {
            generation: generation(1),
            title_seq: TitleSequence::ZERO,
            title,
        }
    }

    fn apply(&mut self, update: &UpdateSessionTitle) -> UpdateSessionTitleReply {
        if update.attachment_generation != self.generation {
            return UpdateSessionTitleReply::AttachmentSuperseded {};
        }
        if update.title_seq <= self.title_seq {
            return UpdateSessionTitleReply::StaleTitleSeq {
                current_title_seq: self.title_seq,
            };
        }
        self.title_seq = update.title_seq;
        self.title = Some(update.title.clone());
        UpdateSessionTitleReply::Applied {
            title_seq: update.title_seq,
        }
    }

    /// A reattachment advances the generation and resets the number in one
    /// statement, keeping the title.
    fn reattach(&mut self) {
        self.generation = self.generation.next().unwrap();
        self.title_seq = TitleSequence::ZERO;
    }
}

#[test]
fn first_update_after_registration_is_numbered_one_and_unchanged_titles_send_nothing() {
    let mut projection =
        SessionTitleProjection::after_registration(session_id(), generation(1), Some(title("a")));
    assert_eq!(projection.observe(title("a")), None);
    let update = projection.observe(title("b")).unwrap();
    assert_eq!(update.request().title_seq, seq(1));
    assert_eq!(update.request().attachment_generation, generation(1));
    assert_eq!(projection.observe(title("b")), None);
}

/// Wrong behavior rejected: the newest title is numbered again with its discarded update's number,
/// which Central may already hold, or for a projection with no title or one Central stopped.
#[test]
fn a_discarded_newest_title_is_sent_again_under_a_fresh_number() {
    let mut projection =
        SessionTitleProjection::after_registration(session_id(), generation(1), None);
    assert_eq!(projection.renumber_newest(), None);
    let discarded = projection.observe(title("A")).unwrap();

    let again = projection.renumber_newest().unwrap();

    assert_eq!(discarded.request().title_seq, seq(1));
    assert_eq!(again.request().title_seq, seq(2));
    assert_eq!(again.request().title, title("A"));
    assert_eq!(
        projection.settle(&again, &UpdateSessionTitleReply::SessionEnded {}),
        TitleUpdateSettlement::Stopped(TitleProjectionStop::SessionEnded)
    );
    assert_eq!(projection.renumber_newest(), None);
}

/// Wrong-build falsifier: a Router that answers `StaleTitleSeq` by resending
/// the rejected title past Central's number revives an older title. The real
/// projection discards it instead.
#[test]
fn a_superseded_update_is_discarded_where_a_blind_rebase_would_revive_it() {
    // Arrange: the Router names A then B; B reaches Central first.
    let mut central = CentralTitle::registered(None);
    let mut projection =
        SessionTitleProjection::after_registration(session_id(), generation(1), None);
    let older = projection.observe(title("A")).unwrap();
    let newer = projection.observe(title("B")).unwrap();
    assert!(matches!(
        central.apply(newer.request()),
        UpdateSessionTitleReply::Applied { .. }
    ));

    // Act: the delayed A arrives and is refused as stale.
    let reply = central.apply(older.request());

    // Assert: the projection drops A; Central keeps B.
    assert_eq!(
        projection.settle(&older, &reply),
        TitleUpdateSettlement::Superseded
    );
    assert_eq!(central.title, Some(title("B")));

    // The blind rebase this guards against stores A over B.
    let UpdateSessionTitleReply::StaleTitleSeq { current_title_seq } = reply else {
        panic!("expected a stale reply, got {reply:?}");
    };
    let mut blind = older.request().clone();
    blind.title_seq = current_title_seq.next().unwrap();
    let mut blind_central = central.clone();
    assert!(matches!(
        blind_central.apply(&blind),
        UpdateSessionTitleReply::Applied { .. }
    ));
    assert_eq!(blind_central.title, Some(title("A")));
}

/// A restarted Router counts from 1 again; Central's stale answer tells it
/// where to continue, and its still-newest title lands numbered past it.
#[test]
fn a_restarted_router_continues_past_centrals_number() {
    let mut central = CentralTitle::registered(None);
    let mut before = SessionTitleProjection::after_registration(session_id(), generation(1), None);
    for text in ["a", "b", "c"] {
        let update = before.observe(title(text)).unwrap();
        assert!(matches!(
            central.apply(update.request()),
            UpdateSessionTitleReply::Applied { .. }
        ));
    }

    let mut after = SessionTitleProjection::after_registration(session_id(), generation(1), None);
    let first = after.observe(title("d")).unwrap();
    assert_eq!(first.request().title_seq, seq(1));
    let TitleUpdateSettlement::Reissue(reissued) =
        after.settle(&first, &central.apply(first.request()))
    else {
        panic!("a still-newest title must be resent");
    };
    assert_eq!(reissued.request().title_seq, seq(4));
    assert_eq!(
        after.settle(&reissued, &central.apply(reissued.request())),
        TitleUpdateSettlement::Applied
    );
    assert_eq!(central.title, Some(title("d")));
}

/// After a move the new Router starts at 1 under the next generation, and
/// the old Router's late updates fail the generation fence.
#[test]
fn a_moved_session_takes_the_new_routers_titles_and_refuses_the_old_routers() {
    let mut central = CentralTitle::registered(Some(title("a")));
    let mut old = SessionTitleProjection::after_registration(session_id(), generation(1), None);
    let late = old.observe(title("late")).unwrap();
    central.reattach();
    let mut moved = SessionTitleProjection::after_registration(session_id(), generation(2), None);
    let update = moved.observe(title("moved")).unwrap();
    assert_eq!(update.request().title_seq, seq(1));
    assert_eq!(
        moved.settle(&update, &central.apply(update.request())),
        TitleUpdateSettlement::Applied
    );
    assert_eq!(
        old.settle(&late, &central.apply(late.request())),
        TitleUpdateSettlement::Stopped(TitleProjectionStop::AttachmentSuperseded)
    );
    assert_eq!(old.observe(title("later")), None);
    assert_eq!(central.title, Some(title("moved")));
}

/// One Router process: its projection, the updates it has sent that Central
/// has not answered, and whether its replies still reach it.
struct RouterProcess {
    projection: SessionTitleProjection,
    in_flight: Vec<PendingTitleUpdate>,
    /// A restarted process's first update, numbered from 1, until answered.
    restart_first: Option<PendingTitleUpdate>,
    /// The update a `Reissue` answer to `restart_first` sent, until answered.
    restart_reissue: Option<PendingTitleUpdate>,
}

impl RouterProcess {
    fn started(generation: AttachmentGeneration) -> Self {
        Self {
            projection: SessionTitleProjection::after_registration(session_id(), generation, None),
            in_flight: Vec::new(),
            restart_first: None,
            restart_reissue: None,
        }
    }

    /// Settles one answered update. `restart_reissued` is witnessed only
    /// after both halves happened: the restarted process's first update was
    /// settled as `Reissue`, and that reissued update then applied its title
    /// at Central.
    fn settle(
        &mut self,
        update: &PendingTitleUpdate,
        reply: &UpdateSessionTitleReply,
        central: &CentralTitle,
        reach: &mut ReachTracker,
    ) -> TitleUpdateSettlement {
        let settlement = self.projection.settle(update, reply);
        if self.restart_first.as_ref() == Some(update) {
            self.restart_first = None;
            if let TitleUpdateSettlement::Reissue(again) = &settlement {
                self.restart_reissue = Some(again.clone());
            }
        } else if self.restart_reissue.as_ref() == Some(update) {
            self.restart_reissue = None;
            if settlement == TitleUpdateSettlement::Applied
                && central.title.as_ref() == Some(&update.request().title)
            {
                reach.mark("restart_reissued");
            }
        }
        settlement
    }
}

const TITLE_CASES: u64 = 300;

/// Any interleaving of observations, reordered deliveries, duplicated
/// deliveries, Router restarts and moves leaves Central's title moving only
/// forward through the titles the Router observed, and, once every update is
/// answered, equal to the newest one.
///
/// Link model: one Router process's updates may arrive in any order among
/// themselves; a restart's old link is drained (delivered or lost) before the
/// restarted process sends; a moved-away Router's updates may arrive at any
/// later time.
#[test]
fn hegel_title_projection_converges_to_the_newest_title() {
    let mut reach = ReachTracker::new(&[
        "applied",
        "superseded_discarded",
        "restart_reissued",
        "move_fenced_old_router",
        "duplicate_refused",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        // Titles are named by their observation order, so "older" is visible.
        let mut observed = 0_u64;
        let order = |title: &SessionTitle| {
            title
                .as_str()
                .strip_prefix('t')
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        let mut central = CentralTitle::registered(None);
        let mut router = RouterProcess::started(generation(1));
        let mut moved_away: Vec<PendingTitleUpdate> = Vec::new();
        let mut delivered: Vec<PendingTitleUpdate> = Vec::new();
        let mut stored_order = 0_u64;

        let deliver = |central: &mut CentralTitle,
                       update: &PendingTitleUpdate,
                       stored_order: &mut u64|
         -> UpdateSessionTitleReply {
            let reply = central.apply(update.request());
            if let Some(stored) = &central.title {
                let now = order(stored);
                assert!(now >= *stored_order, "Central's title moved backwards");
                *stored_order = now;
            }
            reply
        };

        for _ in 0..case.draw(gs::integers::<u8>().min_value(4).max_value(40)) {
            match case.draw(gs::integers::<u8>().max_value(9)) {
                0..=3 => {
                    observed += 1;
                    if let Some(update) = router.projection.observe(title(&format!("t{observed}")))
                    {
                        router.in_flight.push(update);
                    }
                }
                4..=6 if !router.in_flight.is_empty() => {
                    let at = usize::from(case.draw(gs::integers::<u8>())) % router.in_flight.len();
                    let update = router.in_flight.remove(at);
                    let reply = deliver(&mut central, &update, &mut stored_order);
                    delivered.push(update.clone());
                    match router.settle(&update, &reply, &central, &mut reach) {
                        TitleUpdateSettlement::Applied => reach.mark("applied"),
                        TitleUpdateSettlement::Superseded => reach.mark("superseded_discarded"),
                        TitleUpdateSettlement::Reissue(again) => router.in_flight.push(again),
                        TitleUpdateSettlement::Stopped(why) => {
                            panic!("the current Router was stopped: {why:?}")
                        }
                    }
                }
                7 if !delivered.is_empty() => {
                    // A retried copy of an answered update arrives again.
                    let at = usize::from(case.draw(gs::integers::<u8>())) % delivered.len();
                    let copy = delivered[at].clone();
                    let reply = deliver(&mut central, &copy, &mut stored_order);
                    if copy.request().attachment_generation == central.generation {
                        assert!(
                            matches!(reply, UpdateSessionTitleReply::StaleTitleSeq { .. }),
                            "a copy must not apply twice"
                        );
                        reach.mark("duplicate_refused");
                    }
                }
                8 => {
                    // Restart: the old link drains, then a new process
                    // re-observes the newest title it finds.
                    let drain = std::mem::take(&mut router.in_flight);
                    for update in drain {
                        if case.draw(gs::booleans()) {
                            deliver(&mut central, &update, &mut stored_order);
                            delivered.push(update);
                        }
                    }
                    let newest = router.projection.newest_title().cloned();
                    router = RouterProcess::started(central.generation);
                    if let Some(newest) = newest {
                        let update = router.projection.observe(newest).unwrap();
                        router.restart_first = Some(update.clone());
                        router.in_flight.push(update);
                    }
                }
                9 => {
                    // Move: the old Router's updates stay in flight forever.
                    moved_away.append(&mut router.in_flight);
                    let newest = router.projection.newest_title().cloned();
                    central.reattach();
                    router = RouterProcess::started(central.generation);
                    if let Some(newest) = newest {
                        router.in_flight.extend(router.projection.observe(newest));
                    }
                }
                _ => {}
            }
            if !moved_away.is_empty() && case.draw(gs::booleans()) {
                let late = moved_away.remove(0);
                let reply = deliver(&mut central, &late, &mut stored_order);
                assert_eq!(reply, UpdateSessionTitleReply::AttachmentSuperseded {});
                reach.mark("move_fenced_old_router");
            }
        }

        // Quiescence: answer everything still in flight.
        while let Some(update) = router.in_flight.pop() {
            let reply = deliver(&mut central, &update, &mut stored_order);
            if let TitleUpdateSettlement::Reissue(again) =
                router.settle(&update, &reply, &central, &mut reach)
            {
                router.in_flight.push(again);
            }
        }
        for late in moved_away {
            assert_eq!(
                deliver(&mut central, &late, &mut stored_order),
                UpdateSessionTitleReply::AttachmentSuperseded {}
            );
        }
        assert_eq!(
            central.title.as_ref(),
            router.projection.newest_title(),
            "Central must converge to the Router's newest title"
        );
    })
    .settings(hegel::Settings::new().test_cases(TITLE_CASES))
    .run();
    reach.assert_all_reached();
}
