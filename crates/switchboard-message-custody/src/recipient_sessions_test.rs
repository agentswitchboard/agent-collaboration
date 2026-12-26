use super::{
    CombinedRecipientSessionDirectory, RecipientSessionAnswer, RecipientSessionDirectory,
    RecipientSessionSources, SessionInventory, SessionInventoryAnswer, SessionInventoryPart,
    SessionInventorySource, UnavailableSessionInventory, combine_inventory_answers,
    resolve_recipient_parts,
};
use crate::recipient_inbox::{InboxOfferResult, RecipientInbox};
use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use hegel::generators as gs;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use std::{
    future::{Future, pending, ready},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
    time::Duration,
};
use switchboard_machine_core_store::{
    InboxDecision, InboxRefusalReason, InboxStore, MachineLocalStore,
};
use workspace_ids::{MachineId, SessionId, SessionRef};
use workspace_model::{
    PostText,
    central_mail::{MessageDelivery, MessageSender, MessageState},
};

#[test]
fn lookup_budget_leaves_room_for_the_client_reply() {
    assert_eq!(super::RECIPIENT_LOOKUP_BUDGET, Duration::from_secs(10));
}

const fn observation(at_least: usize, complete: bool) -> SessionInventoryAnswer {
    if complete {
        SessionInventoryAnswer::Complete(at_least)
    } else {
        SessionInventoryAnswer::AtLeast(at_least)
    }
}

fn expected_answer(answers: [(usize, bool); 3]) -> RecipientSessionAnswer {
    use RecipientSessionAnswer::{AmbiguousSession, CouldNotTell, KnownOnce, UnknownSession};
    let total = answers
        .iter()
        .map(|(count, _)| *count)
        .fold(0_usize, usize::saturating_add);
    match total {
        2.. => AmbiguousSession,
        _ if answers.iter().any(|(_, may_hide_match)| *may_hide_match) => CouldNotTell,
        1 => KnownOnce,
        _ => UnknownSession,
    }
}

#[test]
fn all_three_source_combinations_obey_the_precedence_table() {
    use SessionInventoryAnswer::{AtLeast, Complete};
    let answers = [
        (Complete(0), (0, false)),
        (Complete(1), (1, false)),
        (Complete(2), (2, false)),
        (AtLeast(0), (0, true)),
        (AtLeast(1), (1, true)),
        (AtLeast(2), (2, true)),
    ];
    for (first, first_fact) in answers {
        for (second, second_fact) in answers {
            for (third, third_fact) in answers {
                let sources = [first, second, third];
                assert_eq!(
                    combine_inventory_answers(sources),
                    expected_answer([first_fact, second_fact, third_fact]),
                    "{sources:?}",
                );
            }
        }
    }
    assert_eq!(
        combine_inventory_answers([]),
        RecipientSessionAnswer::UnknownSession
    );
}

#[hegel::test(test_cases = 160)]
fn larger_lower_bounds_do_not_overflow_or_hide_duplicates(case: hegel::TestCase) {
    use SessionInventoryAnswer::{AtLeast, Complete};
    let answers = std::array::from_fn(|_| {
        let count = case.draw(gs::integers::<usize>());
        if case.draw(gs::booleans()) {
            (Complete(count), (count, false))
        } else {
            (AtLeast(count), (count, true))
        }
    });
    assert_eq!(
        combine_inventory_answers(answers.map(|(answer, _)| answer)),
        expected_answer(answers.map(|(_, fact)| fact))
    );
    assert_eq!(
        combine_inventory_answers([observation(usize::MAX, false), observation(1, true)]),
        RecipientSessionAnswer::AmbiguousSession
    );
}

struct SpecimenSource {
    duplicates: usize,
    incomplete: bool,
}

impl SessionInventory for SpecimenSource {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>> {
        let answer = match session_id.as_str() {
            "duplicate" => observation(self.duplicates, true),
            "unavailable" => observation(0, !self.incomplete),
            _ => observation(0, true),
        };
        Box::pin(ready(answer))
    }
}

