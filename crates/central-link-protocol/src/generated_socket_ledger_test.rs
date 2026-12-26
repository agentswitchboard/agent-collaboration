//! Compare the physical socket with an ordered list of claims, including after restart.
use super::{ending_item, notice_item};
use crate::socket_mac_call_capabilities::{
    MacCallAttemptPhase, MacCallDeliveryKey, MacCallSkip, SocketMacCallState,
};
use crate::{MacCallKind, MacCapabilities};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
enum Step {
    Begin(u8),
    Recover(u8),
    Finish(u8),
    Done(u8),
    FinishSettled(u8),
    Settle(u8),
    Reopen,
    ReopenEndings,
    Abandon(u8, bool),
    Reload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    Open,
    Settled,
    Missed,
    Done,
}

type Counts = BTreeMap<&'static str, usize>;

fn key(id: u8) -> MacCallDeliveryKey {
    if id.is_multiple_of(2) {
        ending_item(usize::from(id))
    } else {
        notice_item(usize::from(id))
    }
}

#[derive(Default)]
struct Ledger {
    order: Vec<(u8, Claim)>,
    reported: bool,
    waiting: bool,
}

impl Ledger {
    fn claim(&mut self, id: u8, recovery: bool, counts: &mut Counts) -> Result<(), MacCallSkip> {
        if let Some((_, old)) = self.order.iter_mut().find(|(item, _)| *item == id) {
            if recovery && *old == Claim::Missed {
                *old = Claim::Open;
                *counts.entry("retry").or_default() += 1;
                return Ok(());
            }
            *counts.entry("duplicate").or_default() += 1;
            return Err(MacCallSkip::AlreadyOffered);
        }
        if self.order.len() == 96 {
            let candidate = self
                .order
                .iter()
                .enumerate()
                .filter_map(|(index, (item, state))| {
                    let rank = match state {
                        Claim::Open | Claim::Settled => return None,
                        Claim::Done if item % 2 == 1 => 0,
                        Claim::Missed => 1,
                        Claim::Done => 2,
                    };
                    Some((rank, index))
                })
                .min();
            let Some((_, index)) = candidate else {
                self.waiting = true;
                if std::mem::replace(&mut self.reported, true) {
                    *counts.entry("still full").or_default() += 1;
                    return Err(MacCallSkip::Saturated);
                }
                *counts.entry("full").or_default() += 1;
                return Err(MacCallSkip::FirstSaturation { capacity: 96 });
            };
            let (item, phase) = self.order.remove(index);
            let eviction = if phase == Claim::Missed {
                "evict miss"
            } else if item % 2 == 1 {
                "evict notice"
            } else {
                "evict ending"
            };
            *counts.entry(eviction).or_default() += 1;
        }
        self.order.push((id, Claim::Open));
        Ok(())
    }

    fn finish(&mut self, id: u8, result: Claim) -> bool {
        self.order.retain_mut(|(item, state)| {
            if *item != id {
                return true;
            }
            if *state == Claim::Open {
                *state = result;
                return true;
            }
            // Settling twice keeps the pin. Completing the owned attempt releases it.
            (*state == Claim::Settled) == (result == Claim::Settled)
        });
        let pinned = self
            .order
            .iter()
            .filter(|(_, s)| matches!(s, Claim::Open | Claim::Settled))
            .count();
        pinned < 96 && std::mem::take(&mut self.waiting)
    }

    fn finish_settled(&mut self, id: u8) -> bool {
        self.order.retain(|(item, _)| *item != id);
        let pinned = self
            .order
            .iter()
            .filter(|(_, s)| matches!(s, Claim::Open | Claim::Settled))
            .count();
        pinned < 96 && std::mem::take(&mut self.waiting)
    }

    fn check(&self, socket: &SocketMacCallState) {
        assert!(socket.items.len() <= 96);
        assert_eq!(socket.items.len(), self.order.len());
        for ((id, claim), (actual, phase)) in self.order.iter().zip(&socket.items) {
            assert_eq!(*actual, key(*id));
            let expected = match claim {
                Claim::Open => MacCallAttemptPhase::InFlight,
                Claim::Settled => MacCallAttemptPhase::SettledInFlight,
                Claim::Missed => MacCallAttemptPhase::Missed,
                Claim::Done => MacCallAttemptPhase::Done,
            };
            assert_eq!(*phase, expected);
        }
        assert_eq!(
            socket.pending_approvals(),
            self.order
                .iter()
                .filter(|(_, s)| matches!(s, Claim::Open | Claim::Settled))
                .map(|(id, _)| key(*id))
                .collect::<Vec<_>>()
        );
        assert!(serde_json::to_vec(socket).unwrap().len() < 12 * 1024);
    }

