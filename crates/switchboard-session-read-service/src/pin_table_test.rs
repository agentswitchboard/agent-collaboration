use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use hegel::generators as gs;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use switchboard_session_log::{SessionLogHistoryId, SessionLogKey, SessionLogSessionInput};
use workspace_ids::{PersonId, PinId, SessionReadAddress};

use super::{ConnectionId, PinLookup, PinRefusal, PinTable, PinnedCut};
use crate::read_limits::ReadLimits;
use crate::revocation_gate::ReleaseFence;

/// A real history id, made once by a real log.
fn history() -> SessionLogHistoryId {
    static HISTORY: OnceLock<SessionLogHistoryId> = OnceLock::new();
    HISTORY
        .get_or_init(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(async {
                    let folder = tempfile::tempdir().expect("folder");
                    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
                    let writer =
                        switchboard_session_events::SessionLogWriter::open_running_for_test(
                            &folder.path().join("log.sqlite"),
                            clock as Arc<dyn RuntimeClock>,
                        )
                        .await
                        .expect("writer");
                    writer
                        .ensure_session(&SessionLogSessionInput {
                            session_key: SessionLogKey::new("pins"),
                            agent_kind: None,
                            agent_session_id: None,
                        })
                        .await
                        .expect("session")
                        .history_id
                })
        })
        .clone()
}

fn person() -> PersonId {
    "01a22cbe-5137-73dd-920f-768512de0001"
        .parse()
        .expect("person")
}

fn address() -> SessionReadAddress {
    SessionReadAddress {
        machine_id: "01a22cbe-5137-73dd-920f-768512de0002"
            .parse()
            .expect("machine"),
        session_id: "session".parse().expect("session"),
        attachment_generation: workspace_ids::AttachmentGeneration::INITIAL,
    }
}

fn pin_id(index: u64) -> PinId {
    format!("01a22cbe-5137-73dd-920f-{index:012x}")
        .parse()
        .expect("pin id")
}

fn cut(connection: u64, expires_at: ClockInstant) -> PinnedCut {
    PinnedCut {
        connection: ConnectionId(connection),
        person_id: person(),
        address: address(),
        log_key: SessionLogKey::new("pins"),
        position: crate::captured_position::CapturedPosition {
            history_id: history(),
            cut: switchboard_session_log::ItemCut {
                event_number: 1,
                last_item_place: 0,
            },
            unreadable_waiting: None,
            waiting: Arc::from([]),
        },
        fence: ReleaseFence {
            session: None,
            person_id: person(),
            ticket: None,
            workspaces: Vec::new(),
        },
        expires_at,
    }
}

/// Against a model of live pins: at most the per-connection and Router caps, expiry fixed at
/// taking and never extended by use, and a pin found only on its own connection.
#[hegel::test(test_cases = 200)]
fn pins_keep_their_caps_and_fixed_expiry_against_a_model(case: hegel::TestCase) {
    let limits = ReadLimits {
        pins_per_connection: 3,
        pins_total: 5,
        pin_lifetime: Duration::from_secs(10),
        ..ReadLimits::default()
    };
    let table = PinTable::default();
    let mut now = ClockInstant::ZERO;
    let mut model: BTreeMap<u64, (u64, ClockInstant)> = BTreeMap::new();
    let mut next_pin = 1_u64;
    for _ in 0..case.draw(gs::integers::<u8>().max_value(40)) {
        match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => {
                let connection = u64::from(case.draw(gs::integers::<u8>().max_value(2)));
                model.retain(|_, (_, expires)| *expires > now);
                let expected = if model.len() >= limits.pins_total {
                    Err(PinRefusal::RouterFull)
                } else if model
                    .values()
                    .filter(|(owner, _)| *owner == connection)
                    .count()
                    >= limits.pins_per_connection
                {
                    Err(PinRefusal::ConnectionFull)
                } else {
                    Ok(pin_id(next_pin))
                };
                let expires = now.after(limits.pin_lifetime);
                let taken = table.take(pin_id(next_pin), cut(connection, expires), now, &limits);
                assert_eq!(taken, expected);
                if taken.is_ok() {
                    model.insert(next_pin, (connection, expires));
                }
                next_pin += 1;
            }
            1 => {
                let pin = 1 + u64::from(case.draw(gs::integers::<u8>().max_value(20)));
                let connection = u64::from(case.draw(gs::integers::<u8>().max_value(2)));
                let found = table.find(
                    &pin_id(pin),
                    ConnectionId(connection),
                    &person(),
                    &address(),
                    now,
                );
                match model.get(&pin).copied() {
                    Some((owner, _)) if owner != connection => {
                        assert_eq!(found, PinLookup::Missing);
                    }
                    Some((_, expires)) if expires <= now => {
                        assert_eq!(found, PinLookup::Expired);
                        model.remove(&pin);
                    }
                    Some((_, expires)) => {
                        assert!(
                            matches!(&found, PinLookup::Found(pinned) if pinned.expires_at == expires),
                            "use never extends a pin: {found:?}"
                        );
                    }
                    None => assert_eq!(found, PinLookup::Missing),
                }
            }
            _ => {
                now = now.after(Duration::from_secs(u64::from(
                    case.draw(gs::integers::<u8>().max_value(6)),
                )));
            }
        }
    }
}

#[test]
fn a_closed_connection_gives_up_its_pins() {
    let limits = ReadLimits::default();
    let table = PinTable::default();
    let later = ClockInstant::ZERO.after(Duration::from_secs(60));
    for index in 0..8 {
        table
            .take(
                pin_id(index + 1),
                cut(1, later),
                ClockInstant::ZERO,
                &limits,
            )
            .expect("pin");
    }
    assert_eq!(
        table.take(pin_id(9), cut(1, later), ClockInstant::ZERO, &limits),
        Err(PinRefusal::ConnectionFull),
        "the ninth pin on one connection is refused"
    );
    table.release_connection(ConnectionId(1));
    assert!(
        table
            .take(pin_id(10), cut(1, later), ClockInstant::ZERO, &limits)
            .is_ok()
    );
}

#[test]
fn debugging_a_pin_never_discloses_queue_text_or_aliases() {
    let mut pinned = cut(1, ClockInstant::ZERO);
    pinned.position.waiting = Arc::from([switchboard_session_calls::WaitingPromptSummary {
        reason: None,
        request_id: "019f0000-0000-7000-8000-000000000101".parse().expect("id"),
        order: std::num::NonZeroU32::MIN,
        version: std::num::NonZeroU32::MIN,
        state: switchboard_session_calls::WaitingPromptState::Queued,
        preview: switchboard_session_payloads::BoundedText::whole("private text"),
        display_alias: Some("private alias".into()),
    }]);
    for output in [format!("{:?}", pinned.position), format!("{pinned:#?}")] {
        assert!(!output.contains("private text") && !output.contains("private alias"));
        assert!(output.contains("waiting_count"));
    }
}
