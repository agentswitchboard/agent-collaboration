#![forbid(unsafe_code)]
//! Wake handover across managed ACP, Codex app-server and Claude Code peer: the guard is
//! checked once, the first harness that runs the session answers, and no other is asked.

use super::*;
use std::sync::Mutex;
use switchboard_message_custody::recipient_sessions::{RecipientSessionAnswer, SavedDeliveryRead};

use router_clock::RuntimeClock;

use switchboard_message_custody::wake_handover::MessageDelivery;

use crate::{
    claude_peer_notice_delivery::ClaudePeerWakeAdapter,
    managed_owner_test_support::{LiveManagedOwner, MANAGED_SESSION},
    push_delivery_test_support::{
        GENERATION, MACHINE, OTHER_MACHINE, PeerRegistry, RecordingPeerWriter, ScriptedProof,
        manual_clock, supervisor_without_sessions, wake_request, wake_request_for,
    },
};

type Log = Arc<Mutex<Vec<&'static str>>>;

struct ScriptedTier {
    name: &'static str,
    answer: WakeTierOutcome,
    asked: Log,
}

impl WakeDeliveryTier for ScriptedTier {
    fn offer_wake<'call>(
        &'call self,
        _request: &'call WakeDeliveryRequest,
    ) -> WakeTierFuture<'call> {
        self.asked.lock().expect("asked lock").push(self.name);
        let answer = self.answer;
        Box::pin(async move { answer })
    }
}

fn tier(asked: &Log, name: &'static str, answer: WakeTierOutcome) -> Arc<dyn WakeDeliveryTier> {
    Arc::new(ScriptedTier {
        name,
        answer,
        asked: asked.clone(),
    })
}

pub(crate) fn unrestricted_directory() -> Arc<dyn RecipientSessionDirectory> {
    Arc::new(SavedState(SavedDelivery::Unrestricted))
}

struct SavedState(SavedDelivery);
impl RecipientSessionDirectory for SavedState {
    fn query_recipient_session<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'a>> {
        panic!("a wake needs no harness inventory scan");
    }
    fn saved_delivery<'a>(
        &'a self,
        _: &'a workspace_ids::SessionId,
        _: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(std::future::ready(self.0))
    }
}

#[tokio::test]
async fn closed_or_unreadable_sessions_never_reach_a_wake_writer() {
    for guarded in [true, false] {
        for (state, expected) in [
            (
                SavedDelivery::Closed,
                WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed),
            ),
            (SavedDelivery::Unavailable, WakeHandoverOutcome::Deferred),
        ] {
            let log = Log::default();
            let port = CompositeWakeDeliveryPort::new(
                MACHINE.parse().unwrap(),
                Arc::new(ScriptedProof::Issued(GENERATION)),
                Arc::new(SavedState(state)),
                WakeDeliveryTiers {
                    managed_acp: Some(tier(&log, "acp", ACCEPTED)),
                    codex_app_server: tier(&log, "codex", ACCEPTED),
                    claude_peer: tier(&log, "claude", ACCEPTED),
                },
            );
            assert_eq!(
                port.deliver_wake(wake_request(MessageDelivery::Auto, guarded))
                    .await,
                Ok(expected)
            );
            assert!(asked(&log).is_empty());
        }
    }
}

pub(crate) async fn assert_saved_wake(
    directory: Arc<dyn RecipientSessionDirectory>,
    session: &str,
    archived: bool,
) {
    let log = Log::default();
    let port = CompositeWakeDeliveryPort::new(
        MACHINE.parse().unwrap(),
        Arc::new(ScriptedProof::None),
        directory,
        WakeDeliveryTiers {
            managed_acp: Some(tier(&log, "acp", ACCEPTED)),
            codex_app_server: tier(&log, "codex", ACCEPTED),
            claude_peer: tier(&log, "claude", ACCEPTED),
        },
    );
    let answer = port
        .deliver_wake(wake_request_for(session, MessageDelivery::Auto))
        .await;
    let expected = if archived {
        WakeHandoverOutcome::Refused(MessageRefusal::SessionClosed)
    } else {
        WakeHandoverOutcome::Deferred
    };
    assert_eq!(answer, Ok(expected));
    assert!(asked(&log).is_empty());
}

