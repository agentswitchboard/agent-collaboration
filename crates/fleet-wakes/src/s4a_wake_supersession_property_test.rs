//! Fixed-seed Hegel property test proving that superseding an uncertain delivery with a new
//! occurrence keeps at most one sendable delivery per wake (T-0188 section D).
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn generated_uncertain_supersession_keeps_at_most_one_sendable_delivery() {
    const SEED: u64 = 0x0188_54a0;
    let superseded_uncertain = AtomicUsize::new(0);
    let old_refusal_discarded = AtomicUsize::new(0);
    let old_accepted = AtomicUsize::new(0);
    let collapsed_open = AtomicUsize::new(0);

    hegel::Hegel::new(|case| {
        let start = "2026-12-02T10:00:00Z";
        let wake = admitted("creator", every(300), until("2026-12-02T11:30:00Z"), start);
        let mut world = World {
            wake,
            deliveries: Vec::new(),
            marked_for_discard: Vec::new(),
            now: at(start),
            step: 0,
        };
        for _ in 0..case.draw(gs::integers::<u8>().min_value(6).max_value(48)) {
            world.now +=
                Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(360)));
            match case.draw(gs::integers::<u8>().max_value(6)) {
                0 | 1 => {
                    if let Some(due) =
                        WakeMachine::next_due(&world.wake).filter(|due| *due <= world.now)
                        && world.wake.next_due_at == Some(due)
                        && world.wake.state == WakeState::Active
                    {
                        let had_uncertain = world.wake.delivery.as_ref().is_some_and(|l| {
                            l.view == crate::s4a_wake_model::DeliveryView::Uncertain
                        });
                        let before_count = world.deliveries.len();
                        world.apply_wake(WakeEvent::DueReached { occurrence: due });
                        if world.deliveries.len() > before_count && had_uncertain {
                            superseded_uncertain.fetch_add(1, Ordering::Relaxed);
                        } else if world.deliveries.len() == before_count && before_count > 0 {
                            collapsed_open.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                2 => {
                    if let Some(latest) = world.latest()
                        && let DeliveryState::Pending { next_attempt } = latest.state
                    {
                        world.apply_delivery(
                            &latest.delivery_id,
                            DeliveryEvent::Dispatched {
                                attempt: next_attempt,
                            },
                        );
                    }
                }
                3 => {
                    if let Some(latest) = world.latest()
                        && let DeliveryState::Dispatching { attempt, .. } = latest.state
                    {
                        let outcome = handoff_outcome(case.draw(gs::integers::<u8>().max_value(3)));
                        world.apply_delivery(
                            &latest.delivery_id,
                            DeliveryEvent::Outcome { attempt, outcome },
                        );
                    }
                }
                4 => {
                    let uncertain_ids: Vec<_> = world
                        .deliveries
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, d)| match d.state {
                            DeliveryState::Uncertain { attempt, .. } => {
                                Some((idx, d.delivery_id.clone(), attempt))
                            }
                            DeliveryState::Pending { .. }
                            | DeliveryState::Dispatching { .. }
                            | DeliveryState::Retryable { .. }
                            | DeliveryState::Accepted { .. }
                            | DeliveryState::Failed { .. }
                            | DeliveryState::Retired { .. }
                            | DeliveryState::Discarded { .. } => None,
                        })
                        .collect();
                    if !uncertain_ids.is_empty() {
                        let pick =
                            case.draw(gs::integers::<usize>().max_value(uncertain_ids.len() - 1));
                        let (idx, id, attempt) = uncertain_ids[pick].clone();
                        let is_older = idx + 1 < world.deliveries.len();
                        let outcome = handoff_outcome(case.draw(gs::integers::<u8>().max_value(3)));
                        world.apply_delivery(&id, DeliveryEvent::Reconciled { attempt, outcome });
                        if is_older {
                            match world.deliveries[idx].state {
                                DeliveryState::Discarded { .. } => {
                                    old_refusal_discarded.fetch_add(1, Ordering::Relaxed);
                                }
                                DeliveryState::Accepted { .. } => {
                                    old_accepted.fetch_add(1, Ordering::Relaxed);
                                }
                                DeliveryState::Pending { .. }
                                | DeliveryState::Dispatching { .. }
                                | DeliveryState::Retryable { .. } => {
                                    panic!("superseded uncertain delivery became sendable again");
                                }
                                DeliveryState::Failed { .. }
                                | DeliveryState::Retired { .. }
                                | DeliveryState::Uncertain { .. } => {}
                            }
                        }
                    }
                }
                5 => {
                    if let Some(latest) = world.latest() {
                        world.apply_delivery(&latest.delivery_id, DeliveryEvent::RetryDue);
                    }
                }
                _ => {
                    let event = match case.draw(gs::integers::<u8>().max_value(2)) {
                        0 => WakeEvent::Pause { by: owner() },
                        1 => WakeEvent::Resume { by: owner() },
                        _ => WakeEvent::Cancel { by: owner() },
                    };
                    world.apply_wake(event);
                }
            }
            world.check_invariants();
        }
    })
    .settings(hegel::Settings::new().test_cases(200).seed(Some(SEED)))
    .run();

    let sup = superseded_uncertain.load(Ordering::Relaxed);
    let disc = old_refusal_discarded.load(Ordering::Relaxed);
    let acc = old_accepted.load(Ordering::Relaxed);
    let col = collapsed_open.load(Ordering::Relaxed);
    eprintln!(
        "hegel s4a_wake_machine seed={SEED:#x} counts: superseded_uncertain={sup} old_refusal_discarded={disc} old_accepted={acc} collapsed_open={col}"
    );
    assert!(sup > 0 && disc > 0 && acc > 0 && col > 0);
}