fn offer(machine_id: &MachineId, message_id: &str, session_id: &str) -> ValidatedDeliveryOffer {
    let message = DeliveryMessage::Direct(DirectOfferMessage {
        message_id: message_id.parse().unwrap(),
        sender: MessageSender::Central,
        target: SessionRef {
            machine_id: machine_id.clone(),
            session_id: session_id.parse().unwrap(),
        },
        body: DirectOfferBody::Direct {
            body: PostText::try_from("recipient directory specimen".to_owned()).unwrap(),
            delivery: MessageDelivery::Auto,
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
    });
    ValidatedDeliveryOffer::new(
        Box::new(message),
        Some(TimeLeft::try_from(123_000).unwrap()),
    )
    .unwrap()
}

#[tokio::test]
async fn real_directory_drives_durable_refusals_and_deferred_lookup_distinctly() {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("machine_local.sqlite");
    let machine_id: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let clock =
        Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(1_763_380_800_000)).unwrap());
    let directory = Arc::new(CombinedRecipientSessionDirectory::new(
        RecipientSessionSources {
            codex: Arc::new(SpecimenSource {
                duplicates: 1,
                incomplete: false,
            }),
            managed_providers: Arc::new(SpecimenSource {
                duplicates: 1,
                incomplete: true,
            }),
            claude_terminal: Arc::new(SpecimenSource {
                duplicates: 0,
                incomplete: false,
            }),
            antigravity_cli: Arc::new(SpecimenSource {
                duplicates: 0,
                incomplete: false,
            }),
        },
    ));
    let arrival = clock.utc_now();
    let mut inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine_id.clone(),
        directory,
        clock,
    );

    let unknown = "019f0000-0000-7000-8000-000000000091";
    let duplicate = "019f0000-0000-7000-8000-000000000092";
    let unavailable = "019f0000-0000-7000-8000-000000000093";
    let unknown_decision = InboxDecision::Refused {
        reason: InboxRefusalReason::UnknownSession,
    };
    assert_eq!(
        inbox
            .receive_offer(offer(&machine_id, unknown, "unknown"), arrival)
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: unknown_decision
        }
    );
    assert_eq!(
        inbox
            .receive_offer(offer(&machine_id, unknown, "unknown"), arrival)
            .await
            .unwrap(),
        InboxOfferResult::AlreadyDecided {
            decision: unknown_decision
        }
    );
    assert_eq!(
        inbox
            .receive_offer(offer(&machine_id, duplicate, "duplicate"), arrival)
            .await
            .unwrap(),
        InboxOfferResult::Recorded {
            decision: InboxDecision::Refused {
                reason: InboxRefusalReason::AmbiguousSession
            }
        }
    );
    assert_eq!(
        inbox
            .receive_offer(offer(&machine_id, unavailable, "unavailable"), arrival)
            .await
            .unwrap(),
        InboxOfferResult::LookupDeferred
    );
    assert!(inbox.needs_local_retry());
    let mut durable = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let pending = durable.pending_receipts().await.unwrap();
    assert!(pending.corrupt_rows.is_empty());
    assert_eq!(pending.healthy.len(), 2);
    assert!(
        durable
            .receipt_for(&unavailable.parse().unwrap())
            .await
            .unwrap()
            .healthy
            .is_none()
    );
}

struct FixedObservation(usize);

impl SessionInventory for FixedObservation {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> super::InventoryRead<'lookup> {
        Box::pin(ready(observation(self.0, true)))
    }
}

struct HeldInventory;

impl SessionInventory for HeldInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> super::InventoryRead<'lookup> {
        Box::pin(pending())
    }
}

struct GatedInventory(tokio::sync::Notify);

impl SessionInventory for GatedInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> super::InventoryRead<'lookup> {
        Box::pin(async {
            self.0.notified().await;
            observation(1, true)
        })
    }
}

#[tokio::test]
async fn two_proved_claims_finish_without_a_source_held_before_or_after_them() {
    for held_first in [true, false] {
        let gated = Arc::new(GatedInventory(tokio::sync::Notify::new()));
        let (codex, claude_terminal): (Arc<dyn SessionInventory>, Arc<dyn SessionInventory>) =
            if held_first {
                (Arc::new(HeldInventory), gated.clone())
            } else {
                (gated.clone(), Arc::new(HeldInventory))
            };
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex,
            managed_providers: Arc::new(FixedObservation(1)),
            claude_terminal,
            antigravity_cli: Arc::new(FixedObservation(0)),
        });
        let clock = ManualClock::starting_at(SyncTime::from_unix_millis(0)).unwrap();
        let target = "target".parse().unwrap();
        let deadline = clock.monotonic_now().after(Duration::from_secs(30));
        let mut lookup = directory.query_until(&target, &clock, deadline);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(lookup.as_mut().poll(&mut cx).is_pending());
        gated.0.notify_one();
        assert_eq!(
            lookup.as_mut().poll(&mut cx),
            Poll::Ready(RecipientSessionAnswer::AmbiguousSession)
        );
    }
}

