//! Single owner of Switchboard's signed local program list and caller policies.

use crate::{PeerAuthError, PeerPolicy, ReleaseVersion};
use std::collections::HashSet;
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Apple Developer ID team that signs every Switchboard program.
pub const SWITCHBOARD_TEAM_ID: &str = "974QD84WVC";

/// The board fixture verifies itself but cannot authenticate as a socket peer.
#[cfg(debug_assertions)]
pub const BOARD_DEBUG_RUNTIME_IDENTIFIER: &str = "dev.shravansunder.board-debug-runtime.debug";

/// Closed set of Switchboard programs that may authenticate on local sockets or
/// replace a running Host.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OwnProgram {
    Router,
    Collaboration,
    Sessions,
    Gateway,
    Daemon,
}

impl OwnProgram {
    /// All five Switchboard programs, in check order.
    pub const ALL: [Self; 5] = [
        Self::Router,
        Self::Collaboration,
        Self::Sessions,
        Self::Gateway,
        Self::Daemon,
    ];

    /// The two native app programs permitted to request owner proofs or attach to
    /// app-only local sockets.
    pub const APP_PROGRAMS: [Self; 2] = [Self::Gateway, Self::Daemon];

    #[must_use]
    pub const fn executable_name(self) -> &'static str {
        match self {
            Self::Router => "codex-router",
            Self::Collaboration => "agent-collaboration",
            Self::Sessions => "agent-sessions",
            Self::Gateway => "agentstudio-gateway",
            Self::Daemon => "agentstudio-daemon",
        }
    }

    #[cfg(debug_assertions)]
    pub fn require_signed_debug_self(self, running_in_github_actions: bool) -> Result<(), String> {
        crate::require_signed_debug_process(
            self.debug_identifier(),
            self.executable_name(),
            running_in_github_actions,
        )
    }

    /// Fixed Developer ID signing identifier for release builds.
    #[must_use]
    pub const fn release_identifier(self) -> &'static str {
        match self {
            Self::Router => "dev.shravansunder.codex-router",
            Self::Collaboration => "dev.shravansunder.agent-collaboration",
            Self::Sessions => "dev.shravansunder.agent-sessions",
            Self::Gateway => "dev.shravansunder.agentstudio-gateway",
            Self::Daemon => "dev.shravansunder.agentstudio-daemon",
        }
    }

    /// Fixed Developer ID signing identifier for debug builds, compiled out of release builds.
    #[cfg(debug_assertions)]
    #[must_use]
    pub const fn debug_identifier(self) -> &'static str {
        match self {
            Self::Router => "dev.shravansunder.codex-router.debug",
            Self::Collaboration => "dev.shravansunder.agent-collaboration.debug",
            Self::Sessions => "dev.shravansunder.agent-sessions.debug",
            Self::Gateway => "dev.shravansunder.agentstudio-gateway.debug",
            Self::Daemon => "dev.shravansunder.agentstudio-daemon.debug",
        }
    }

    /// Developer ID policy for a release build of this program, with an optional
    /// sealed `Info.plist` minimum version.
    #[must_use]
    pub const fn release_policy(self, min_version: Option<ReleaseVersion>) -> PeerPolicy<'static> {
        hardened_policy(self.release_identifier(), None, min_version)
    }

    /// Developer ID policy for a debug build of this program (no version floor).
    #[cfg(debug_assertions)]
    #[must_use]
    pub const fn debug_policy(self) -> PeerPolicy<'static> {
        hardened_policy(self.debug_identifier(), None, None)
    }
}

/// Developer ID, exact identifier, hardened runtime, and empty entitlements.
#[must_use]
pub const fn hardened_policy<'a>(
    identifier: &'a str,
    allowed_cdhashes: Option<&'a [[u8; 20]]>,
    min_version: Option<ReleaseVersion>,
) -> PeerPolicy<'a> {
    PeerPolicy {
        identifier,
        team_id: SWITCHBOARD_TEAM_ID,
        allowed_cdhashes,
        min_version,
        require_hardened_runtime: true,
        require_empty_entitlements: true,
        allowed_entitlements: &[],
    }
}

/// One CDHash-pinned signed test executable mapped to an [`OwnProgram`] role.
/// Compiled out of non-test release builds.
#[cfg(all(target_os = "macos", any(debug_assertions, test)))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PinnedTestProgram {
    pub program: OwnProgram,
    pub identifier: String,
    pub cdhash: [u8; 20],
}

