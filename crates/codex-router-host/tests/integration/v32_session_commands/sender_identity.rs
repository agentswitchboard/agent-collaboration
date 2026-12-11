//! Who a prompt is from (D43, B2), through the command owner's port and the real adapter: a
//! person whose workspace ticket may drive a workspace-bound session is admitted, and the
//! session's user message names that person, never the Mac's owner; the local owner's prompt
//! names the owner.
//!
//! Not checked here: the adapter's B2 identity (`ProviderIdentity::Human` "person:<id>" for a
//! ticket holder, `local_owner` for the owner) is the prompt's `requested_by`, which the
//! supervisor keeps only as the approval context's requester (`remember_approval`). The prompt
//! the agent reads and the operation's admission do not carry it, and the Host's request
//! policy does not read it, so this composition offers no public place to observe it.

use super::commands::{auto, driver, local_owner, person, start, started, workspace};
use super::rig::{FixtureAgent, user_sender};

const FROM_OWNER: &str = "from the Mac's owner";
const FROM_DRIVER: &str = "from a workspace driver";

/// Oracle: D43 (a ticket that may drive the session's workspace drives it) and B2 (a ticket
/// holder is never shown as the owner): each prompt starts a turn and reaches the agent once,
/// and each saved user message names its own sender.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_driver_is_named_as_themself_and_the_owner_as_the_owner() {
    // Arrange: a local-only session and a session bound to the driver's workspace.
    let rig = start(FixtureAgent::Steering, 2).await;
    let (owned, shared) = (rig.session(1), rig.session(2));
    let workspace_id = workspace(1);
    rig.bind_workspace(&shared, &workspace_id).await;
    let owner = local_owner(person(1));
    let person_driver = driver(person(2), &workspace_id);

    // Act
    let (owner_request, owner_ending) = rig.send(&owner, 1, auto(FROM_OWNER)).await;
    let (driver_request, driver_ending) = rig.send(&person_driver, 2, auto(FROM_DRIVER)).await;
    rig.until_agent_read("session/prompt", 2).await;
    let owner_items = rig.logged_user_items(&owned, &owner_request).await;
    let driver_items = rig.logged_user_items(&shared, &driver_request).await;
    let owner_prompts = rig.agent_read("session/prompt", Some(FROM_OWNER));
    let driver_prompts = rig.agent_read("session/prompt", Some(FROM_DRIVER));
    rig.release("release");
    rig.shutdown().await;

    // Assert
    started(&owner_ending);
    started(&driver_ending);
    assert_eq!((owner_prompts, driver_prompts), (1, 1));
    let owner_senders: Vec<_> = owner_items.iter().map(user_sender).collect();
    let driver_senders: Vec<_> = driver_items.iter().map(user_sender).collect();
    assert_eq!(owner_senders, [Some(person(1).as_str())]);
    assert_eq!(
        driver_senders,
        [Some(person(2).as_str())],
        "the driver's message names the driver, not the owner"
    );
}
