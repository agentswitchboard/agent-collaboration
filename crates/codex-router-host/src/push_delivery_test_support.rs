#![forbid(unsafe_code)]
//! Shared fixtures for the notice and wake push-delivery tests: mail addresses, claimed
//! notices under an injected clock, a Claude Code registry on disk and a recording writer.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use claude_code_peer_messaging::{
    ClaudeCodeSessionRegistry, PeerSessionRecord, PeerSocketUnsentCause, PeerSocketWriteOutcome,
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use switchboard_coordination_ports::{
    message_tools::AdmittedLocalSession,
    wake_tools::{WakeOperationFuture, WakeToolRefusal},
};
use switchboard_message_custody::{
    handover_notice::{
        ClaimedNotice, NoticeAttemptId, NoticeAuthority, SessionRef as MailSessionRef,
    },
    wake_handover::{MessageDelivery, WakeDeliveryRequest},
};
use switchboard_message_system::wake_tool_port::{
    LocalSessionCentralProof, LocalSessionProofProvider, SessionSecret,
};

use crate::claude_peer_notice_delivery::{
    ClaudePeerMessageWriter, ClaudePeerTerminals, PeerWriteFuture,
};

pub(crate) const MACHINE: &str = "019a0000-0000-7000-8000-000000000010";
pub(crate) const OTHER_MACHINE: &str = "019a0000-0000-7000-8000-000000000012";
pub(crate) const GENERATION: &str = "019a0000-0000-7000-8000-000000000011";
pub(crate) const SESSION: &str = "019a0000-0000-7000-8000-0000000000aa";
const MESSAGE: &str = "019a0000-0000-7000-8000-000000000013";
const WAKE: &str = "019a0000-0000-7000-8000-000000000014";

pub(crate) fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        "2026-12-07T10:00:00Z".parse().expect("fixture time"),
    ))
}

/// A real provider supervisor that runs no managed session. The directory holds its store.
pub(crate) async fn supervisor_without_sessions()
-> (tempfile::TempDir, Arc<crate::ExternalProviderSupervisor>) {
    let root = tempfile::tempdir().expect("store directory");
    let store = switchboard_session_store::ProviderOperationStore::open(
        &root.path().join("operations.sqlite"),
    )
    .await
    .expect("provider operation store");
    let supervisor = crate::ExternalProviderSupervisor::new(
        Vec::new(),
        Arc::new(tokio::sync::Mutex::new(store)),
        manual_clock(),
    )
    .expect("supervisor without bindings");
    (root, Arc::new(supervisor))
}

pub(crate) fn mail_target(machine: &str) -> MailSessionRef {
    mail_target_for(machine, SESSION)
}

pub(crate) fn mail_target_for(machine: &str, session: &str) -> MailSessionRef {
    MailSessionRef {
        machine_id: machine.parse().expect("fixture machine"),
        session_id: session.parse().expect("fixture session"),
    }
}

/// A one-message notice claimed for `target`, valid for a minute of `clock` time.
pub(crate) fn claimed_notice(
    clock: &ManualClock,
    target: MailSessionRef,
) -> (ClaimedNotice, Arc<NoticeAuthority>) {
    let authority = Arc::new(NoticeAuthority::new());
    let notice = ClaimedNotice::new(
        target,
        NoticeAttemptId::mint(clock.utc_now()),
        vec![MESSAGE.parse().expect("fixture message")],
        clock.monotonic_now().after(Duration::from_secs(60)),
        clock.utc_now() + chrono::Duration::hours(1),
        Arc::clone(&authority),
    )
    .expect("a notice with one message");
    (notice, authority)
}

pub(crate) fn wake_request(delivery: MessageDelivery, guarded: bool) -> WakeDeliveryRequest {
    WakeDeliveryRequest {
        message_id: MESSAGE.parse().expect("fixture message"),
        wake_id: WAKE.parse().expect("fixture wake"),
        target: mail_target(MACHINE),
        text: "check the build".to_owned().try_into().expect("wake text"),
        delivery,
        generation_guard: guarded.then(|| GENERATION.parse().expect("fixture generation")),
    }
}

/// An unguarded wake for `session` on this machine.
pub(crate) fn wake_request_for(session: &str, delivery: MessageDelivery) -> WakeDeliveryRequest {
    let mut request = wake_request(delivery, false);
    request.target = mail_target_for(MACHINE, session);
    request
}

/// The Central session proof a local session holds, as the wake guard reads it.
#[derive(Clone, Copy)]
pub(crate) enum ScriptedProof {
    Issued(&'static str),
    None,
    Unavailable,
}

impl LocalSessionProofProvider for ScriptedProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        assert_eq!(caller.address().session_id.as_str(), SESSION);
        Box::pin(std::future::ready(match self {
            Self::Issued(id) => Ok(Some(LocalSessionCentralProof {
                organization_id: MACHINE.to_owned().try_into().expect("organization"),
                central_session_id: id.parse().expect("central session"),
                secret: SessionSecret::from_bytes(&[12; 32]),
            })),
            Self::None => Ok(None),
            Self::Unavailable => Err(WakeToolRefusal::TransportUnavailable),
        }))
    }
}

