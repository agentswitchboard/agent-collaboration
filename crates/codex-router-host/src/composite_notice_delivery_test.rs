#![forbid(unsafe_code)]
//! Precedence of notice handover across managed ACP, Codex app-server and Claude Code
//! peer, including a session id that a managed ACP owner and a terminal both claim.

use super::*;
use std::sync::Mutex;

use router_clock::RuntimeClock;

use switchboard_message_custody::handover::{NoticePreTakeRefusal, NoticeWriteOutcome};
use switchboard_message_custody::handover_notice::ClaimedNotice;

use crate::{
    ManagedAcpNoticeAdapter,
    claude_peer_notice_delivery::ClaudePeerNoticeAdapter,
    managed_owner_test_support::{LiveManagedOwner, MANAGED_SESSION},
    push_delivery_test_support::{
        MACHINE, PeerRegistry, RecordingPeerWriter, SESSION, claimed_notice, mail_target_for,
        manual_clock, supervisor_without_sessions,
    },
};

type Log = Arc<Mutex<Vec<&'static str>>>;

/// A harness tier that answers `ready` from a script and records who was asked and
/// whose run took the offer.
struct ScriptedTier {
    name: &'static str,
    answer: Result<(), NoticeDeferred>,
    asked: Log,
    offered: Log,
}

impl ManagedNoticePort for ScriptedTier {
    fn ready<'a>(
        &'a self,
        _target: &'a MailSessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        self.asked.lock().expect("asked lock").push(self.name);
        let answer = self.answer.map(|()| {
            Box::new(ScriptedRun {
                name: self.name,
                offered: self.offered.clone(),
            }) as Box<dyn ManagedNoticeRun>
        });
        Box::pin(async move { answer })
    }
}

struct ScriptedRun {
    name: &'static str,
    offered: Log,
}

impl ManagedNoticeRun for ScriptedRun {
    fn offer(self: Box<Self>, _notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome> {
        self.offered.lock().expect("offered lock").push(self.name);
        Box::pin(async {
            NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake)
        })
    }
}

struct Tiers {
    asked: Log,
    offered: Log,
}

impl Tiers {
    fn new() -> Self {
        Self {
            asked: Log::default(),
            offered: Log::default(),
        }
    }

    fn tier(&self, name: &'static str, answer: Result<(), NoticeDeferred>) -> Arc<ScriptedTier> {
        Arc::new(ScriptedTier {
            name,
            answer,
            asked: self.asked.clone(),
            offered: self.offered.clone(),
        })
    }

    fn asked(&self) -> Vec<&'static str> {
        self.asked.lock().expect("asked lock").clone()
    }

    fn offered(&self) -> Vec<&'static str> {
        self.offered.lock().expect("offered lock").clone()
    }
}

/// Asks the composite for a run, offers it a claim and returns the deferral if any.
async fn hand_over(
    port: &CompositeManagedNoticePort,
) -> Result<NoticeWriteOutcome, NoticeDeferred> {
    hand_over_to(port, SESSION).await
}

async fn hand_over_to(
    port: &CompositeManagedNoticePort,
    session: &str,
) -> Result<NoticeWriteOutcome, NoticeDeferred> {
    let clock = manual_clock();
    let target = mail_target_for(MACHINE, session);
    let (notice, _authority) = claimed_notice(&clock, target.clone());
    let run = port.ready(&target).await?;
    Ok(run.offer(notice).await)
}

struct Endpoint(Result<Option<switchboard_message_custody::handover_notice::HarnessKind>, ()>);

impl AdmittedEndpoint for Endpoint {
    fn endpoint<'a>(
        &'a self,
        _: &'a MailSessionRef,
    ) -> NoticeFuture<
        'a,
        Result<Option<switchboard_message_custody::handover_notice::HarnessKind>, ()>,
    > {
        Box::pin(std::future::ready(self.0.clone()))
    }
}

#[tokio::test]
async fn three_absent_routes_distinguish_closed_from_unreachable_and_unproved() {
    use switchboard_message_custody::handover_notice::HarnessKind;
    for (endpoint, expected) in [
        (Ok(Some(HarnessKind::Antigravity)), NoticeDeferred::NoWayIn),
        (Ok(Some(HarnessKind::Codex)), NoticeDeferred::NoWayIn),
        (Ok(Some(HarnessKind::Cursor)), NoticeDeferred::NoWayIn),
        (Ok(Some(HarnessKind::Claude)), NoticeDeferred::NotOpen),
        (Ok(None), NoticeDeferred::NotOpen),
        (Err(()), NoticeDeferred::UnprovedRecipient),
    ] {
        let registry = PeerRegistry::empty();
        let writer = RecordingPeerWriter::written();
        let tiers = Tiers::new();
        let port = CompositeManagedNoticePort::new(
            Some(tiers.tier("acp", Err(NoticeDeferred::NotOpen))),
            tiers.tier("codex", Err(NoticeDeferred::NotOpen)),
            Arc::new(ClaudePeerNoticeAdapter::new(
                registry.terminals(writer.clone(), manual_clock()),
            )),
        )
        .with_endpoints(Arc::new(Endpoint(endpoint)));
        assert_eq!(hand_over(&port).await, Err(expected));
        assert!(writer.writes().is_empty());
    }
}

