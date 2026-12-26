//! The same journey on Claude's and on Antigravity's managed accounts.
use super::claude_session_life::set_status;
use super::claude_startup::{Boot, HostHome, create_request_on, human, owner};
use super::*;
use super::{antigravity_provider_binding as antigravity, claude_startup as claude};
use collaboration_protocol::{ConversationCreateOutcome, SessionRef as Target};

/// Two profiles of one owner.
pub(super) fn two_accounts(harness: AccountHarnessKind) -> [AccountProfile; 2] {
    let [first, mut second] = [3, 4].map(|seed| {
        if harness == AccountHarnessKind::Antigravity {
            antigravity::antigravity_profile(seed, owner())
        } else {
            claude::claude_profile(seed, owner())
        }
    });
    second.created_at_ms = 2;
    second.updated_at_ms = 2;
    [first, second]
}

/// A Host with accounts on, whose program keeps its sessions in the account's folder.
pub(super) async fn boot_on(
    harness: AccountHarnessKind,
    home: HostHome,
    profiles: &[AccountProfile],
) -> Boot {
    let owner = Some(owner());
    let boot = if harness == AccountHarnessKind::Antigravity {
        antigravity::boot_in(
            home,
            true,
            profiles,
            owner,
            antigravity::Agent::KeepsSessions,
        )
        .await
    } else {
        claude::boot_in(home, true, profiles, owner, claude::Agent::KeepsSessions).await
    };
    assert!(boot.available);
    boot
}

pub(super) async fn request_on(
    boot: &Boot,
    harness: AccountHarnessKind,
) -> collaboration_protocol::ConversationCreateRequest {
    let endpoint = harness.canonical_endpoint_id();
    create_request_on(&boot.client, &boot.root, endpoint, human()).await
}

pub(super) async fn try_create_on(
    boot: &Boot,
    harness: AccountHarnessKind,
) -> Result<Target, String> {
    let request = request_on(boot, harness).await;
    let created = crate::provider_conversation_submission::create_provider_conversation(
        &boot.client,
        request,
    )
    .await
    .map_err(|error| format!("{error:?}"))?;
    match created {
        ConversationCreateOutcome::Created { target, .. }
        | ConversationCreateOutcome::CreatedWithoutSettings { target, .. } => Ok(target),
        ConversationCreateOutcome::Pending { .. } => Err("pending create".to_owned()),
    }
}

/// Create on `profile` by closing `other` while the create selects.
pub(super) async fn create_on_account(
    boot: &Boot,
    profile: &AccountProfile,
    other: &AccountProfile,
) -> Target {
    set_status(boot, other, ProfileAdminStatus::Disabled).await;
    let target = try_create_on(boot, profile.harness).await.unwrap();
    set_status(boot, other, ProfileAdminStatus::Enabled).await;
    let accounts = boot.runtime.harness_accounts().unwrap();
    let session = SessionRef {
        machine_id: accounts.enrolled_machine_for_test().clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    let pinned = accounts.pinned_profile_for_test(&session).await;
    assert_eq!(pinned, Some(profile.profile_id));
    target
}

/// End a program the way a crash does, and wait until its account knows.
pub(super) async fn kill_program(boot: &Boot, profile: &AccountProfile) {
    let pid = super::claude_session_life::starts(boot, profile)
        .pop()
        .unwrap();
    let killed = std::process::Command::new("/bin/kill")
        .args(["-KILL", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    let accounts = boot.runtime.harness_accounts().unwrap();
    wait_for_account_state("the account to hear of its program's end", async || {
        if profile.harness == AccountHarnessKind::Antigravity {
            matches!(
                accounts.antigravity_door_state(profile.profile_id).unwrap(),
                Some(antigravity_account_adapter::RuntimeState::Unhealthy { .. })
            )
        } else {
            matches!(
                accounts.claude_door_state(profile.profile_id).unwrap(),
                Some(claude_account_adapter::RuntimeState::Unhealthy { .. })
            )
        }
    })
    .await;
}

/// Hold the lock of the account's folder, as a refresh of its login does.
pub(super) fn hold_folder(boot: &Boot, profile: &AccountProfile) -> std::fs::File {
    let program = claude::account_folder(boot, profile);
    let folder = std::fs::File::open(program.parent().unwrap()).unwrap();
    switchboard_account_profile_lock::try_lock_profile_folder(&folder).unwrap()
}