/// Answers every peer write with one scripted outcome and records what it was asked.
/// Every write must reach the terminal of its expected destination session; a write to any
/// other session fails the test at the write.
pub(crate) struct RecordingPeerWriter {
    destination: String,
    outcome: PeerSocketWriteOutcome,
    writes: Mutex<Vec<String>>,
}

impl RecordingPeerWriter {
    /// A writer whose every write must reach `SESSION`.
    pub(crate) fn answering(outcome: PeerSocketWriteOutcome) -> Arc<Self> {
        Self::answering_for(SESSION, outcome)
    }

    pub(crate) fn answering_for(destination: &str, outcome: PeerSocketWriteOutcome) -> Arc<Self> {
        Arc::new(Self {
            destination: destination.to_owned(),
            outcome,
            writes: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn written() -> Arc<Self> {
        Self::answering(PeerSocketWriteOutcome::Written)
    }

    /// A writer that accepts writes only for `destination`.
    pub(crate) fn written_to(destination: &str) -> Arc<Self> {
        Self::answering_for(destination, PeerSocketWriteOutcome::Written)
    }

    pub(crate) fn not_submitted() -> Arc<Self> {
        Self::answering(PeerSocketWriteOutcome::NotSubmitted {
            reason: "fixture connect failure",
            cause: PeerSocketUnsentCause::ConnectFailed,
        })
    }

    pub(crate) fn unknown() -> Arc<Self> {
        Self::answering(PeerSocketWriteOutcome::Unknown {
            reason: "fixture lost answer",
        })
    }

    pub(crate) fn writes(&self) -> Vec<String> {
        self.writes.lock().expect("writes lock").clone()
    }
}

impl ClaudePeerMessageWriter for RecordingPeerWriter {
    fn write_user_message<'call>(
        &'call self,
        peer: &'call PeerSessionRecord,
        message: &'call str,
    ) -> PeerWriteFuture<'call> {
        assert_eq!(
            String::from(peer.session_id.clone()),
            self.destination,
            "a peer write reached another session's terminal"
        );
        self.writes
            .lock()
            .expect("writes lock")
            .push(message.to_owned());
        Box::pin(std::future::ready(self.outcome.clone()))
    }
}

/// A Claude Code session registry directory, as `~/.claude/sessions` holds it.
pub(crate) struct PeerRegistry {
    pub(crate) root: tempfile::TempDir,
    live_claims: Vec<LiveClaim>,
}

impl PeerRegistry {
    pub(crate) fn empty() -> Self {
        Self {
            root: tempfile::tempdir().expect("registry directory"),
            live_claims: Vec::new(),
        }
    }

    /// One live terminal, this test process, that accepts peer messages for `SESSION`.
    pub(crate) fn writable() -> Self {
        Self::writable_for(SESSION)
    }

    /// One live terminal, this test process, that accepts peer messages for `session`.
    pub(crate) fn writable_for(session: &str) -> Self {
        let registry = Self::empty();
        seed_peer(registry.root.path(), std::process::id(), session, true);
        registry
    }

    pub(crate) fn writable_with_status(status: &str) -> Self {
        let registry = Self::empty();
        seed_peer_with_status(
            registry.root.path(),
            std::process::id(),
            SESSION,
            true,
            Some(status),
        );
        registry
    }

    /// Two live terminals that both claim `SESSION`.
    pub(crate) fn ambiguous() -> Self {
        let mut registry = Self::writable();
        let claim = LiveClaim::spawn();
        seed_peer(registry.root.path(), claim.0.id(), SESSION, true);
        registry.live_claims.push(claim);
        registry
    }

    /// A live terminal for `SESSION` that does not speak the peer protocol.
    pub(crate) fn live_unsupported() -> Self {
        let registry = Self::empty();
        seed_peer(registry.root.path(), std::process::id(), SESSION, false);
        registry
    }

    pub(crate) fn terminals(
        &self,
        writer: Arc<dyn ClaudePeerMessageWriter>,
        clock: Arc<ManualClock>,
    ) -> ClaudePeerTerminals {
        ClaudePeerTerminals {
            machine: MACHINE.parse().expect("fixture machine"),
            registry: Arc::new(ClaudeCodeSessionRegistry::new(self.root.path().to_owned())),
            writer,
            clock,
        }
    }
}

fn seed_peer(directory: &Path, pid: u32, session: &str, writable: bool) {
    seed_peer_with_status(directory, pid, session, writable, None);
}

fn seed_peer_with_status(
    directory: &Path,
    pid: u32,
    session: &str,
    writable: bool,
    status: Option<&str>,
) {
    let mut record = json!({"pid": pid, "sessionId": session, "startedAt": 4_102_444_800_000_i64});
    if let Some(status) = status {
        record["status"] = json!(status);
    }
    if writable {
        record["peerProtocol"] = json!(1);
        record["messagingSocketPath"] = json!(directory.join("not-open.sock"));
    }
    std::fs::write(
        directory.join(format!("{pid}.json")),
        serde_json::to_vec(&record).expect("registry record"),
    )
    .expect("write registry record");
}

/// A second live process, so two registry records can both claim one session.
struct LiveClaim(Child);

impl LiveClaim {
    fn spawn() -> Self {
        Self(
            Command::new("/bin/cat")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .expect("spawn a live claimant"),
        )
    }
}

impl Drop for LiveClaim {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}