fn composite(proof: ScriptedProof, tiers: WakeDeliveryTiers) -> CompositeWakeDeliveryPort {
    CompositeWakeDeliveryPort::new(
        MACHINE.parse().expect("machine"),
        Arc::new(proof),
        unrestricted_directory(),
        tiers,
    )
}

fn asked(log: &Log) -> Vec<&'static str> {
    log.lock().expect("asked lock").clone()
}

const ACCEPTED: WakeTierOutcome = WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted {
    accepted_at: chrono::DateTime::UNIX_EPOCH,
}));
const BUSY: WakeTierOutcome = WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred));

#[tokio::test]
async fn guarded_wakes_require_the_current_central_session_and_distinguish_unavailability() {
    let machine = MACHINE.parse().expect("machine");
    let mut request = wake_request(MessageDelivery::Auto, true);
    let unknown = Err(WakeHandoverOutcome::Refused(MessageRefusal::UnknownSession));
    for (proof, expected) in [
        (ScriptedProof::Issued(GENERATION), Ok(())),
        (ScriptedProof::Issued(OTHER_MACHINE), unknown),
        (ScriptedProof::None, unknown),
        (
            ScriptedProof::Unavailable,
            Err(WakeHandoverOutcome::Deferred),
        ),
    ] {
        assert_eq!(check_generation(&machine, &proof, &request).await, expected);
    }
    request.generation_guard = None;
    assert_eq!(
        check_generation(&machine, &ScriptedProof::Unavailable, &request).await,
        Ok(())
    );
    assert_eq!(
        check_generation(
            &OTHER_MACHINE.parse().expect("machine"),
            &ScriptedProof::None,
            &request
        )
        .await,
        unknown
    );
}

#[tokio::test]
async fn a_stale_generation_guard_refuses_the_wake_before_any_harness_is_asked() {
    for delivery in [MessageDelivery::Auto, MessageDelivery::Steer] {
        let log = Log::default();
        let port = composite(
            ScriptedProof::Issued(OTHER_MACHINE),
            WakeDeliveryTiers {
                managed_acp: Some(tier(&log, "acp", WakeTierOutcome::NotMine)),
                codex_app_server: tier(&log, "codex", ACCEPTED),
                claude_peer: tier(&log, "claude", ACCEPTED),
            },
        );
        assert_eq!(
            port.deliver_wake(wake_request(delivery, true)).await,
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::UnknownSession))
        );
        assert!(asked(&log).is_empty());
    }
}

#[tokio::test]
async fn the_first_harness_that_runs_the_session_answers_for_the_wake() {
    use WakeTierOutcome::NotMine;
    let uncertain = WakeTierOutcome::Handled(Err(WakeHandoverUncertain));
    let accepted = Ok(WakeHandoverOutcome::Accepted {
        accepted_at: chrono::DateTime::UNIX_EPOCH,
    });
    let deferred = Ok(WakeHandoverOutcome::Deferred);
    for (acp, codex, claude, expected_asked, expected) in [
        (ACCEPTED, NotMine, ACCEPTED, vec!["acp"], accepted),
        (BUSY, ACCEPTED, ACCEPTED, vec!["acp"], deferred),
        (NotMine, ACCEPTED, ACCEPTED, vec!["acp", "codex"], accepted),
        (
            NotMine,
            uncertain,
            ACCEPTED,
            vec!["acp", "codex"],
            Err(WakeHandoverUncertain),
        ),
        (
            NotMine,
            NotMine,
            ACCEPTED,
            vec!["acp", "codex", "claude"],
            accepted,
        ),
        (
            NotMine,
            NotMine,
            NotMine,
            vec!["acp", "codex", "claude"],
            deferred,
        ),
    ] {
        let log = Log::default();
        let port = composite(
            ScriptedProof::Issued(GENERATION),
            WakeDeliveryTiers {
                managed_acp: Some(tier(&log, "acp", acp)),
                codex_app_server: tier(&log, "codex", codex),
                claude_peer: tier(&log, "claude", claude),
            },
        );
        assert_eq!(
            port.deliver_wake(wake_request(MessageDelivery::Auto, true))
                .await,
            expected
        );
        assert_eq!(asked(&log), expected_asked);
    }
}

