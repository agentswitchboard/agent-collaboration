use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
type Check<T> = Result<T, PeerAuthError>;
mod loopback_caller;
#[cfg(target_os = "macos")]
mod macos_process_signature;
#[cfg(target_os = "macos")]
mod macos_processes;
#[cfg(target_os = "macos")]
mod macos_running_peer;
#[cfg(target_os = "macos")]
mod macos_security;
mod process_signature;
pub use process_signature::{ProcessSignature, SignatureCategory, process_signature};
mod own_programs;
mod release_version;
pub use loopback_caller::{
    AncestorProgram, Ancestry, CallerUnknown, LoopbackConnection, ProgramRun, ancestry,
    process_run, program_holding, run_is_alive,
};
#[cfg(target_os = "macos")]
pub use macos_security::verify_connected_peer;
#[cfg(debug_assertions)]
pub use own_programs::BOARD_DEBUG_RUNTIME_IDENTIFIER;
#[cfg(all(target_os = "macos", any(debug_assertions, test)))]
pub use own_programs::PinnedTestProgram;
pub use own_programs::{
    OwnProgram, OwnProgramPolicy, PeerVerificationTracker, RunningPeerError,
    RunningPeerRejectionReason, SWITCHBOARD_TEAM_ID, VerifiedProgramFile, VerifiedRunningPeer,
    hardened_policy,
};
pub use release_version::{MalformedReleaseVersion, ReleaseVersion};

#[cfg(all(target_os = "macos", debug_assertions))]
pub fn verify_current_debug_process(identifier: &str) -> Check<[u8; 20]> {
    macos_security::verify_current_process(&hardened_policy(identifier, None, None))
}

pub fn require_signed_debug_process(
    expected_identifier: &str,
    executable_name: &str,
    running_in_github_actions: bool,
) -> Result<(), String> {
    #[cfg(all(target_os = "macos", debug_assertions))]
    if !running_in_github_actions && verify_current_debug_process(expected_identifier).is_err() {
        return Err(format!(
            "refusing to run unsigned debug {executable_name}: process does not satisfy Developer ID signature {expected_identifier} (team {SWITCHBOARD_TEAM_ID}). Sign it first with `scripts/cargo_debug_signing_runner.sh --sign-only <path>` or launch via Cargo's debug signing runner."
        ));
    }
    #[cfg(not(all(target_os = "macos", debug_assertions)))]
    let _ = (
        expected_identifier,
        executable_name,
        running_in_github_actions,
    );
    Ok(())
}

pub struct PeerPolicy<'a> {
    pub identifier: &'a str,
    pub team_id: &'a str,
    pub allowed_cdhashes: Option<&'a [[u8; 20]]>,
    /// Lowest sealed `Info.plist` `CFBundleShortVersionString` accepted. `Some`
    /// refuses a peer whose signature seals no version or a malformed one.
    pub min_version: Option<ReleaseVersion>,
    pub require_hardened_runtime: bool,
    pub require_empty_entitlements: bool,
    pub allowed_entitlements: &'a [&'a str],
}
#[derive(Debug)]
pub struct VerifiedPeer {
    pub euid: u32,
    pub ruid: u32,
    pub cdhash: [u8; 20],
}
#[derive(Debug)]
pub enum PeerAuthError {
    UnsupportedPlatform,
    Rejected,
    HomeUnavailable,
}
#[cfg(not(target_os = "macos"))]
pub fn verify_connected_peer(_: std::os::fd::BorrowedFd, _: &PeerPolicy) -> Check<VerifiedPeer> {
    Err(PeerAuthError::UnsupportedPlatform)
}
#[cfg(not(target_os = "macos"))]
pub fn verify_executable_on_disk(_: &Path, _: &PeerPolicy) -> Check<[u8; 20]> {
    Err(PeerAuthError::UnsupportedPlatform)
}
#[cfg(target_os = "macos")]
pub fn verify_executable_on_disk(path: &Path, policy: &PeerPolicy<'_>) -> Check<[u8; 20]> {
    use std::os::unix::fs::MetadataExt;
    let file = path
        .symlink_metadata()
        .map_err(|_| PeerAuthError::Rejected)?;
    if !file.is_file() || file.mode() & 0o022 != 0 {
        return Err(PeerAuthError::Rejected);
    }
    macos_security::verify_file(path.as_os_str().as_bytes(), policy)
}
pub fn current_user_home() -> Result<PathBuf, PeerAuthError> {
    if !cfg!(target_os = "macos") {
        return Err(PeerAuthError::UnsupportedPlatform);
    }
    let mut buf = vec![0; 16384];
    let mut pwd = std::mem::MaybeUninit::uninit();
    let mut out = std::ptr::null_mut();
    #[expect(unsafe_code, reason = "copy pw_dir before buffer drops")]
    unsafe {
        let dst = pwd.as_mut_ptr();
        let rc = libc::getpwuid_r(libc::geteuid(), dst, buf.as_mut_ptr(), buf.len(), &mut out);
        if rc != 0 || out.is_null() || (*out).pw_dir.is_null() {
            return Err(PeerAuthError::HomeUnavailable);
        }
        let path = PathBuf::from(OsStr::from_bytes(CStr::from_ptr((*out).pw_dir).to_bytes()));
        path.is_absolute()
            .then_some(path)
            .ok_or(PeerAuthError::HomeUnavailable)
    }
}
#[cfg(all(test, not(target_os = "macos")))]
mod unsupported_platform_test;
