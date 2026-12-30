//! Directory timeout logging tests (T-0295 Change 3, Finding 1):
//! Only a real lookup deadline expiry invokes `on_timeout` and logs `"no_answer_in_time"`.
//! A closed session after a good lookup, two matches found early, a dropped caller, and
//! closed sessions alternating with an unreadable Claude record emit zero false warnings.

use super::{
    AntigravityCliSessionInventory, ClaudeCodeSessionRegistry, ClaudeTerminalSessionInventory,
    CodexSessionInventory, CombinedRecipientSessionDirectory, IgnoreCustodyEvents,
    NativeGenerationGate, ProviderOperationStore, RecipientSessionAnswer,
    RecipientSessionDirectory, RecipientSessionSources, SessionId, SessionInventory,
    UnmaterializedThreadHolder, managed_inventory, provider_record_for_session, session_id,
    terminal_inventory,
};
use router_clock::{ManualClock, RuntimeClock as _};
use std::{
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_message_custody::recipient_sessions::{
    InventoryRead, SessionInventoryAnswer, SessionInventoryPart, SessionInventorySource,
};
use switchboard_session_store_contracts::SessionDesiredState;
use tokio::sync::Mutex;
use tracing_subscriber::layer::SubscriberExt;

#[derive(Default, Clone)]
struct CapturedEvents(Arc<StdMutex<Vec<(tracing::Level, String)>>>);

struct FieldText(String);

impl tracing::field::Visit for FieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(&mut self.0, "{}={value:?} ", field.name());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CapturedEvents {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = FieldText(String::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.0));
    }
}

struct AlwaysFound;
impl SessionInventory for AlwaysFound {
    fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
        Box::pin(std::future::ready(SessionInventoryAnswer::Complete(1)))
    }
}

struct AlwaysEmpty;
impl SessionInventory for AlwaysEmpty {
    fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
        Box::pin(std::future::ready(SessionInventoryAnswer::Complete(0)))
    }
}

struct PendingWithTimeoutCounter(Arc<AtomicUsize>);
impl SessionInventory for PendingWithTimeoutCounter {
    fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
        Box::pin(std::future::pending())
    }

    fn lookup_parts<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
        _: Option<router_clock::ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        let counter = Arc::clone(&self.0);
        vec![SessionInventoryPart {
            source: SessionInventorySource::AntigravityCli,
            observed: SessionInventoryAnswer::AtLeast(0),
            read: Box::pin(std::future::pending()),
            on_timeout: Some(Box::new(move || {
                counter.fetch_add(1, Ordering::AcqRel);
            })),
        }]
    }
}

#[tokio::test]
async fn closed_session_after_good_lookup_writes_no_warning() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    let open_id = session_id("open-non-uuid-session");
    let closed_id = session_id("closed-non-uuid-session");
    let template = managed_inventory(None);
    let open_record = provider_record_for_session(&template, 0, root.path(), &open_id);
    let closed_record = provider_record_for_session(&template, 0, root.path(), &closed_id);
    {
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        store.record_session(&open_record).await.unwrap();
        store.record_session(&closed_record).await.unwrap();
        assert!(
            store
                .set_session_desired_state(
                    &closed_record.target,
                    SessionDesiredState::Closed {
                        closed_at_ms: closed_record.updated_at_ms
                    },
                    closed_record.updated_at_ms,
                )
                .await
                .unwrap()
        );
    }
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&path).await.unwrap(),
    ));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(CodexSessionInventory::new(
            collaboration_runtime::NativeControlBackend::shared_for_test(
                root.path(),
                NativeGenerationGate::default(),
            ),
            Arc::new(UnmaterializedThreadHolder::new()),
        )),
        managed_providers: Arc::new(managed_inventory(Some(store))),
        claude_terminal: Arc::new(terminal_inventory(root.path())),
        antigravity_cli: Arc::new(AntigravityCliSessionInventory::new(
            root.path().join("antigravity-conversations"),
        )),
    });
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let deadline = clock.monotonic_now().after(Duration::from_secs(10));

    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    assert_eq!(
        directory.query_until(&open_id, &clock, deadline).await,
        RecipientSessionAnswer::KnownOnce
    );
    assert_eq!(
        directory.query_until(&closed_id, &clock, deadline).await,
        RecipientSessionAnswer::SessionClosed
    );
    assert_eq!(
        directory.query_until(&open_id, &clock, deadline).await,
        RecipientSessionAnswer::KnownOnce
    );

    let events = captured.0.lock().unwrap().clone();
    assert!(
        events.is_empty(),
        "closed session lookup after a good lookup must emit zero warnings: {events:?}"
    );
}

