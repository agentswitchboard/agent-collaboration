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
    push_delivery_test_support::{
        MACHINE, PeerRegistry, RecordingPeerWriter, claimed_notice, mail_target, manual_clock,
        supervisor_without_sessions,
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
    let clock = manual_clock();
    let target = mail_target(MACHINE);
    let (notice, _authority) = claimed_notice(&clock, target.clone());
    let run = port.ready(&target).await?;
    Ok(run.offer(notice).await)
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

/// The overlap: a managed ACP Claude session also appears in `~/.claude/sessions`.
#[tokio::test]
async fn a_managed_acp_owner_keeps_its_notice_even_when_its_terminal_record_is_writable() {
    let registry = PeerRegistry::writable();
    for acp in [Ok(()), Err(NoticeDeferred::WaitingForSession)] {
        // Arrange: the same session id is writable through the real terminal adapter.
        let writer = RecordingPeerWriter::written();
        let tiers = Tiers::new();
        let port = CompositeManagedNoticePort::new(
            Some(tiers.tier("acp", acp)),
            tiers.tier("codex", Ok(())),
            Arc::new(ClaudePeerNoticeAdapter::new(
                registry.terminals(writer.clone(), manual_clock()),
            )),
        );
        // Act
        let result = hand_over(&port).await;
        // Assert: the terminal socket is never written while ACP owns the session.
        assert_eq!(tiers.asked(), vec!["acp"]);
        assert!(writer.writes().is_empty());
        assert_eq!(result.is_err(), acp.is_err());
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
