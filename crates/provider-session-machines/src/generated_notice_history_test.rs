//! Pure history and busy queue together. Host NoticeBook glue and its I/O are outside this test.
use crate::approval_notice_history::{NoticeHistory, NoticeResult, NoticeStart};
use crate::approval_notice_queue::{BusyNotices, DrainSettlement, NoticeBatch};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use std::{collections::BTreeMap, time::Duration};

type Counts = BTreeMap<&'static str, usize>;
type Key = (u8, u8);

#[derive(Clone, Copy, Debug)]
enum Step {
    Busy(Key),
    Idle(Key),
    Complete(u8, DrainSettlement),
    Take(u8),
    Replace(u8),
    Advance(u64),
}

#[derive(Default)]
struct Exposure {
    first: u64,
    possible: u8,
    accepted: bool,
}

struct Prompt {
    started: u64,
    ids: Vec<u8>,
    batch: Option<NoticeBatch<u8>>,
    overflow: bool,
}

#[derive(Default)]
struct Parent {
    run: u16,
    pending: Vec<u8>,
    overflow: bool,
    open: Option<Prompt>,
}

#[derive(Default)]
struct Experiment {
    history: NoticeHistory<Key>,
    queues: BusyNotices<u8, u16, u8>,
    parents: BTreeMap<u8, Parent>,
    exposures: BTreeMap<Key, Exposure>,
    now: u64,
}

impl Experiment {
    fn arrive(&mut self, key @ (session, id): Key, busy: bool, counts: &mut Counts) {
        let parent = self.parents.entry(session).or_default();
        let joining = parent.open.as_ref().is_some_and(|p| p.ids.contains(&id));
        let expected = if joining {
            NoticeStart::Join
        } else {
            // The one-hour request lifetime starts no later than first possible submission.
            // Keep the five-minute margin too, matching the existing history boundary test.
            if self
                .exposures
                .get(&key)
                .is_some_and(|e| self.now - e.first > 3900)
            {
                self.exposures.remove(&key);
                *counts.entry("expired").or_default() += 1;
            }
            match self.exposures.get(&key) {
                None => NoticeStart::First,
                Some(e) if e.accepted || e.possible == 2 => NoticeStart::AlreadyHandled,
                Some(e) => {
                    assert_eq!(e.possible, 1);
                    NoticeStart::Repeat
                }
            }
        };
        assert_eq!(
            self.history.begin(key, Duration::from_secs(self.now)),
            expected
        );
        *counts
            .entry(if busy { "busy" } else { "idle" })
            .or_default() += 1;
        match expected {
            NoticeStart::Join => {
                *counts.entry("join").or_default() += 1;
                return;
            }
            NoticeStart::AlreadyHandled => {
                *counts.entry("suppressed").or_default() += 1;
                return;
            }
            NoticeStart::Repeat | NoticeStart::First => {}
        }
        if busy || parent.open.is_some() || parent.pending.contains(&id) {
            assert!(!self.history.settle(&key, NoticeResult::DefiniteFailure));
            self.queues.retain(&session, parent.run, id);
            if !parent.pending.contains(&id) {
                if parent.pending.len() == 64 {
                    parent.overflow = true;
                    *counts.entry("overflow").or_default() += 1;
                } else {
                    parent.pending.push(id);
                }
            }
            assert_eq!(
                self.queues.holds(&session, parent.run, &id),
                parent.pending.contains(&id)
            );
        } else {
            parent.open = Some(Prompt {
                started: self.now,
                ids: vec![id],
                batch: None,
                overflow: false,
            });
        }
    }

