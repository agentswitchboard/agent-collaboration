use super::*;

#[test]
fn own_program_release_identifiers_and_policies_are_complete() {
    let expected = [
        (OwnProgram::Router, "dev.shravansunder.codex-router"),
        (
            OwnProgram::Collaboration,
            "dev.shravansunder.agent-collaboration",
        ),
        (OwnProgram::Sessions, "dev.shravansunder.agent-sessions"),
        (OwnProgram::Gateway, "dev.shravansunder.agentstudio-gateway"),
        (OwnProgram::Daemon, "dev.shravansunder.agentstudio-daemon"),
    ];
    assert_eq!(OwnProgram::ALL.len(), expected.len());
    for (program, id) in expected {
        assert_eq!(program.release_identifier(), id);
        assert!(!id.contains(".debug"));
        assert!(!id.contains(".test."));
        let policy = program.release_policy(None);
        assert_eq!(policy.identifier, id);
        assert_eq!(policy.team_id, SWITCHBOARD_TEAM_ID);
        assert!(policy.allowed_cdhashes.is_none());
        assert!(policy.min_version.is_none());
        assert!(policy.require_hardened_runtime);
        assert!(policy.require_empty_entitlements);
        assert!(policy.allowed_entitlements.is_empty());
    }
    assert_eq!(
        OwnProgram::APP_PROGRAMS,
        [OwnProgram::Gateway, OwnProgram::Daemon]
    );
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn release_policy_never_matches_debug_or_test_identifiers() {
    let release = OwnProgramPolicy::release();
    for program in OwnProgram::ALL {
        assert_eq!(
            release.match_kernel_identity(program.release_identifier(), [0; 20], &OwnProgram::ALL),
            Ok(program)
        );
        assert_eq!(
            release.match_kernel_identity(program.debug_identifier(), [0; 20], &OwnProgram::ALL),
            Err(RunningPeerRejectionReason::IdentityNotAllowed)
        );
    }
    assert_eq!(
        release.match_kernel_identity(
            "dev.shravansunder.test.integration",
            [0; 20],
            &OwnProgram::ALL
        ),
        Err(RunningPeerRejectionReason::IdentityNotAllowed)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_test_policy_requires_exact_program_identifier_and_cdhash() {
    let hash = [0x42; 20];
    let other_hash = [0x99; 20];
    let policy = OwnProgramPolicy::pinned_test(vec![PinnedTestProgram::new(
        OwnProgram::Router,
        "dev.shravansunder.test.pinned",
        hash,
    )]);
    assert_eq!(
        policy.match_kernel_identity("dev.shravansunder.test.pinned", hash, &[OwnProgram::Router]),
        Ok(OwnProgram::Router)
    );
    assert_eq!(
        policy.match_kernel_identity(
            "dev.shravansunder.test.pinned",
            other_hash,
            &[OwnProgram::Router]
        ),
        Err(RunningPeerRejectionReason::CdHashMismatch)
    );
    assert_eq!(
        policy.match_kernel_identity(
            "dev.shravansunder.test.pinned",
            hash,
            &OwnProgram::APP_PROGRAMS
        ),
        Err(RunningPeerRejectionReason::IdentityNotAllowed)
    );
    assert_eq!(
        policy.match_kernel_identity(
            OwnProgram::Router.release_identifier(),
            hash,
            &OwnProgram::ALL
        ),
        Err(RunningPeerRejectionReason::IdentityNotAllowed)
    );
}

#[test]
fn verification_tracker_logs_each_reason_and_fallback_once() {
    let tracker = PeerVerificationTracker::new();
    assert!(tracker.should_log_rejection(RunningPeerRejectionReason::IdentityNotAllowed));
    assert!(!tracker.should_log_rejection(RunningPeerRejectionReason::IdentityNotAllowed));
    assert!(tracker.should_log_rejection(RunningPeerRejectionReason::TeamMismatch));
    assert!(tracker.should_log_file_fallback());
    assert!(!tracker.should_log_file_fallback());
}

#[cfg(target_os = "macos")]
#[test]
fn macos_never_uses_same_user_only_policy() {
    assert!(!OwnProgramPolicy::for_current_build().is_same_user_only());
    assert!(!OwnProgramPolicy::release().is_same_user_only());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn non_macos_uses_same_user_policy_and_names_it() {
    let policy = OwnProgramPolicy::for_current_build();
    assert!(policy.is_same_user_only());
    assert_eq!(policy.policy_summary(), "same user, as today");
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn only_github_actions_allows_a_mismatched_debug_identity() {
    let program = OwnProgram::Router;
    program.require_signed_debug_self(true).unwrap();
    let refusal = program.require_signed_debug_self(false).unwrap_err();
    assert!(refusal.contains("scripts/cargo_debug_signing_runner.sh --sign-only"));
    assert!(refusal.contains(program.debug_identifier()));
}