#[tokio::test]
async fn the_first_harness_that_does_not_answer_not_open_owns_the_notice() {
    use NoticeDeferred::{NotOpen, RunChanged, UnprovedRecipient, WaitingForSession};
    for (acp, codex, claude, asked, owner) in [
        (Ok(()), Ok(()), Ok(()), vec!["acp"], Ok("acp")),
        (
            Err(WaitingForSession),
            Ok(()),
            Ok(()),
            vec!["acp"],
            Err(WaitingForSession),
        ),
        (
            Err(UnprovedRecipient),
            Ok(()),
            Ok(()),
            vec!["acp"],
            Err(UnprovedRecipient),
        ),
        (
            Err(NotOpen),
            Ok(()),
            Ok(()),
            vec!["acp", "codex"],
            Ok("codex"),
        ),
        (
            Err(NotOpen),
            Err(RunChanged),
            Ok(()),
            vec!["acp", "codex"],
            Err(RunChanged),
        ),
        (
            Err(NotOpen),
            Err(NotOpen),
            Ok(()),
            vec!["acp", "codex", "claude"],
            Ok("claude"),
        ),
        (
            Err(NotOpen),
            Err(NotOpen),
            Err(NotOpen),
            vec!["acp", "codex", "claude"],
            Err(NotOpen),
        ),
    ] {
        // Arrange
        let tiers = Tiers::new();
        let port = CompositeManagedNoticePort::new(
            Some(tiers.tier("acp", acp)),
            tiers.tier("codex", codex),
            tiers.tier("claude", claude),
        );
        // Act
        let result = hand_over(&port).await;
        // Assert: later harnesses are never asked once one answers for the session.
        assert_eq!(tiers.asked(), asked);
        match owner {
            Ok(name) => {
                assert!(result.is_ok());
                assert_eq!(tiers.offered(), vec![name]);
            }
            Err(deferred) => {
                assert_eq!(result, Err(deferred));
                assert!(tiers.offered().is_empty());
            }
        }
    }
}

#[tokio::test]
async fn without_managed_providers_codex_is_asked_first_and_then_the_terminal() {
    let tiers = Tiers::new();
    let port = CompositeManagedNoticePort::new(
        None,
        tiers.tier("codex", Err(NoticeDeferred::NotOpen)),
        tiers.tier("claude", Ok(())),
    );
    assert!(hand_over(&port).await.is_ok());
    assert_eq!(tiers.asked(), vec!["codex", "claude"]);
    assert_eq!(tiers.offered(), vec!["claude"]);
}

/// The overlap: a managed ACP session id also has a writable `~/.claude/sessions` record.
/// The real managed adapter answers for its live owner, busy or cancelling, so neither
/// Codex nor the terminal is asked and the provider receives no second prompt.
#[tokio::test]
async fn a_live_managed_owner_keeps_its_notice_from_its_writable_terminal_record() {
    let registry = PeerRegistry::writable_for(MANAGED_SESSION);
    for (owner, expected) in [
        (
            LiveManagedOwner::busy().await,
            Ok(NoticeWriteOutcome::DefinitelyNotWritten(
                NoticePreTakeRefusal::CannotSteer,
            )),
        ),
        (
            LiveManagedOwner::cancelling().await,
            Err(NoticeDeferred::WaitingForSession),
        ),
    ] {
        // Arrange: the real managed adapter, a recording Codex tier, the real terminal.
        let turn = owner.turn();
        let writer = RecordingPeerWriter::written_to(MANAGED_SESSION);
        let tiers = Tiers::new();
        let port = CompositeManagedNoticePort::new(
            Some(Arc::new(ManagedAcpNoticeAdapter::new(
                owner.supervisor.clone(),
                MACHINE.parse().expect("machine"),
            ))),
            tiers.tier("codex", Ok(())),
            Arc::new(ClaudePeerNoticeAdapter::new(
                registry.terminals(writer.clone(), manual_clock()),
            )),
        );
        // Act
        let result = hand_over_to(&port, MANAGED_SESSION).await;
        // Assert
        assert_eq!(result, expected);
        assert!(tiers.asked().is_empty());
        assert!(writer.writes().is_empty());
        assert_eq!(owner.wire_prompts(), 1);
        assert_eq!(owner.turn(), turn);
        owner.shutdown().await;
    }
}

