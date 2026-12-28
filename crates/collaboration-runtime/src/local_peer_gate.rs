//! Shared async local-peer verification gate for Unix-socket listeners.
//!
//! Each listener (`host.sock`, `codex-acp.sock`, `router-sessions/*.sock`) calls
//! [`verify_unix_socket_peer`] twice inside the connection's own task (never in the
//! accept loop): once right after accepting before reading or writing any bytes, and
//! again after the first request arrives so a handed-on connection is checked anew.

use std::io;
use std::os::fd::AsFd;
use switchboard_local_peer_auth::{
    OwnProgram, OwnProgramPolicy, PeerVerificationTracker, RunningPeerRejectionReason,
    VerifiedRunningPeer,
};

/// Verifies a connected Unix-socket peer on a blocking worker thread, reading the
/// kernel audit token anew on each call and logging at most once per rejection kind.
pub async fn verify_unix_socket_peer(
    peer_fd: io::Result<std::os::fd::OwnedFd>,
    policy: OwnProgramPolicy,
    allowed: &'static [OwnProgram],
    socket_name: &'static str,
    peer_tracker: &PeerVerificationTracker,
) -> Option<VerifiedRunningPeer> {
    let Ok(fd) = peer_fd else {
        if peer_tracker.should_log_rejection(RunningPeerRejectionReason::AuditTokenUnavailable) {
            tracing::warn!(
                socket = socket_name,
                reason = "audit_token_unavailable",
                "listener declined local socket connection"
            );
        }
        return None;
    };
    let verified =
        tokio::task::spawn_blocking(move || policy.verify_running_peer(fd.as_fd(), allowed)).await;
    match verified {
        Ok(Ok(peer)) => {
            if peer.used_file_fallback && peer_tracker.should_log_file_fallback() {
                tracing::warn!(
                    socket = socket_name,
                    "macOS kernel validation category unavailable; using file-based peer verification"
                );
            }
            Some(peer)
        }
        Ok(Err(error)) => {
            if peer_tracker.should_log_rejection(error.reason) {
                tracing::warn!(
                    socket = socket_name,
                    reason = error.reason.as_str(),
                    peer_pid = error.pid,
                    "listener declined local socket connection"
                );
            }
            None
        }
        Err(_) => None,
    }
}

/// Resolves the Developer ID Application signing identity for Switchboard's team in
/// signed-helper tests. On a local Mac without the certificate, returns `Err` so a missing
/// certificate never masquerades as a passing test; only under `GITHUB_ACTIONS` returns
/// `Ok(None)` after printing an explicit skip line to stderr.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn require_developer_id_identity() -> Result<Option<String>, &'static str> {
    let output = std::process::Command::new("/usr/bin/security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()
        .ok();
    if let Some(output) = output
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            if line.contains("Developer ID Application:")
                && line.contains(switchboard_local_peer_auth::SWITCHBOARD_TEAM_ID)
                && let Some((_, rest)) = line.split_once('"')
                && let Some((name, _)) = rest.split_once('"')
            {
                return Ok(Some(name.to_owned()));
            }
        }
    }
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        eprintln!(
            "skipping signed-helper peer auth test under GITHUB_ACTIONS: no Developer ID certificate"
        );
        return Ok(None);
    }
    Err("no Developer ID certificate")
}
