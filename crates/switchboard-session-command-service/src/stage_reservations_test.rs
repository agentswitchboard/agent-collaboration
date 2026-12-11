use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};

use super::*;

const CAPS: StageCaps = StageCaps {
    per_stage: 60,
    per_sender: 100,
    per_session: 120,
    global: 150,
};

fn sender(last: u8) -> PersonId {
    format!("01a22cde-9655-7901-9dfd-3bd58f3b10{last:02x}")
        .parse()
        .expect("person")
}

fn session(name: &str) -> SessionLogKey {
    SessionLogKey::new(format!("service/endpoint/{name}"))
}

fn claim<'claim>(
    stage_id: &'claim str,
    session: &'claim SessionLogKey,
    sender: &'claim PersonId,
    bytes: u64,
) -> StageClaim<'claim> {
    StageClaim {
        stage_id,
        session,
        sender,
        bytes,
        expires_at_ms: 1_000,
    }
}

#[test]
fn a_stage_larger_than_one_stage_may_be_is_refused_as_too_large() {
    let book = StageReservations::default();
    let (one, alice) = (session("one"), sender(1));

    let refused = book.reserve(CAPS, &claim("a", &one, &alice, 61));

    assert_eq!(refused, Err(ReservationRefused::StageTooLarge));
    assert_eq!(book.reserve(CAPS, &claim("b", &one, &alice, 60)), Ok(()));
}

#[test]
fn each_aggregate_bound_refuses_with_nothing_reserved_and_a_release_returns_the_room() {
    let book = StageReservations::default();
    let (one, two, three) = (session("one"), session("two"), session("three"));
    let (alice, bob, carol) = (sender(1), sender(2), sender(3));
    book.reserve(CAPS, &claim("a1", &one, &alice, 60))
        .expect("first stage");

    // Alice's own stages: 60 + 60 > 100.
    assert_eq!(
        book.reserve(CAPS, &claim("a2", &two, &alice, 60)),
        Err(ReservationRefused::NoRoom)
    );
    // Session one's stages: 60 + 60 + 1 > 120 once Bob holds 60 there.
    book.reserve(CAPS, &claim("b1", &one, &bob, 60))
        .expect("bob in session one");
    assert_eq!(
        book.reserve(CAPS, &claim("c1", &one, &carol, 1)),
        Err(ReservationRefused::NoRoom)
    );
    // Every session's stages: 120 + 31 > 150.
    assert_eq!(
        book.reserve(CAPS, &claim("c3", &three, &carol, 31)),
        Err(ReservationRefused::NoRoom)
    );
    assert_eq!(book.reserve(CAPS, &claim("c3", &three, &carol, 30)), Ok(()));

    assert!(book.release("a1"));
    assert!(!book.release("a1"), "a stage's room is given back once");
    assert_eq!(book.reserve(CAPS, &claim("a2", &two, &alice, 20)), Ok(()));
}

#[test]
fn expired_stages_and_stages_their_owner_no_longer_holds_give_their_room_back() {
    let book = StageReservations::default();
    let (one, two) = (session("one"), session("two"));
    let alice = sender(1);
    book.reserve(
        CAPS,
        &StageClaim {
            expires_at_ms: 500,
            ..claim("early", &one, &alice, 50)
        },
    )
    .expect("early");
    book.reserve(CAPS, &claim("late", &two, &alice, 50))
        .expect("late");

    book.release_expired(500);
    book.release_unless_open(&two, |stage_id| stage_id != "late");

    assert_eq!(
        book.reserve(CAPS, &claim("full", &one, &alice, 60)),
        Ok(()),
        "both reservations were given back"
    );
}

/// One generated step against the book.
#[derive(Clone, Copy, Debug)]
enum Step {
    Reserve {
        session: u8,
        sender: u8,
        bytes: u64,
        expires_at_ms: u64,
    },
    Release(usize),
    Expire(u64),
    Reconcile(u8),
}

/// One open reservation as the property's model keeps it.
struct ModelReservation {
    stage_id: String,
    session: u8,
    sender: u8,
    bytes: u64,
    expires_at_ms: u64,
}

/// What one step decided, as the campaign counts it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Boundary {
    ReservedOk,
    RefusedPerStage,
    /// The sender's open stages left too little room, though the one stage fit.
    RefusedPerSender,
    /// The session's open stages left too little room, though the stage and sender fit.
    RefusedPerSession,
    /// Every open stage together left too little room, though all the rest fit.
    RefusedGlobal,
    /// A release gave back an open stage's room.
    Released,
    /// An expiry gave back at least one open stage's room.
    Expired,
    /// A reconcile gave back the room of at least one stage its owner no longer holds.
    Reconciled,
}

const BOUNDARIES: [Boundary; 8] = [
    Boundary::ReservedOk,
    Boundary::RefusedPerStage,
    Boundary::RefusedPerSender,
    Boundary::RefusedPerSession,
    Boundary::RefusedGlobal,
    Boundary::Released,
    Boundary::Expired,
    Boundary::Reconciled,
];

/// How often the campaign reached each boundary.
#[derive(Default)]
struct Reach {
    reached: std::sync::Mutex<BTreeMap<Boundary, u64>>,
}

impl Reach {
    /// Counts `boundary`; called only after the step's outcome and the whole book were
    /// asserted against the model.
    fn hit(&self, boundary: Boundary) {
        *self
            .reached
            .lock()
            .expect("reach")
            .entry(boundary)
            .or_default() += 1;
    }

    fn counts(&self) -> BTreeMap<Boundary, u64> {
        let reached = self.reached.lock().expect("reach");
        BOUNDARIES
            .iter()
            .map(|boundary| {
                (
                    *boundary,
                    reached.get(boundary).copied().unwrap_or_default(),
                )
            })
            .collect()
    }
}