#[tokio::test]
async fn without_managed_providers_codex_is_asked_first_and_then_the_terminal() {
    let log = Log::default();
    let port = composite(
        ScriptedProof::None,
        WakeDeliveryTiers {
            managed_acp: None,
            codex_app_server: tier(&log, "codex", WakeTierOutcome::NotMine),
            claude_peer: tier(&log, "claude", ACCEPTED),
        },
    );
    assert!(matches!(
        port.deliver_wake(wake_request(MessageDelivery::Steer, false))
            .await,
        Ok(WakeHandoverOutcome::Accepted { .. })
    ));
    assert_eq!(asked(&log), vec!["codex", "claude"]);
}

fn claude_tier(
    registry: &PeerRegistry,
    writer: Arc<RecordingPeerWriter>,
) -> Arc<ClaudePeerWakeAdapter> {
    Arc::new(ClaudePeerWakeAdapter::new(
        registry.terminals(writer, manual_clock()),
        "Build Mac".to_owned().try_into().expect("machine label"),
    ))
}

/// The overlap: a managed ACP session id also has a writable `~/.claude/sessions` record.
/// The real managed tier answers for its live owner, busy or cancelling, in every mode, so
/// neither Codex nor the terminal is asked and the provider receives no second prompt.
#[tokio::test]
async fn a_live_managed_owner_keeps_its_wake_from_its_writable_terminal_record() {
    let registry = PeerRegistry::writable_for(MANAGED_SESSION);
    let cannot_steer = Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer));
    let deferred = Ok(WakeHandoverOutcome::Deferred);
    for (owner, expectations) in [
        (
            LiveManagedOwner::busy().await,
            [
                (MessageDelivery::Auto, deferred),
                (MessageDelivery::Queue, deferred),
                (MessageDelivery::Steer, cannot_steer),
            ],
        ),
        (
            LiveManagedOwner::cancelling().await,
            [
                (MessageDelivery::Auto, deferred),
                (MessageDelivery::Queue, deferred),
                (MessageDelivery::Steer, deferred),
            ],
        ),
    ] {
        let turn = owner.turn();
        for (delivery, expected) in expectations {
            // Arrange: the real managed tier, a recording Codex tier, the real terminal.
            let writer = RecordingPeerWriter::written_to(MANAGED_SESSION);
            let log = Log::default();
            let port = composite(
                ScriptedProof::None,
                WakeDeliveryTiers {
                    managed_acp: Some(owner.supervisor.wake_delivery_tier(
                        MACHINE.parse().expect("machine"),
                        "Build Mac".to_owned().try_into().expect("machine label"),
                    )),
                    codex_app_server: tier(&log, "codex", ACCEPTED),
                    claude_peer: claude_tier(&registry, writer.clone()),
                },
            );
            // Act
            let outcome = port
                .deliver_wake(wake_request_for(MANAGED_SESSION, delivery))
                .await;
            // Assert
            assert_eq!(outcome, expected, "{delivery:?}");
            assert!(asked(&log).is_empty());
            assert!(writer.writes().is_empty());
            assert_eq!(owner.wire_prompts(), 1);
            assert_eq!(owner.turn(), turn);
        }
        owner.shutdown().await;
    }
}

#[tokio::test]
async fn a_supervisor_without_the_session_lets_the_wake_reach_the_open_terminal() {
    // Arrange: real managed ACP tier (no owner), scripted Codex not running, real
    // terminal tier over a writable registry record.
    let (_store, supervisor) = supervisor_without_sessions().await;
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    let log = Log::default();
    let port = composite(
        ScriptedProof::Issued(GENERATION),
        WakeDeliveryTiers {
            managed_acp: Some(supervisor.wake_delivery_tier(
                MACHINE.parse().expect("machine"),
                "Build Mac".to_owned().try_into().expect("machine label"),
            )),
            codex_app_server: tier(&log, "codex", WakeTierOutcome::NotMine),
            claude_peer: claude_tier(&registry, writer.clone()),
        },
    );
    // Act
    let outcome = port
        .deliver_wake(wake_request(MessageDelivery::Steer, true))
        .await;
    // Assert
    assert_eq!(
        outcome,
        Ok(WakeHandoverOutcome::Accepted {
            accepted_at: manual_clock().utc_now()
        })
    );
    assert_eq!(asked(&log), vec!["codex"]);
    assert_eq!(writer.writes().len(), 1);
}