#[tokio::test]
async fn budget_defers_with_one_or_zero_claims_when_a_source_is_still_pending() {
    for count in [0, 1] {
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(HeldInventory),
            managed_providers: Arc::new(FixedObservation(count)),
            claude_terminal: Arc::new(FixedObservation(0)),
            antigravity_cli: Arc::new(FixedObservation(0)),
        });
        let clock = ManualClock::starting_at(SyncTime::from_unix_millis(0)).unwrap();
        let target = "target".parse().unwrap();
        let budget = super::RECIPIENT_LOOKUP_BUDGET;
        let mut lookup =
            directory.query_until(&target, &clock, clock.monotonic_now().after(budget));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(lookup.as_mut().poll(&mut cx).is_pending());
        clock.advance(budget).unwrap();
        assert_eq!(
            lookup.as_mut().poll(&mut cx),
            Poll::Ready(RecipientSessionAnswer::CouldNotTell)
        );
    }
}

#[tokio::test]
async fn an_unavailable_authority_makes_zero_and_one_claim_inconclusive() {
    for other_claims in [0, 1] {
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(FixedObservation(other_claims)),
            managed_providers: Arc::new(FixedObservation(0)),
            claude_terminal: Arc::new(UnavailableSessionInventory),
            antigravity_cli: Arc::new(FixedObservation(0)),
        });
        assert_eq!(
            directory
                .query_recipient_session(&"target".parse().unwrap())
                .await,
            RecipientSessionAnswer::CouldNotTell
        );
    }
}

#[tokio::test]
async fn custody_keeps_two_proved_claims_when_answer_and_deadline_are_ready_together() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine-local.sqlite");
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(0)).unwrap());
    let gated = Arc::new(GatedInventory(tokio::sync::Notify::new()));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(HeldInventory),
        managed_providers: Arc::new(FixedObservation(1)),
        claude_terminal: gated.clone(),
        antigravity_cli: Arc::new(FixedObservation(0)),
    });
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let message_id = "019f0000-0000-7000-8000-000000000095";
    let mut inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine.clone(),
        Arc::new(directory),
        clock.clone(),
    );
    let budget = super::RECIPIENT_LOOKUP_BUDGET;
    let advance = async {
        clock
            .not_due_check_now(clock.monotonic_now().after(budget))
            .await;
        gated.0.notify_one();
        clock.advance(budget).unwrap();
    };
    let (result, ()) = tokio::join!(
        inbox.receive_offer(offer(&machine, message_id, "target"), clock.utc_now()),
        advance,
    );
    let decision = InboxDecision::Refused {
        reason: InboxRefusalReason::AmbiguousSession,
    };
    assert_eq!(result.unwrap(), InboxOfferResult::Recorded { decision });
    let mut durable = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let receipt = durable
        .receipt_for(&message_id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(receipt.healthy.unwrap().decision, decision);
}

#[test]
fn claude_precedence_preserves_distinct_claims_and_lookup_completeness() {
    use RecipientSessionAnswer::{AmbiguousSession, CouldNotTell, KnownOnce, UnknownSession};
    use SessionInventoryAnswer::{AtLeast, Complete};
    use SessionInventorySource::{ClaudeTerminal, Independent, ManagedClaude};

    for (managed, terminal, independent, expected) in [
        (Complete(1), Complete(2), Complete(0), KnownOnce),
        (Complete(1), Complete(1), Complete(1), AmbiguousSession),
        (Complete(1), AtLeast(2), Complete(0), CouldNotTell),
        (AtLeast(1), Complete(2), Complete(0), CouldNotTell),
        (AtLeast(0), Complete(2), Complete(0), CouldNotTell),
        (AtLeast(0), Complete(2), Complete(1), AmbiguousSession),
        (Complete(0), Complete(2), Complete(0), AmbiguousSession),
        (Complete(0), Complete(1), Complete(0), KnownOnce),
        (Complete(0), Complete(0), Complete(0), UnknownSession),
    ] {
        let parts = [
            (ManagedClaude, managed),
            (ClaudeTerminal, terminal),
            (Independent, independent),
        ];
        assert_eq!(resolve_recipient_parts(parts), expected, "{parts:?}");
        assert_eq!(
            resolve_recipient_parts(parts.into_iter().rev()),
            expected,
            "{parts:?}"
        );
    }
}