/// Reserves are drawn most often so the bounds fill; an expiry reaches about a tenth of the
/// stages' lifetimes, so the book is not emptied at once.
fn draw_step(case: &TestCase) -> Step {
    match case.draw(gs::integers::<u8>().max_value(5)) {
        0..=2 => Step::Reserve {
            session: case.draw(gs::integers::<u8>().max_value(2)),
            sender: case.draw(gs::integers::<u8>().max_value(2)),
            bytes: case.draw(gs::integers::<u64>().max_value(70)),
            expires_at_ms: case.draw(gs::integers::<u64>().max_value(1_000)),
        },
        3 => Step::Release(case.draw(gs::integers::<usize>().max_value(40))),
        4 => Step::Expire(case.draw(gs::integers::<u64>().max_value(100))),
        _ => Step::Reconcile(case.draw(gs::integers::<u8>().max_value(2))),
    }
}

#[hegel::standalone_function(test_cases = 100)]
fn reservation_campaign(case: TestCase, reach: &Reach) {
    let count = case.draw(gs::integers::<usize>().min_value(10).max_value(40));
    let steps: Vec<Step> = (0..count).map(|_| draw_step(&case)).collect();
    let book = StageReservations::default();
    // The model: every open reservation.
    let mut open: Vec<ModelReservation> = Vec::new();
    for (index, step) in steps.into_iter().enumerate() {
        let decided = match step {
            Step::Reserve {
                session: session_number,
                sender: sender_number,
                bytes,
                expires_at_ms,
            } => {
                let stage_id = format!("stage-{index}");
                let total = |keep: &dyn Fn(&ModelReservation) -> bool| {
                    open.iter()
                        .filter(|entry| keep(entry))
                        .map(|entry| entry.bytes)
                        .sum::<u64>()
                };
                // The model names which bound refuses, in the book's order of checks.
                let boundary = if bytes > CAPS.per_stage {
                    Boundary::RefusedPerStage
                } else if total(&|entry| entry.sender == sender_number) + bytes > CAPS.per_sender {
                    Boundary::RefusedPerSender
                } else if total(&|entry| entry.session == session_number) + bytes > CAPS.per_session
                {
                    Boundary::RefusedPerSession
                } else if total(&|_| true) + bytes > CAPS.global {
                    Boundary::RefusedGlobal
                } else {
                    Boundary::ReservedOk
                };
                let expected = match boundary {
                    Boundary::RefusedPerStage => Err(ReservationRefused::StageTooLarge),
                    Boundary::ReservedOk => Ok(()),
                    _ => Err(ReservationRefused::NoRoom),
                };
                let key = session(&session_number.to_string());
                let person = sender(sender_number);
                let reserved = book.reserve(
                    CAPS,
                    &StageClaim {
                        expires_at_ms,
                        ..claim(&stage_id, &key, &person, bytes)
                    },
                );
                assert_eq!(reserved, expected, "{step:?}");
                if reserved.is_ok() {
                    open.push(ModelReservation {
                        stage_id,
                        session: session_number,
                        sender: sender_number,
                        bytes,
                        expires_at_ms,
                    });
                }
                Some(boundary)
            }
            Step::Release(pick) => {
                let stage_id = open
                    .get(pick % open.len().max(1))
                    .map(|entry| entry.stage_id.clone())
                    .unwrap_or_default();
                let held = open.iter().any(|entry| entry.stage_id == stage_id);
                assert_eq!(book.release(&stage_id), held, "{step:?}");
                open.retain(|entry| entry.stage_id != stage_id);
                held.then_some(Boundary::Released)
            }
            Step::Expire(now_ms) => {
                book.release_expired(now_ms);
                let before = open.len();
                open.retain(|entry| entry.expires_at_ms > now_ms);
                (open.len() < before).then_some(Boundary::Expired)
            }
            Step::Reconcile(session_number) => {
                // The owner of this session holds only its even-numbered stages.
                let still_open = |stage_id: &str| stage_id.ends_with(['0', '2', '4', '6', '8']);
                book.release_unless_open(&session(&session_number.to_string()), still_open);
                let before = open.len();
                open.retain(|entry| entry.session != session_number || still_open(&entry.stage_id));
                (open.len() < before).then_some(Boundary::Reconciled)
            }
        };
        let ledger = book.book();
        assert_eq!(
            ledger.by_stage.keys().cloned().collect::<Vec<_>>(),
            {
                let mut ids: Vec<String> =
                    open.iter().map(|entry| entry.stage_id.clone()).collect();
                ids.sort();
                ids
            },
            "after {step:?}"
        );
        assert_eq!(
            ledger.global,
            open.iter().map(|entry| entry.bytes).sum::<u64>()
        );
        assert!(ledger.global <= CAPS.global);
        assert!(
            ledger
                .per_sender
                .values()
                .all(|total| *total <= CAPS.per_sender)
        );
        assert!(
            ledger
                .per_session
                .values()
                .all(|total| *total <= CAPS.per_session)
        );
        drop(ledger);
        if let Some(boundary) = decided {
            reach.hit(boundary);
        }
    }
}

#[test]
fn the_book_counts_exactly_its_open_reservations_and_never_passes_a_bound() {
    let reach = Reach::default();
    reservation_campaign(&reach);
    let counts = reach.counts();
    eprintln!("stage reservation campaign reachability: {counts:?}");
    for (boundary, reached) in &counts {
        assert!(
            *reached > 0,
            "the campaign never reached {boundary:?}: {counts:?}"
        );
    }
}