#[tokio::test]
async fn two_matches_found_early_and_dropped_caller_write_no_warning() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&path).await.unwrap(),
    ));
    let managed = Arc::new(managed_inventory(Some(store.clone())));
    let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap());
    let target = session_id("019f0000-0000-7000-8000-00000000a001");

    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    // 1. Two matches found early (AmbiguousSession) while a third list is still pending.
    let timeout_calls = Arc::new(AtomicUsize::new(0));
    let ambiguous_dir = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(AlwaysFound),
        managed_providers: managed.clone(),
        claude_terminal: Arc::new(AlwaysFound),
        antigravity_cli: Arc::new(PendingWithTimeoutCounter(Arc::clone(&timeout_calls))),
    });
    {
        let deadline = clock.monotonic_now().after(Duration::from_secs(10));
        assert_eq!(
            ambiguous_dir.query_until(&target, &clock, deadline).await,
            RecipientSessionAnswer::AmbiguousSession
        );
    }

    // 2. Caller goes away (drops lookup future) while managed store is held and a list is pending.
    let pending_dir = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(AlwaysEmpty),
        managed_providers: managed,
        claude_terminal: Arc::new(AlwaysEmpty),
        antigravity_cli: Arc::new(PendingWithTimeoutCounter(Arc::clone(&timeout_calls))),
    });
    {
        let _held = store.lock().await;
        let deadline = clock.monotonic_now().after(Duration::from_secs(10));
        let mut lookup = pending_dir.query_until(&target, &clock, deadline);
        tokio::select! {
            biased;
            _ = &mut lookup => panic!("lookup should still be waiting on held store lock"),
            () = tokio::task::yield_now() => {}
        }
        drop(lookup);
    }

    assert_eq!(
        timeout_calls.load(Ordering::Acquire),
        0,
        "on_timeout must not fire on early AmbiguousSession or dropped caller"
    );

    let events = captured.0.lock().unwrap().clone();
    assert!(
        events.is_empty(),
        "early AmbiguousSession and dropped caller must emit zero warnings: {events:?}"
    );
}

#[tokio::test]
async fn unreadable_claude_record_and_closed_sessions_in_turn_logs_only_once() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("provider-operations.sqlite");
    let open_id = session_id("open-managed-claude");
    let closed_id = session_id("closed-managed-claude");
    let template = managed_inventory(None);
    let open_record = provider_record_for_session(&template, 0, root.path(), &open_id);
    let closed_record = provider_record_for_session(&template, 0, root.path(), &closed_id);
    {
        let mut store = ProviderOperationStore::open(&path).await.unwrap();
        store.record_session(&open_record).await.unwrap();
        store.record_session(&closed_record).await.unwrap();
        assert!(
            store
                .set_session_desired_state(
                    &closed_record.target,
                    SessionDesiredState::Closed {
                        closed_at_ms: closed_record.updated_at_ms
                    },
                    closed_record.updated_at_ms,
                )
                .await
                .unwrap()
        );
    }
    let registry_dir = root.path().join("claude-peers");
    std::fs::create_dir_all(&registry_dir).unwrap();
    std::fs::write(
        registry_dir.join(format!("{}.json", std::process::id())),
        "{unreadable",
    )
    .unwrap();
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&path).await.unwrap(),
    ));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: Arc::new(CodexSessionInventory::new(
            collaboration_runtime::NativeControlBackend::shared_for_test(
                root.path(),
                NativeGenerationGate::default(),
            ),
            Arc::new(UnmaterializedThreadHolder::new()),
        )),
        managed_providers: Arc::new(managed_inventory(Some(store))),
        claude_terminal: Arc::new(ClaudeTerminalSessionInventory::new(
            Arc::new(ClaudeCodeSessionRegistry::new(registry_dir)),
            clock.clone(),
            Arc::new(IgnoreCustodyEvents),
        )),
        antigravity_cli: Arc::new(AntigravityCliSessionInventory::new(
            root.path().join("antigravity-conversations"),
        )),
    });

    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let deadline = clock.monotonic_now().after(Duration::from_secs(10));
    for (id, expected) in [
        (&open_id, RecipientSessionAnswer::KnownOnce),
        (&closed_id, RecipientSessionAnswer::SessionClosed),
        (&open_id, RecipientSessionAnswer::KnownOnce),
        (&closed_id, RecipientSessionAnswer::SessionClosed),
        (&open_id, RecipientSessionAnswer::KnownOnce),
    ] {
        assert_eq!(
            directory.query_until(id, clock.as_ref(), deadline).await,
            expected
        );
    }

    let events = captured.0.lock().unwrap().clone();
    assert_eq!(
        events.len(),
        1,
        "unreadable Claude record alternating with closed sessions must log once without flapping: {events:?}"
    );
    assert_eq!(events[0].0, tracing::Level::WARN);
    assert!(
        events[0].1.contains("program=\"claude_terminal\""),
        "{}",
        events[0].1
    );
    assert!(
        events[0].1.contains("failure=\"registry_unreadable\""),
        "{}",
        events[0].1
    );
}