#[cfg(all(target_os = "macos", any(debug_assertions, test)))]
impl PinnedTestProgram {
    #[must_use]
    pub fn new(program: OwnProgram, identifier: impl Into<String>, cdhash: [u8; 20]) -> Self {
        Self {
            program,
            identifier: identifier.into(),
            cdhash,
        }
    }

    /// Pins the currently running signed test binary under `program`.
    pub fn current_process(program: OwnProgram) -> Result<Self, PeerAuthError> {
        let (identifier, cdhash) =
            crate::macos_running_peer::inspect_current_process_identity_and_cdhash()?;
        Ok(Self {
            program,
            identifier,
            cdhash,
        })
    }
}

/// Explicitly injected policy selecting which signed identifiers are accepted.
///
/// Release builds on macOS compile only [`OwnProgramPolicy::Release`].
/// [`OwnProgramPolicy::SameUserOnly`] exists only on non-macOS platforms.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnProgramPolicy {
    /// Release builds: only our release Developer ID identifiers.
    #[cfg(target_os = "macos")]
    Release,
    /// Debug builds: our `.debug` Developer ID identifiers.
    #[cfg(all(target_os = "macos", debug_assertions))]
    DebugBuild,
    /// Pinned test binaries only (compiled out of non-test release builds).
    #[cfg(all(target_os = "macos", any(debug_assertions, test)))]
    PinnedTest(Vec<PinnedTestProgram>),
    /// Debug binaries plus explicit pinned test binaries (debug builds only).
    #[cfg(all(target_os = "macos", debug_assertions))]
    DebugBuildWithPinnedTest(Vec<PinnedTestProgram>),
    /// Non-macOS platforms cannot verify peer code signatures; same-user UID check applies.
    #[cfg(not(target_os = "macos"))]
    SameUserOnly,
}

#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
const _: () = {
    const fn release_policy_has_no_other_variant(policy: &OwnProgramPolicy) {
        match policy {
            OwnProgramPolicy::Release => {}
        }
    }
    let _ = release_policy_has_no_other_variant;
};

impl OwnProgramPolicy {
    /// The build's own default policy, created once at the Host composition root.
    #[must_use]
    pub const fn for_current_build() -> Self {
        #[cfg(not(target_os = "macos"))]
        {
            Self::SameUserOnly
        }
        #[cfg(all(target_os = "macos", debug_assertions))]
        {
            Self::DebugBuild
        }
        #[cfg(all(target_os = "macos", not(debug_assertions)))]
        {
            Self::Release
        }
    }

    #[cfg(target_os = "macos")]
    #[must_use]
    pub const fn release() -> Self {
        Self::Release
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[must_use]
    pub const fn debug_build() -> Self {
        Self::DebugBuild
    }

    #[cfg(all(target_os = "macos", any(debug_assertions, test)))]
    #[must_use]
    pub const fn pinned_test(pins: Vec<PinnedTestProgram>) -> Self {
        Self::PinnedTest(pins)
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[must_use]
    pub const fn debug_build_with_pinned_test(pins: Vec<PinnedTestProgram>) -> Self {
        Self::DebugBuildWithPinnedTest(pins)
    }

    #[cfg(not(target_os = "macos"))]
    #[must_use]
    pub const fn same_user_only() -> Self {
        Self::SameUserOnly
    }

    /// Human-readable policy description logged once at Host startup.
    #[must_use]
    pub const fn policy_summary(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Release => "signed release programs (Developer ID)",
            #[cfg(all(target_os = "macos", debug_assertions))]
            Self::DebugBuild => "signed debug programs (Developer ID)",
            #[cfg(all(target_os = "macos", any(debug_assertions, test)))]
            Self::PinnedTest(_) => "pinned signed test programs (Developer ID)",
            #[cfg(all(target_os = "macos", debug_assertions))]
            Self::DebugBuildWithPinnedTest(_) => {
                "signed debug and pinned test programs (Developer ID)"
            }
            #[cfg(not(target_os = "macos"))]
            Self::SameUserOnly => "same user, as today",
        }
    }

    /// True only off macOS where code signatures are unavailable.
    #[must_use]
    pub const fn is_same_user_only(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        {
            let Self::SameUserOnly = self;
            true
        }
        #[cfg(target_os = "macos")]
        {
            let _ = self;
            false
        }
    }

    /// Verifies an already-resolved regular executable file on disk against `allowed`.
    /// Symlinks and group/world-writable files are rejected on macOS.
    pub fn verify_executable_file(
        &self,
        resolved_path: &Path,
        allowed: &[OwnProgram],
    ) -> Result<VerifiedProgramFile, PeerAuthError> {
        #[cfg(target_os = "macos")]
        {
            for candidate in self.peer_policies(allowed) {
                if let Ok(cdhash) =
                    crate::verify_executable_on_disk(resolved_path, &candidate.as_peer_policy())
                {
                    return Ok(VerifiedProgramFile {
                        program: Some(candidate.program),
                        cdhash: Some(cdhash),
                    });
                }
            }
            Err(PeerAuthError::Rejected)
        }
        #[cfg(not(target_os = "macos"))]
        {
            use std::os::unix::fs::PermissionsExt;
            let Self::SameUserOnly = self;
            if allowed.is_empty() {
                return Err(PeerAuthError::Rejected);
            }
            let metadata =
                std::fs::symlink_metadata(resolved_path).map_err(|_| PeerAuthError::Rejected)?;
            if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return Err(PeerAuthError::Rejected);
            }
            Ok(VerifiedProgramFile {
                program: None,
                cdhash: None,
            })
        }
    }