#[tokio::test]
async fn rex_hint_requires_current_generation_and_three_nonowners() {
    use switchboard_message_custody::fallback_nudge::{
        FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
    };
    struct Sink(tokio::sync::mpsc::Sender<WaitingFallbackBatch>);
    impl FallbackNudgePort for Sink {
        fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
            self.0.try_send(batch).unwrap();
        }
        fn notify_inbox_read(&self, _: &workspace_ids::SessionRef, _: &[workspace_ids::MessageId]) {
        }
        fn notify_approvals_observed(
            &self,
            _: &workspace_ids::SessionRef,
            _: &[workspace_ids::ApprovalRequestId],
        ) {
        }
    }
    for (generation, claude, expect_hint) in [
        (GENERATION, WakeTierOutcome::NotMine, true),
        (OTHER_MACHINE, WakeTierOutcome::NotMine, false),
        (GENERATION, BUSY, false),
    ] {
        let log = Log::default();
        let (send, mut recv) = tokio::sync::mpsc::channel(1);
        let adapter = composite(
            ScriptedProof::Issued(generation),
            WakeDeliveryTiers {
                managed_acp: None,
                codex_app_server: tier(&log, "codex", WakeTierOutcome::NotMine),
                claude_peer: tier(&log, "claude", claude),
            },
        )
        .with_fallback(Some(Arc::new(Sink(send))));
        let request = wake_request(MessageDelivery::Auto, true);
        let expected = WaitingFallbackBatch {
            target: request.target.clone(),
            payload: WaitingFallbackPayload::Wake {
                message_ids: vec![request.message_id.clone()],
            },
        };
        let answer = adapter.deliver_wake(request).await.unwrap();
        if expect_hint {
            assert_eq!(answer, WakeHandoverOutcome::Deferred);
        }
        assert_eq!(recv.try_recv().ok(), expect_hint.then_some(expected));
    }
}

#[tokio::test]
async fn saved_program_routes_wake_only_to_its_own_awake_harness_and_skips_unreadable_claude() {
    use switchboard_credentials_store::StoredCredentialHarness;
    use switchboard_message_custody::fallback_nudge::{
        FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
    };

    struct Sink(tokio::sync::mpsc::Sender<WaitingFallbackBatch>);
    impl FallbackNudgePort for Sink {
        fn enqueue_waiting(&self, batch: WaitingFallbackBatch) {
            self.0.try_send(batch).unwrap();
        }
        fn notify_inbox_read(&self, _: &workspace_ids::SessionRef, _: &[workspace_ids::MessageId]) {
        }
        fn notify_approvals_observed(
            &self,
            _: &workspace_ids::SessionRef,
            _: &[workspace_ids::ApprovalRequestId],
        ) {
        }
    }

    use crate::saved_session_program::SavedProgramLookupError as E;
    use StoredCredentialHarness as H;

    let unreadable_claude = PeerRegistry::unreadable_live();
    let writer = RecordingPeerWriter::written();
    for (program, expected_asked, expect_rex) in [
        (Ok(Some(H::Antigravity)), vec!["acp"], true),
        (Ok(Some(H::Cursor)), vec!["acp"], true),
        (Ok(Some(H::Codex)), vec!["acp", "codex"], true),
        (Ok(Some(H::Claude)), vec!["acp"], false),
        (Ok(None), vec!["acp", "codex"], false),
        (Err(E::StoreUnreadable), vec!["acp", "codex"], false),
        (Err(E::CorruptRow), vec!["acp", "codex"], false),
    ] {
        let log = Log::default();
        let (send, mut recv) = tokio::sync::mpsc::channel(1);
        let port = composite(
            ScriptedProof::Issued(GENERATION),
            WakeDeliveryTiers {
                managed_acp: Some(tier(&log, "acp", WakeTierOutcome::NotMine)),
                codex_app_server: tier(&log, "codex", WakeTierOutcome::NotMine),
                claude_peer: claude_tier(&unreadable_claude, writer.clone()),
            },
        )
        .with_saved_program(Arc::new(move |_| {
            let answer = program;
            Box::pin(std::future::ready(answer))
        }))
        .with_fallback(Some(Arc::new(Sink(send))));

        let request = wake_request(MessageDelivery::Auto, true);
        let expected_batch = WaitingFallbackBatch {
            target: request.target.clone(),
            payload: WaitingFallbackPayload::Wake {
                message_ids: vec![request.message_id.clone()],
            },
        };
        assert_eq!(
            port.deliver_wake(request).await,
            Ok(WakeHandoverOutcome::Deferred),
            "program={program:?}"
        );
        assert_eq!(asked(&log), expected_asked, "program={program:?}");
        assert_eq!(
            recv.try_recv().ok(),
            expect_rex.then_some(expected_batch),
            "program={program:?}"
        );
    }
    assert!(writer.writes().is_empty());
}