    fn take(&mut self, session: u8, counts: &mut Counts) {
        let parent = self.parents.entry(session).or_default();
        if parent.open.is_some() {
            return;
        }
        let batch = self.queues.take(&session, parent.run);
        if parent.pending.is_empty() {
            assert!(batch.is_none());
            return;
        }
        let batch = batch.unwrap();
        let ids = std::mem::take(&mut parent.pending);
        assert_eq!(batch.ids(), ids);
        let overflow = std::mem::take(&mut parent.overflow);
        assert_eq!(batch.overflowed(), overflow);
        for &id in &ids {
            let key = (session, id);
            if self
                .exposures
                .get(&key)
                .is_some_and(|e| self.now - e.first > 3900)
            {
                self.exposures.remove(&key);
            }
            let start = if let Some(exposure) = self.exposures.get(&key) {
                assert!(!exposure.accepted && exposure.possible == 1);
                NoticeStart::Repeat
            } else {
                NoticeStart::First
            };
            assert_eq!(
                self.history.begin(key, Duration::from_secs(self.now)),
                start
            );
        }
        *counts.entry("take").or_default() += 1;
        parent.open = Some(Prompt {
            started: self.now,
            ids,
            batch: Some(batch),
            overflow,
        });
    }

    fn complete(&mut self, session: u8, result: DrainSettlement, counts: &mut Counts) {
        let parent = self.parents.entry(session).or_default();
        let Some(prompt) = parent.open.take() else {
            return;
        };
        let label = match result {
            DrainSettlement::Accepted => "accepted",
            DrainSettlement::Definite => "refused",
            DrainSettlement::Uncertain => "unclear",
            DrainSettlement::Terminal => "gone",
            DrainSettlement::BusyRace => "busy race",
        };
        *counts.entry(label).or_default() += 1;
        for &id in &prompt.ids {
            let key = (session, id);
            let mut spent = false;
            if matches!(
                result,
                DrainSettlement::Accepted | DrainSettlement::Uncertain
            ) {
                let exposure = self.exposures.entry(key).or_insert(Exposure {
                    first: prompt.started,
                    ..Exposure::default()
                });
                assert!(!exposure.accepted);
                exposure.possible += 1;
                assert!(exposure.possible <= 2);
                exposure.accepted = result == DrainSettlement::Accepted;
                spent = exposure.possible == 2 && !exposure.accepted;
                if exposure.possible == 2 {
                    *counts.entry("second").or_default() += 1;
                }
            }
            assert_eq!(self.history.settle(&key, result.into()), spent);
        }
        if let Some(batch) = prompt.batch {
            *counts.entry("settle batch").or_default() += 1;
            if result == DrainSettlement::BusyRace {
                let mut merged = prompt.ids;
                for id in std::mem::take(&mut parent.pending) {
                    if !merged.contains(&id) {
                        merged.push(id);
                    }
                }
                parent.overflow |= prompt.overflow || merged.len() > 64;
                merged.truncate(64);
                parent.pending = merged;
            }
            self.queues.settle(&session, parent.run, batch, result);
        }
        if result == DrainSettlement::Terminal {
            self.queues.discard(&session, parent.run);
            parent.pending.clear();
            parent.overflow = false;
            parent.run += 1;
        }
        for id in 0..70 {
            assert_eq!(
                self.queues.holds(&session, parent.run, &id),
                parent.pending.contains(&id)
            );
        }
    }

    fn apply(&mut self, step: Step, counts: &mut Counts) {
        match step {
            Step::Idle(key) => self.arrive(key, false, counts),
            Step::Busy(key) => self.arrive(key, true, counts),
            Step::Take(session) => self.take(session, counts),
            Step::Complete(session, result) => self.complete(session, result, counts),
            Step::Replace(session) => {
                if self.parents.get(&session).is_some_and(|p| p.open.is_some()) {
                    self.complete(session, DrainSettlement::Terminal, counts);
                } else {
                    let parent = self.parents.entry(session).or_default();
                    self.queues.discard(&session, parent.run);
                    *parent = Parent {
                        run: parent.run + 1,
                        ..Parent::default()
                    };
                }
                *counts.entry("replace").or_default() += 1;
            }
            Step::Advance(seconds) => {
                self.now += seconds;
                *counts.entry("time").or_default() += 1;
            }
        }
    }
}

