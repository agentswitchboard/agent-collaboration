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

#[hegel::test(test_cases = 100)]
fn the_book_counts_exactly_its_open_reservations_and_never_passes_a_bound(case: TestCase) {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<usize>().max_value(40)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => Step::Reserve {
                session: case.draw(gs::integers::<u8>().max_value(2)),
                sender: case.draw(gs::integers::<u8>().max_value(2)),
                bytes: case.draw(gs::integers::<u64>().max_value(70)),
                expires_at_ms: case.draw(gs::integers::<u64>().max_value(100)),
            },
            1 => Step::Release(case.draw(gs::integers::<usize>().max_value(40))),
            2 => Step::Expire(case.draw(gs::integers::<u64>().max_value(100))),
            _ => Step::Reconcile(case.draw(gs::integers::<u8>().max_value(2))),
        })
        .collect();
    let book = StageReservations::default();
    // The model: every open reservation.
    let mut open: Vec<ModelReservation> = Vec::new();
    for (index, step) in steps.into_iter().enumerate() {
        match step {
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
                let expected = if bytes > CAPS.per_stage {
                    Err(ReservationRefused::StageTooLarge)
                } else if total(&|entry| entry.sender == sender_number) + bytes > CAPS.per_sender
                    || total(&|entry| entry.session == session_number) + bytes > CAPS.per_session
                    || total(&|_| true) + bytes > CAPS.global
                {
                    Err(ReservationRefused::NoRoom)
                } else {
                    Ok(())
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
            }
            Step::Release(pick) => {
                let stage_id = open
                    .get(pick % open.len().max(1))
                    .map(|entry| entry.stage_id.clone())
                    .unwrap_or_default();
                let held = open.iter().any(|entry| entry.stage_id == stage_id);
                assert_eq!(book.release(&stage_id), held, "{step:?}");
                open.retain(|entry| entry.stage_id != stage_id);
            }
            Step::Expire(now_ms) => {
                book.release_expired(now_ms);
                open.retain(|entry| entry.expires_at_ms > now_ms);
            }
            Step::Reconcile(session_number) => {
                // The owner of this session holds only its even-numbered stages.
                let still_open = |stage_id: &str| stage_id.ends_with(['0', '2', '4', '6', '8']);
                book.release_unless_open(&session(&session_number.to_string()), still_open);
                open.retain(|entry| entry.session != session_number || still_open(&entry.stage_id));
            }
        }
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
    }
}