    /// Verifies a connected Unix-socket peer against `allowed`.
    ///
    /// On macOS this queries the kernel's retained code-signing state via
    /// `csops_audittoken` so replaced or removed executables remain accepted.
    /// Off macOS it verifies same-user UID only.
    pub fn verify_running_peer(
        &self,
        fd: BorrowedFd<'_>,
        allowed: &[OwnProgram],
    ) -> Result<VerifiedRunningPeer, RunningPeerError> {
        #[cfg(target_os = "macos")]
        {
            crate::macos_running_peer::verify_running_peer(fd, self, allowed)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let Self::SameUserOnly = self;
            let _ = allowed;
            verify_same_user_peer(fd)
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn peer_policies(&self, allowed: &[OwnProgram]) -> Vec<OwnedPeerPolicyCandidate> {
        let mut out = Vec::new();
        match self {
            Self::Release => {
                for &program in allowed {
                    out.push(OwnedPeerPolicyCandidate {
                        program,
                        identifier: program.release_identifier().to_owned(),
                        cdhash: None,
                    });
                }
            }
            #[cfg(debug_assertions)]
            Self::DebugBuild => {
                for &program in allowed {
                    out.push(OwnedPeerPolicyCandidate {
                        program,
                        identifier: program.debug_identifier().to_owned(),
                        cdhash: None,
                    });
                }
            }
            #[cfg(any(debug_assertions, test))]
            Self::PinnedTest(pins) => {
                for pin in pins {
                    if allowed.contains(&pin.program) {
                        out.push(OwnedPeerPolicyCandidate {
                            program: pin.program,
                            identifier: pin.identifier.clone(),
                            cdhash: Some(pin.cdhash),
                        });
                    }
                }
            }
            #[cfg(debug_assertions)]
            Self::DebugBuildWithPinnedTest(pins) => {
                for &program in allowed {
                    out.push(OwnedPeerPolicyCandidate {
                        program,
                        identifier: program.debug_identifier().to_owned(),
                        cdhash: None,
                    });
                }
                for pin in pins {
                    if allowed.contains(&pin.program) {
                        out.push(OwnedPeerPolicyCandidate {
                            program: pin.program,
                            identifier: pin.identifier.clone(),
                            cdhash: Some(pin.cdhash),
                        });
                    }
                }
            }
        }
        out
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn match_kernel_identity(
        &self,
        identity: &str,
        cdhash: [u8; 20],
        allowed: &[OwnProgram],
    ) -> Result<OwnProgram, RunningPeerRejectionReason> {
        let mut identity_matched_without_pin = false;
        for candidate in self.peer_policies(allowed) {
            if candidate.identifier != identity {
                continue;
            }
            match candidate.cdhash {
                None => return Ok(candidate.program),
                Some(expected) if expected == cdhash => return Ok(candidate.program),
                Some(_) => identity_matched_without_pin = true,
            }
        }
        if identity_matched_without_pin {
            Err(RunningPeerRejectionReason::CdHashMismatch)
        } else {
            Err(RunningPeerRejectionReason::IdentityNotAllowed)
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) struct OwnedPeerPolicyCandidate {
    pub(crate) program: OwnProgram,
    pub(crate) identifier: String,
    pub(crate) cdhash: Option<[u8; 20]>,
}

#[cfg(target_os = "macos")]
impl OwnedPeerPolicyCandidate {
    pub(crate) fn as_peer_policy(&self) -> PeerPolicy<'_> {
        hardened_policy(
            &self.identifier,
            self.cdhash.as_ref().map(std::slice::from_ref),
            None,
        )
    }
}

/// Deduplicates per-reason peer rejection logs and once-only fallback notices so a
/// listener emits at most one log line per refusal kind rather than one per try.
#[derive(Debug, Default)]
pub struct PeerVerificationTracker {
    logged_reasons: Mutex<HashSet<RunningPeerRejectionReason>>,
    logged_file_fallback: AtomicBool,
}

impl PeerVerificationTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` only the first time `reason` is reported for this listener.
    #[must_use]
    pub fn should_log_rejection(&self, reason: RunningPeerRejectionReason) -> bool {
        let Ok(mut seen) = self.logged_reasons.lock() else {
            return false;
        };
        seen.insert(reason)
    }

    /// Returns `true` at most once when the file-check fallback is used on an older macOS.
    #[must_use]
    pub fn should_log_file_fallback(&self) -> bool {
        !self.logged_file_fallback.swap(true, Ordering::Relaxed)
    }
}

/// Verified on-disk executable result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedProgramFile {
    /// Matched Switchboard program on macOS; `None` off macOS.
    pub program: Option<OwnProgram>,
    /// Verified CDHash on macOS; `None` off macOS.
    pub cdhash: Option<[u8; 20]>,
}

/// Verified live Unix-socket peer result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedRunningPeer {
    /// Matched Switchboard program on macOS; `None` off macOS.
    pub program: Option<OwnProgram>,
    /// Peer PID when available.
    pub pid: Option<i32>,
    pub euid: u32,
    pub ruid: u32,
    pub cdhash: Option<[u8; 20]>,
    /// True only on older macOS kernels lacking `CS_OPS_VALIDATION_CATEGORY` where
    /// the Security.framework check decided instead.
    pub used_file_fallback: bool,
}

/// Reason a connected Unix-socket peer was rejected. Carries no foreign path or name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunningPeerError {
    pub reason: RunningPeerRejectionReason,
    pub pid: Option<i32>,
}

/// Stable classification for deduplicated logging of peer rejections.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RunningPeerRejectionReason {
    AuditTokenUnavailable,
    UidMismatch,
    KernelStatusRejected,
    ValidationCategoryRejected,
    TeamMismatch,
    IdentityUnavailable,
    IdentityNotAllowed,
    EntitlementsNotEmpty,
    CdHashUnavailable,
    CdHashMismatch,
    FileCheckFallbackRejected,
    PeerCredentialsUnavailable,
}

impl RunningPeerRejectionReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuditTokenUnavailable => "audit_token_unavailable",
            Self::UidMismatch => "uid_mismatch",
            Self::KernelStatusRejected => "kernel_status_rejected",
            Self::ValidationCategoryRejected => "validation_category_rejected",
            Self::TeamMismatch => "team_mismatch",
            Self::IdentityUnavailable => "identity_unavailable",
            Self::IdentityNotAllowed => "identity_not_allowed",
            Self::EntitlementsNotEmpty => "entitlements_not_empty",
            Self::CdHashUnavailable => "cdhash_unavailable",
            Self::CdHashMismatch => "cdhash_mismatch",
            Self::FileCheckFallbackRejected => "file_check_fallback_rejected",
            Self::PeerCredentialsUnavailable => "peer_credentials_unavailable",
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn verify_same_user_peer(fd: BorrowedFd<'_>) -> Result<VerifiedRunningPeer, RunningPeerError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len: libc::socklen_t =
            size_of_val(&cred)
                .try_into()
                .map_err(|_| RunningPeerError {
                    reason: RunningPeerRejectionReason::PeerCredentialsUnavailable,
                    pid: None,
                })?;
        #[expect(unsafe_code, reason = "read SO_PEERCRED on Linux")]
        let (rc, current_uid) = unsafe {
            let rc = libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            );
            (rc, libc::geteuid())
        };
        if rc != 0 || usize::try_from(len) != Ok(size_of_val(&cred)) {
            return Err(RunningPeerError {
                reason: RunningPeerRejectionReason::PeerCredentialsUnavailable,
                pid: None,
            });
        }
        if cred.uid != current_uid {
            return Err(RunningPeerError {
                reason: RunningPeerRejectionReason::UidMismatch,
                pid: Some(cred.pid),
            });
        }
        Ok(VerifiedRunningPeer {
            program: None,
            pid: Some(cred.pid),
            euid: cred.uid,
            ruid: cred.uid,
            cdhash: None,
            used_file_fallback: false,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
        Err(RunningPeerError {
            reason: RunningPeerRejectionReason::PeerCredentialsUnavailable,
            pid: None,
        })
    }
}

#[cfg(test)]
#[path = "own_programs_test.rs"]
mod tests;