fn script(case: &TestCase) -> (Vec<Step>, Vec<Step>) {
    use DrainSettlement::{Accepted, BusyRace, Definite, Terminal, Uncertain};
    use Step::{Advance, Busy, Complete, Idle, Replace, Take};
    let offset = case.draw(gs::integers::<u8>().max_value(69));
    let setup: Vec<_> = (0..64).map(|i| Busy((0, (i + offset) % 70))).collect();
    let mut steps = Vec::new();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(12).max_value(80)) {
        let s = case.draw(gs::integers::<u8>().max_value(1));
        let item = if case.draw(gs::booleans()) {
            (offset + 64 + case.draw(gs::integers::<u8>().max_value(2))) % 70
        } else {
            case.draw(gs::integers::<u8>().max_value(69))
        };
        let key = (s, item);
        let result = case.draw(gs::sampled_from(vec![
            Accepted, BusyRace, Definite, Uncertain, Uncertain, Terminal,
        ]));
        let seconds = case.draw(gs::integers::<u64>().max_value(7200));
        steps.push(case.draw(gs::sampled_from(vec![
            Idle(key),
            Idle(key),
            Busy(key),
            Complete(s, result),
            Complete(s, result),
            Take(s),
            Replace(s),
            Advance(seconds),
        ])));
    }
    (setup, steps)
}

#[test]
fn scripted_busy_and_idle_prompts_share_one_repeat_per_session_and_request() {
    use DrainSettlement::{Accepted, BusyRace, Definite, Uncertain};
    use Step::{Advance, Busy, Complete, Idle, Replace, Take};
    let id = 0;
    let mut steps: Vec<_> = (0..65).map(|i| Busy((0, (i + id) % 70))).collect();
    steps.extend([
        Take(0),
        Idle((0, id)),
        Complete(0, Uncertain),
        // Overflow was never named in the batch, so this is its first possible submission.
        Idle((0, (id + 64) % 70)),
        Complete(0, Accepted),
        Idle((0, id)),
        Complete(0, Definite),
        Idle((0, id)),
        Complete(0, Uncertain),
        Idle((0, id)),
        Idle((1, id)),
        Complete(1, Accepted),
        Advance(3600),
        Idle((1, id)),
        Advance(301),
        Idle((1, id)),
        Replace(1),
        Busy((1, id)),
        Take(1),
        Complete(1, BusyRace),
        Take(1),
        Replace(1),
        Idle((1, id)),
        Complete(1, Definite),
        Busy((1, id)),
        Take(1),
        Complete(1, Accepted),
        Idle((1, id)),
    ]);
    let mut counts = Counts::new();
    let mut test = Experiment::default();
    for step in steps {
        test.apply(step, &mut counts);
    }
}

#[test]
fn generated_busy_and_idle_prompts_share_one_repeat_per_session_and_request() {
    let mut counts = Counts::new();
    Hegel::new(|case| {
        let (setup, steps) = script(&case);
        case.note(&format!("setup={} {steps:?}", setup.len()));
        let mut test = Experiment::default();
        let mut setup_counts = Counts::new();
        for step in setup {
            test.apply(step, &mut setup_counts);
        }
        for step in steps {
            test.apply(step, &mut counts);
        }
    })
    .settings(Settings::new().test_cases(200).seed(Some(4803)))
    .run();
    eprintln!("parent notices {counts:?}");
    for label in [
        "idle",
        "busy",
        "take",
        "settle batch",
        "accepted",
        "refused",
        "unclear",
        "gone",
        "busy race",
        "replace",
        "time",
        "join",
        "overflow",
        "expired",
        "second",
        "suppressed",
    ] {
        assert!(counts.contains_key(label), "unreached: {label}");
    }
}
