//! An Antigravity session on a managed account, from its create through a Host restart.
use super::antigravity_provider_binding::{Agent, Boot, antigravity_profile, boot, boot_in, owner};
use super::claude_session_life::load_from;
use super::claude_startup::{create_request_on, human};
use collaboration_protocol::{ConversationCreateOutcome, SessionRef as Target};

async fn try_create(boot: &Boot) -> Result<Target, String> {
    let request = create_request_on(&boot.client, &boot.root, "antigravity-local", human()).await;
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

/// With accounts on, the session's row holds no id of the older account pool. It is
/// a valid row: the create succeeds, and the next run of the Host loads the session.
#[tokio::test]
async fn a_managed_session_is_created_and_loads_again_after_a_restart() {
    let profile = antigravity_profile(3, owner());
    let first = boot(
        true,
        std::slice::from_ref(&profile),
        Some(owner()),
        Agent::KeepsSessions,
    )
    .await;
    assert!(first.available);
    let target = try_create(&first).await.unwrap();

    let home = first.stop().await;
    let second = boot_in(home, true, &[], Some(owner()), Agent::KeepsSessions).await;
    assert!(second.available);
    load_from(&second.client, &second.root, &target)
        .await
        .unwrap();
    second.runtime.shutdown().await.unwrap();
}