#[derive(Default, Clone)]
struct CapturedWakeLog(Arc<Mutex<Vec<(tracing::Level, String)>>>);

struct WakeLogFields(String);

impl tracing::field::Visit for WakeLogFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(&mut self.0, "{}={value:?} ", field.name());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CapturedWakeLog {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = WakeLogFields(String::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.0));
    }
}

#[tokio::test]
async fn unreadable_saved_program_falls_back_to_codex_then_claude_for_wakes_and_logs_transitions_once()
 {
    use crate::saved_session_program::SavedProgramLookupError;
    use std::sync::atomic::{AtomicU8, Ordering};
    use tracing_subscriber::layer::SubscriberExt;

    let captured = CapturedWakeLog::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    // 0 = Ok(None), 1 = StoreUnreadable, 2 = CorruptRow
    let mode = Arc::new(AtomicU8::new(1));
    let lookup_mode = |state: Arc<AtomicU8>| -> SavedProgramLookup {
        Arc::new(move |_: workspace_ids::SessionRef| {
            let answer = match state.load(Ordering::Acquire) {
                1 => Err(SavedProgramLookupError::StoreUnreadable),
                2 => Err(SavedProgramLookupError::CorruptRow),
                _ => Ok(None),
            };
            Box::pin(std::future::ready(answer))
        })
    };

    // 1. Store unreadable -> running Codex thread still gets its wake.
    let codex_log = Log::default();
    let codex_port = composite(
        ScriptedProof::Issued(GENERATION),
        WakeDeliveryTiers {
            managed_acp: Some(tier(&codex_log, "acp", WakeTierOutcome::NotMine)),
            codex_app_server: tier(&codex_log, "codex", ACCEPTED),
            claude_peer: tier(&codex_log, "claude", ACCEPTED),
        },
    )
    .with_saved_program(lookup_mode(mode.clone()));
    assert!(matches!(
        codex_port
            .deliver_wake(wake_request(MessageDelivery::Auto, true))
            .await,
        Ok(WakeHandoverOutcome::Accepted { .. })
    ));
    assert_eq!(asked(&codex_log), vec!["acp", "codex"]);

    // 2. Store unreadable -> live Claude Code terminal still gets its wake (logs once on
    //    failure, once on recovery; corrupt row alternating with good rows logs once).
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    let claude_log = Log::default();
    let claude_port = composite(
        ScriptedProof::Issued(GENERATION),
        WakeDeliveryTiers {
            managed_acp: Some(tier(&claude_log, "acp", WakeTierOutcome::NotMine)),
            codex_app_server: tier(&claude_log, "codex", WakeTierOutcome::NotMine),
            claude_peer: claude_tier(&registry, writer.clone()),
        },
    )
    .with_saved_program(lookup_mode(mode.clone()));

    let base = captured.0.lock().unwrap().len();
    for _ in 0..2 {
        assert_eq!(
            claude_port
                .deliver_wake(wake_request(MessageDelivery::Auto, true))
                .await,
            Ok(WakeHandoverOutcome::Accepted {
                accepted_at: manual_clock().utc_now()
            })
        );
    }
    assert_eq!(writer.writes().len(), 2);
    mode.store(0, Ordering::Release);
    for _ in 0..2 {
        assert!(
            claude_port
                .deliver_wake(wake_request(MessageDelivery::Auto, true))
                .await
                .is_ok()
        );
    }
    for next_mode in [2u8, 0, 2, 0] {
        mode.store(next_mode, Ordering::Release);
        assert!(
            claude_port
                .deliver_wake(wake_request(MessageDelivery::Auto, true))
                .await
                .is_ok()
        );
    }
    let events = captured.0.lock().unwrap().clone();
    assert_eq!(events.len(), base + 3, "{events:?}");
    assert_eq!(events[base].0, tracing::Level::WARN);
    assert!(events[base].1.contains("saved_program_unreadable"));
    assert_eq!(events[base + 1].0, tracing::Level::INFO);
    assert_eq!(events[base + 2].0, tracing::Level::WARN);
    assert!(events[base + 2].1.contains("corrupt_saved_program"));
}