#[tokio::test]
async fn a_supervisor_without_the_session_lets_the_notice_reach_the_open_terminal() {
    // Arrange: real managed ACP adapter (no owner), scripted Codex not running, real
    // terminal adapter over a writable registry record.
    let (_store, supervisor) = supervisor_without_sessions().await;
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    let tiers = Tiers::new();
    let port = CompositeManagedNoticePort::new(
        Some(Arc::new(ManagedAcpNoticeAdapter::new(
            supervisor,
            MACHINE.parse().expect("machine"),
        ))),
        tiers.tier("codex", Err(NoticeDeferred::NotOpen)),
        Arc::new(ClaudePeerNoticeAdapter::new(
            registry.terminals(writer.clone(), manual_clock()),
        )),
    );
    // Act
    let result = hand_over(&port).await;
    // Assert
    assert_eq!(
        result,
        Ok(NoticeWriteOutcome::Written {
            taken_at: manual_clock().utc_now()
        })
    );
    assert_eq!(tiers.asked(), vec!["codex"]);
    assert_eq!(
        writer.writes(),
        vec!["You have 1 new message. Read them with message_inbox.".to_owned()]
    );
}

#[tokio::test]
async fn saved_program_routes_only_to_its_own_awake_harness_and_skips_unreadable_claude() {
    use switchboard_credentials_store::StoredCredentialHarness;
    use switchboard_message_custody::handover_notice::HarnessKind;

    let unreadable_claude = PeerRegistry::unreadable_live();
    let writer = RecordingPeerWriter::written();
    for (program, endpoint, expected_asked, expected_result) in [
        (
            Ok(Some(StoredCredentialHarness::Antigravity)),
            Ok(None),
            vec!["acp"],
            Err(NoticeDeferred::NotOpen),
        ),
        (
            Ok(Some(StoredCredentialHarness::Cursor)),
            Ok(Some(HarnessKind::Cursor)),
            vec!["acp"],
            Err(NoticeDeferred::NoWayIn),
        ),
        (
            Ok(Some(StoredCredentialHarness::Codex)),
            Ok(Some(HarnessKind::Codex)),
            vec!["acp", "codex"],
            Err(NoticeDeferred::NoWayIn),
        ),
        (
            Ok(Some(StoredCredentialHarness::Claude)),
            Ok(Some(HarnessKind::Claude)),
            vec!["acp"],
            Err(NoticeDeferred::UnprovedRecipient),
        ),
        (
            Ok(None),
            Ok(None),
            vec!["acp", "codex"],
            Err(NoticeDeferred::UnprovedRecipient),
        ),
        (
            Err(crate::saved_session_program::SavedProgramLookupError::StoreUnreadable),
            Ok(None),
            vec!["acp", "codex"],
            Err(NoticeDeferred::UnprovedRecipient),
        ),
        (
            Err(crate::saved_session_program::SavedProgramLookupError::CorruptRow),
            Ok(None),
            vec!["acp", "codex"],
            Err(NoticeDeferred::UnprovedRecipient),
        ),
    ] {
        let tiers = Tiers::new();
        let port = CompositeManagedNoticePort::new(
            Some(tiers.tier("acp", Err(NoticeDeferred::NotOpen))),
            tiers.tier("codex", Err(NoticeDeferred::NotOpen)),
            Arc::new(ClaudePeerNoticeAdapter::new(
                unreadable_claude.terminals(writer.clone(), manual_clock()),
            )),
        )
        .with_saved_program(Arc::new(move |_| {
            let answer = program;
            Box::pin(std::future::ready(answer))
        }))
        .with_endpoints(Arc::new(Endpoint(endpoint)));
        assert_eq!(
            hand_over(&port).await,
            expected_result,
            "program={program:?}"
        );
        assert_eq!(tiers.asked(), expected_asked, "program={program:?}");
    }
    assert!(writer.writes().is_empty());
}

#[derive(Default, Clone)]
struct CapturedLog(Arc<Mutex<Vec<(tracing::Level, String)>>>);

struct LogFields(String);

impl tracing::field::Visit for LogFields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(&mut self.0, "{}={value:?} ", field.name());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CapturedLog {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = LogFields(String::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.0));
    }
}