    fn apply(&mut self, socket: &mut SocketMacCallState, step: Step, counts: &mut Counts) {
        let label = match step {
            Step::Begin(id) => {
                assert_eq!(socket.begin(key(id)), self.claim(id, false, counts));
                "begin"
            }
            Step::Recover(id) => {
                assert_eq!(socket.begin_recovery(key(id)), self.claim(id, true, counts));
                "recover"
            }
            Step::Finish(id) => {
                assert_eq!(socket.finish(&key(id)), self.finish(id, Claim::Missed));
                "finish"
            }
            Step::Done(id) => {
                assert_eq!(socket.finish_done(&key(id)), self.finish(id, Claim::Done));
                "done"
            }
            Step::FinishSettled(id) => {
                assert_eq!(socket.finish_settled(&key(id)), self.finish_settled(id));
                "finish settled"
            }
            Step::Settle(id) => {
                assert_eq!(
                    socket.reclaim_settled(&key(id)),
                    self.finish(id, Claim::Settled)
                );
                "settle"
            }
            Step::Reopen => {
                self.order.retain(|(_, s)| *s != Claim::Missed);
                socket.reopen_missed();
                "reopen"
            }
            Step::ReopenEndings => {
                self.order
                    .retain(|(id, s)| id % 2 == 1 || *s != Claim::Missed);
                socket.reopen_missed_endings();
                "reopen endings"
            }
            Step::Abandon(id, owed) => {
                if !self
                    .order
                    .iter()
                    .any(|(item, s)| *item == id && matches!(s, Claim::Open | Claim::Settled))
                {
                    return;
                }
                socket.reconcile_abandoned(&key(id), owed);
                if !owed {
                    self.finish(id, Claim::Settled);
                }
                self.finish(id, Claim::Missed);
                if owed {
                    "abandoned owed"
                } else {
                    "abandoned saved"
                }
            }
            Step::Reload => {
                let bytes = serde_json::to_vec(socket).unwrap();
                *socket = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(serde_json::to_vec(socket).unwrap(), bytes);
                "reload"
            }
        };
        *counts.entry(label).or_default() += 1;
    }
}

fn script(case: &TestCase) -> (Vec<Step>, Vec<Step>) {
    use Step::{
        Abandon, Begin, Done, Finish, FinishSettled, Recover, Reload, Reopen, ReopenEndings, Settle,
    };
    let offset = case.draw(gs::integers::<u8>().max_value(11)) * 2;
    let setup: Vec<_> = (offset..offset + 96).map(Begin).collect();
    let mut steps = Vec::new();
    for _ in 0..case.draw(gs::integers::<u8>().min_value(12).max_value(80)) {
        let id = if case.draw(gs::booleans()) {
            case.draw(gs::integers::<u8>().max_value(119))
        } else {
            let pick = case.draw(gs::integers::<u8>().max_value(11));
            if pick < 6 {
                offset + pick
            } else {
                (offset + 96 + (pick - 6)) % 120
            }
        };
        steps.push(case.draw(gs::sampled_from(vec![
            Begin(id),
            Begin(id),
            Recover(id),
            Recover(id),
            Finish(id),
            Finish(id),
            Done(id),
            Done(id),
            FinishSettled(id),
            Settle(id),
            Reopen,
            ReopenEndings,
            Abandon(id, false),
            Abandon(id, true),
            Reload,
        ])));
    }
    (setup, steps)
}

#[test]
fn scripted_socket_ledger_preserves_claims_and_eviction_order() {
    use Step::{
        Abandon, Begin, Done, Finish, FinishSettled, Recover, Reload, Reopen, ReopenEndings, Settle,
    };
    let offset = 0;
    let mut steps: Vec<_> = (offset..offset + 96).map(Begin).collect();
    steps.extend([
        Settle(offset),
        Reload,
        Recover(offset),
        Begin(118),
        Begin(119),
        Done(offset + 2),
        Finish(offset + 4),
        Done(offset + 3),
        Done(offset + 1),
        Begin(118),
        Recover(119),
        Begin(offset + 1),
        Begin(offset + 3),
        Begin(120),
        FinishSettled(offset + 7),
        Finish(offset),
        Abandon(offset + 5, true),
        Abandon(offset + 6, false),
        Recover(offset + 5),
        Finish(offset + 5),
        Finish(offset + 8),
        ReopenEndings,
        Reopen,
    ]);
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding]
                .try_into()
                .unwrap(),
        })
        .unwrap();
    let mut model = Ledger::default();
    let mut counts = Counts::new();
    for step in steps {
        model.apply(&mut socket, step, &mut counts);
        model.check(&socket);
    }
}

#[test]
fn generated_socket_ledger_preserves_claims_and_eviction_order() {
    let mut counts = Counts::new();
    Hegel::new(|case| {
        let (setup, steps) = script(&case);
        case.note(&format!("setup={} {steps:?}", setup.len()));
        let mut socket = SocketMacCallState::default();
        socket
            .announce(MacCapabilities {
                handled_calls: vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding]
                    .try_into()
                    .unwrap(),
            })
            .unwrap();
        let mut model = Ledger::default();
        let mut setup_counts = Counts::new();
        for step in setup {
            model.apply(&mut socket, step, &mut setup_counts);
            model.check(&socket);
        }
        for step in steps {
            model.apply(&mut socket, step, &mut counts);
            model.check(&socket);
        }
    })
    .settings(Settings::new().test_cases(100).seed(Some(4802)))
    .run();
    eprintln!("socket ledger {counts:?}");
    for label in [
        "begin",
        "recover",
        "finish",
        "done",
        "finish settled",
        "settle",
        "reopen",
        "reopen endings",
        "abandoned saved",
        "abandoned owed",
        "reload",
        "full",
        "still full",
        "retry",
        "duplicate",
        "evict miss",
        "evict ending",
        "evict notice",
    ] {
        assert!(counts.contains_key(label), "unreached: {label}");
    }
}