struct ScopedObservation {
    source: SessionInventorySource,
    count: usize,
    release: Option<tokio::sync::Notify>,
}

impl SessionInventory for ScopedObservation {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> super::InventoryRead<'lookup> {
        Box::pin(async {
            if let Some(release) = &self.release {
                release.notified().await;
            }
            SessionInventoryAnswer::Complete(self.count)
        })
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        target: &'lookup SessionId,
        _: Option<router_clock::ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: self.source,
            observed: SessionInventoryAnswer::AtLeast(0),
            read: self.lookup_session(target),
        }]
    }
}

#[tokio::test]
async fn terminal_twins_wait_for_managed_presence_or_absence() {
    for (count, expected) in [
        (0, RecipientSessionAnswer::AmbiguousSession),
        (1, RecipientSessionAnswer::KnownOnce),
    ] {
        let managed = Arc::new(ScopedObservation {
            source: SessionInventorySource::ManagedClaude,
            count,
            release: Some(tokio::sync::Notify::new()),
        });
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(FixedObservation(0)),
            managed_providers: managed.clone(),
            claude_terminal: Arc::new(ScopedObservation {
                source: SessionInventorySource::ClaudeTerminal,
                count: 2,
                release: None,
            }),
            antigravity_cli: Arc::new(FixedObservation(0)),
        });
        let target = "target".parse().unwrap();
        let mut lookup = directory.query_recipient_session(&target);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(lookup.as_mut().poll(&mut cx).is_pending());
        managed.release.as_ref().unwrap().notify_one();
        assert_eq!(lookup.await, expected);
    }
}

#[test]
fn antigravity_managed_and_cli_sources_deduplicate_without_hiding_distinct_claims() {
    use RecipientSessionAnswer::{AmbiguousSession, CouldNotTell, KnownOnce, UnknownSession};
    use SessionInventoryAnswer::{AtLeast, Complete};
    use SessionInventorySource::{AntigravityCli, Independent, ManagedAntigravity};

    for (managed, cli, independent, expected) in [
        (Complete(1), Complete(1), Complete(0), KnownOnce),
        (Complete(1), Complete(0), Complete(0), KnownOnce),
        (Complete(0), Complete(1), Complete(0), KnownOnce),
        (Complete(0), Complete(0), Complete(0), UnknownSession),
        (Complete(1), Complete(1), Complete(1), AmbiguousSession),
        (Complete(0), Complete(1), Complete(1), AmbiguousSession),
        (AtLeast(0), Complete(1), Complete(0), CouldNotTell),
        (AtLeast(0), Complete(1), Complete(1), AmbiguousSession),
        (Complete(1), AtLeast(0), Complete(0), CouldNotTell),
    ] {
        let parts = [
            (ManagedAntigravity, managed),
            (AntigravityCli, cli),
            (Independent, independent),
        ];
        assert_eq!(resolve_recipient_parts(parts), expected, "{parts:?}");
        assert_eq!(
            resolve_recipient_parts(parts.into_iter().rev()),
            expected,
            "{parts:?}"
        );
    }
}

struct FixedAnswer(SessionInventoryAnswer);

impl SessionInventory for FixedAnswer {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> super::InventoryRead<'lookup> {
        Box::pin(ready(self.0))
    }
}

fn admitted_directory(
    codex: SessionInventoryAnswer,
    managed: SessionInventoryAnswer,
    admitted: SessionInventoryAnswer,
) -> CombinedRecipientSessionDirectory {
    CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(FixedAnswer(codex)),
        managed_providers: Arc::new(FixedAnswer(managed)),
        claude_terminal: Arc::new(FixedObservation(0)),
        antigravity_cli: Arc::new(FixedObservation(0)),
    })
    .with_admitted_interactive_sessions(Arc::new(FixedAnswer(admitted)))
}

