use super::{
    CombinedRecipientSessionDirectory, FixedObservation, RecipientSessionAnswer,
    RecipientSessionDirectory, RecipientSessionSources, SessionInventory, SessionInventoryAnswer,
    SessionInventorySource, combine_inventory_answers, observation, resolve_recipient_parts,
};
use hegel::generators as gs;
use std::{
    future::ready,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use workspace_ids::SessionId;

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
        // T-0295: one proved sighting is known even when the paired source is unreadable.
        (AtLeast(0), Complete(1), Complete(0), KnownOnce),
        (AtLeast(0), Complete(1), Complete(1), AmbiguousSession),
        (Complete(1), AtLeast(0), Complete(0), KnownOnce),
        // T-0295 point 3: unreadable managed beside 2 local sightings stays CouldNotTell.
        (AtLeast(0), Complete(2), Complete(0), CouldNotTell),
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
    ) -> super::super::InventoryRead<'lookup> {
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
        // An unreadable credential store proves nothing on its own, and does not refuse
        // a session already proved once in another authority (T-0295).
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
            RecipientSessionAnswer::KnownOnce,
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
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> super::super::InventoryRead<'a> {
        Box::pin(async {
            self.0.notify_one();
            SessionInventoryAnswer::Complete(1)
        })
    }
}

struct ClosedInventory(Arc<tokio::sync::Notify>);

impl SessionInventory for ClosedInventory {
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> super::super::InventoryRead<'a> {
        Box::pin(ready(SessionInventoryAnswer::Complete(1)))
    }

    fn saved_delivery<'a>(
        &'a self,
        _: &'a SessionId,
        _: super::super::DeliveryKind,
    ) -> super::super::SavedDeliveryRead<'a> {
        // Model the provider store held until the native list request starts.
        Box::pin(async {
            self.0.notified().await;
            super::super::SavedDelivery::Closed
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

struct UnavailableSavedInventory;

impl SessionInventory for UnavailableSavedInventory {
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> super::super::InventoryRead<'a> {
        Box::pin(ready(SessionInventoryAnswer::Complete(1)))
    }

    fn saved_delivery<'a>(
        &'a self,
        _: &'a SessionId,
        _: super::super::DeliveryKind,
    ) -> super::super::SavedDeliveryRead<'a> {
        Box::pin(ready(super::super::SavedDelivery::Unavailable))
    }
}

#[tokio::test]
async fn unavailable_saved_state_stays_could_not_tell_even_with_one_proved_match() {
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(FixedObservation(0)),
        managed_providers: Arc::new(UnavailableSavedInventory),
        claude_terminal: Arc::new(FixedObservation(0)),
        antigravity_cli: Arc::new(FixedObservation(0)),
    });
    assert_eq!(
        directory
            .query_recipient_session(&"saved-unavailable".parse().unwrap())
            .await,
        RecipientSessionAnswer::CouldNotTell
    );
}

#[test]
fn admitted_credential_resolves_local_duplicate_beside_unreadable_managed_as_known_once() {
    use SessionInventoryAnswer::{AtLeast, Complete};
    use SessionInventorySource::{AdmittedInteractive, ClaudeTerminal, Independent, ManagedClaude};
    assert_eq!(
        resolve_recipient_parts([
            (ManagedClaude, AtLeast(0)),
            (ClaudeTerminal, Complete(2)),
            (AdmittedInteractive, Complete(1)),
        ]),
        RecipientSessionAnswer::KnownOnce
    );
    assert_eq!(
        resolve_recipient_parts([
            (ManagedClaude, AtLeast(0)),
            (ClaudeTerminal, Complete(2)),
            (AdmittedInteractive, Complete(0)),
        ]),
        RecipientSessionAnswer::CouldNotTell
    );
    assert_eq!(
        resolve_recipient_parts([
            (ManagedClaude, AtLeast(0)),
            (ClaudeTerminal, Complete(2)),
            (Independent, Complete(1)),
            (AdmittedInteractive, Complete(1)),
        ]),
        RecipientSessionAnswer::AmbiguousSession
    );
}