#[tokio::test]
async fn unreadable_saved_program_falls_back_to_codex_then_claude_and_logs_transitions_once() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tracing_subscriber::layer::SubscriberExt;

    let captured = CapturedLog::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let broken = Arc::new(AtomicBool::new(true));
    let lookup_broken = |flag: Arc<AtomicBool>| -> SavedProgramLookup {
        Arc::new(move |_: MailSessionRef| {
            let answer = if flag.load(Ordering::Acquire) {
                Err(crate::saved_session_program::SavedProgramLookupError::StoreUnreadable)
            } else {
                Ok(None)
            };
            Box::pin(std::future::ready(answer))
        })
    };

    // 1. Store unreadable -> running Codex thread still gets its notice.
    let codex_tiers = Tiers::new();
    let codex_port = CompositeManagedNoticePort::new(
        Some(codex_tiers.tier("acp", Err(NoticeDeferred::NotOpen))),
        codex_tiers.tier("codex", Ok(())),
        codex_tiers.tier("claude", Ok(())),
    )
    .with_saved_program(lookup_broken(broken.clone()));
    assert!(hand_over(&codex_port).await.is_ok());
    assert_eq!(codex_tiers.asked(), vec!["acp", "codex"]);
    assert_eq!(codex_tiers.offered(), vec!["codex"]);

    // 2. Store unreadable -> live Claude Code terminal still gets its notice (and repeated
    //    failures log once, then recovery logs once).
    let registry = PeerRegistry::writable();
    let writer = RecordingPeerWriter::written();
    let claude_tiers = Tiers::new();
    let claude_port = CompositeManagedNoticePort::new(
        Some(claude_tiers.tier("acp", Err(NoticeDeferred::NotOpen))),
        claude_tiers.tier("codex", Err(NoticeDeferred::NotOpen)),
        Arc::new(ClaudePeerNoticeAdapter::new(
            registry.terminals(writer.clone(), manual_clock()),
        )),
    )
    .with_saved_program(lookup_broken(broken.clone()));

    let before_claude = captured.0.lock().unwrap().len();
    for _ in 0..2 {
        assert_eq!(
            hand_over(&claude_port).await,
            Ok(NoticeWriteOutcome::Written {
                taken_at: manual_clock().utc_now()
            })
        );
    }
    assert_eq!(writer.writes().len(), 2);
    let after_fail = captured.0.lock().unwrap().clone();
    assert_eq!(after_fail.len(), before_claude + 1, "{after_fail:?}");
    assert_eq!(after_fail[before_claude].0, tracing::Level::WARN);
    assert!(
        after_fail[before_claude]
            .1
            .contains("program=\"saved_session_program\""),
        "{}",
        after_fail[before_claude].1
    );

    broken.store(false, Ordering::Release);
    for _ in 0..2 {
        assert!(hand_over(&claude_port).await.is_ok());
    }
    let after_recover = captured.0.lock().unwrap().clone();
    assert_eq!(after_recover.len(), before_claude + 2, "{after_recover:?}");
    assert_eq!(after_recover[before_claude + 1].0, tracing::Level::INFO);

    // 3. One corrupt row alternating with readable rows logs once without flapping.
    let corrupt_flag = Arc::new(AtomicBool::new(true));
    let corrupt_lookup: SavedProgramLookup = {
        let corrupt_flag = corrupt_flag.clone();
        Arc::new(move |_: MailSessionRef| {
            let answer = if corrupt_flag.load(Ordering::Acquire) {
                Err(crate::saved_session_program::SavedProgramLookupError::CorruptRow)
            } else {
                Ok(None)
            };
            Box::pin(std::future::ready(answer))
        })
    };
    let corrupt_tiers = Tiers::new();
    let corrupt_port = CompositeManagedNoticePort::new(
        Some(corrupt_tiers.tier("acp", Err(NoticeDeferred::NotOpen))),
        corrupt_tiers.tier("codex", Ok(())),
        corrupt_tiers.tier("claude", Ok(())),
    )
    .with_saved_program(corrupt_lookup);
    let before_corrupt = captured.0.lock().unwrap().len();
    for is_corrupt in [true, false, true, false, true] {
        corrupt_flag.store(is_corrupt, Ordering::Release);
        assert!(hand_over(&corrupt_port).await.is_ok());
    }
    let after_corrupt = captured.0.lock().unwrap().clone();
    assert_eq!(
        after_corrupt.len(),
        before_corrupt + 1,
        "one corrupt row beside good rows must log once without flapping: {after_corrupt:?}"
    );
    assert_eq!(after_corrupt[before_corrupt].0, tracing::Level::WARN);
    assert!(
        after_corrupt[before_corrupt]
            .1
            .contains("failure=\"corrupt_saved_program\""),
        "{}",
        after_corrupt[before_corrupt].1
    );
}