#[tokio::test]
async fn an_admitted_chat_is_known_once_whether_or_not_another_source_sees_it() {
    use SessionInventoryAnswer::{AtLeast, Complete};
    let target = "admitted-chat".parse().unwrap();
    for (codex, managed, admitted, expected) in [
        // A directly opened Cursor chat: only its credential knows it.
        (
            Complete(0),
            Complete(0),
            Complete(1),
            RecipientSessionAnswer::KnownOnce,
        ),
        // A Codex CLI chat seen in the thread store and admitted is still one chat.
        (
            Complete(1),
            Complete(0),
            Complete(1),
            RecipientSessionAnswer::KnownOnce,
        ),
        // Managed providers still starting cannot hide a second admitted chat.
        (
            Complete(0),
            AtLeast(0),
            Complete(1),
            RecipientSessionAnswer::KnownOnce,
        ),
        // Two sightings stay ambiguous.
        (
            Complete(2),
            Complete(0),
            Complete(1),
            RecipientSessionAnswer::AmbiguousSession,
        ),
        // Never admitted and unknown everywhere.
        (
            Complete(0),
            Complete(0),
            Complete(0),
            RecipientSessionAnswer::UnknownSession,
        ),
        // An unreadable credential store proves nothing.
        (
            Complete(0),
            Complete(0),
            AtLeast(0),
            RecipientSessionAnswer::CouldNotTell,
        ),
        (
            Complete(1),
            Complete(0),
            AtLeast(0),
            RecipientSessionAnswer::CouldNotTell,
        ),
    ] {
        let answer = admitted_directory(codex, managed, admitted)
            .query_recipient_session(&target)
            .await;
        assert_eq!(answer, expected, "{codex:?} {managed:?} {admitted:?}");
    }
}

#[hegel::test(test_cases = 300)]
fn an_admitted_credential_counts_once_and_only_fills_a_gap(case: hegel::TestCase) {
    let draw = |case: &hegel::TestCase| {
        observation(
            case.draw(gs::integers::<usize>().max_value(3)),
            case.draw(gs::booleans()),
        )
    };
    let sighted = draw(&case);
    let admitted = draw(&case);

    let answer = resolve_recipient_parts([
        (SessionInventorySource::Independent, sighted),
        (SessionInventorySource::AdmittedInteractive, admitted),
    ]);

    let expected = match (sighted, admitted) {
        (sighted, SessionInventoryAnswer::Complete(0)) => combine_inventory_answers([sighted]),
        (sighted, SessionInventoryAnswer::AtLeast(0)) => {
            combine_inventory_answers([sighted, SessionInventoryAnswer::AtLeast(0)])
        }
        (SessionInventoryAnswer::Complete(2..) | SessionInventoryAnswer::AtLeast(2..), _) => {
            RecipientSessionAnswer::AmbiguousSession
        }
        _ => RecipientSessionAnswer::KnownOnce,
    };
    assert_eq!(answer, expected, "{sighted:?} {admitted:?}");
}

struct NativeLookup(Arc<tokio::sync::Notify>);

impl SessionInventory for NativeLookup {
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> super::InventoryRead<'a> {
        Box::pin(async {
            self.0.notify_one();
            SessionInventoryAnswer::Complete(1)
        })
    }
}

struct ClosedInventory(Arc<tokio::sync::Notify>);

impl SessionInventory for ClosedInventory {
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> super::InventoryRead<'a> {
        Box::pin(ready(SessionInventoryAnswer::Complete(1)))
    }

    fn saved_delivery<'a>(
        &'a self,
        _: &'a SessionId,
        _: super::DeliveryKind,
    ) -> super::SavedDeliveryRead<'a> {
        // Model the provider store held until the native list request starts.
        Box::pin(async {
            self.0.notified().await;
            super::SavedDelivery::Closed
        })
    }
}

#[test]
fn saved_close_beats_interactive_credentials_and_native_sightings() {
    for managed_closed in [false, true] {
        let native_started = Arc::new(tokio::sync::Notify::new());
        let closed: Arc<dyn SessionInventory> = Arc::new(ClosedInventory(native_started.clone()));
        let open: Arc<dyn SessionInventory> = Arc::new(FixedObservation(1));
        let (managed_providers, admitted) = if managed_closed {
            (closed, open)
        } else {
            (open, closed)
        };
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(NativeLookup(native_started)),
            managed_providers,
            claude_terminal: Arc::new(FixedObservation(1)),
            antigravity_cli: Arc::new(FixedObservation(1)),
        })
        .with_admitted_interactive_sessions(admitted);
        let target = "closed".parse().unwrap();
        let mut lookup = directory.query_recipient_session(&target);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(lookup.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(
            lookup.as_mut().poll(&mut cx),
            Poll::Ready(RecipientSessionAnswer::SessionClosed),
            "the native lookup must run while the saved answer is pending",
        );
    }
}
