//! One prompt is enough with the installed Claude (T-0284): the program is told a word, its
//! session is closed and opened again, or the Host is started again, and with the next prompt
//! the word reaches the model. Only the model is a stand-in; the home is this test's own.
#![expect(
    clippy::expect_used,
    reason = "A Host or fixture that does not do its part must fail its test."
)]

use super::SETTLING_WAIT;
use super::lifecycle_host::{HostRoot, LifecycleHost, human, private_root};
use super::prompt_loads_session::{close, reopen};
use crate::v10_session_read_serving::whole_way::{
    connection_guard::ConnectionGuard, installed, surroundings,
};
use codex_router_host::ExternalProviderLaunchBinding;
use codex_router_test_support::stand_in_model::StandInModel;
use collaboration_client::ConversationOperationResult;
use collaboration_protocol::{OperationId, ProviderIdentity, SessionRef};
use std::path::Path;

const WORD: &str = "marzipan-4711";

fn claude(home: &Path, model: &str) -> ExternalProviderLaunchBinding {
    let mut binding =
        ExternalProviderLaunchBinding::claude(installed("claude-agent-acp"), Vec::new())
            .expect("Claude binding");
    binding.launch.env_policy = acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist;
    binding.launch.environment = surroundings(home);
    for (name, value) in [
        ("ANTHROPIC_BASE_URL", model),
        ("ANTHROPIC_AUTH_TOKEN", "stand-in-key"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ] {
        let environment = &mut binding.launch.environment;
        environment.push((name.to_owned(), value.to_owned()));
    }
    binding
}

/// Prompts once and gives what the model was sent for it.
async fn prompt(
    host: &LifecycleHost,
    (target, owner): (&SessionRef, &ProviderIdentity),
    (model, guard): (&StandInModel, &ConnectionGuard),
    text: &str,
) -> String {
    model.plan(Vec::new());
    let answer = guard
        .during(host.prompt(target, owner, OperationId::generate(), text, SETTLING_WAIT))
        .await;
    assert!(
        matches!(answer, Ok(ConversationOperationResult::Completed { .. })),
        "{text}: {answer:?}"
    );
    let requests: String = model.requests().iter().map(ToString::to_string).collect();
    assert!(requests.contains(text), "the prompt reached the model");
    requests
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires the installed Claude"]
async fn installed_claude_knows_the_word_after_one_prompt() {
    let folder = tempfile::tempdir().expect("the person's folder");
    let home = folder.path().canonicalize().expect("home");
    let model = StandInModel::start().await;
    let guard = ConnectionGuard::start();
    let seen = (&model, &guard);
    let owner = human("installed-owner");
    let binding = claude(&home, &model.origin());
    let start = |root| {
        LifecycleHost::start_as_given(HostRoot::Owned(root), binding.clone(), "claude-local", None)
    };
    let host = guard.during(start(private_root())).await;
    let target = guard.during(host.create(&owner)).await;
    let session = (&target, &owner);
    prompt(&host, session, seen, &format!("remember {WORD}")).await;

    close(&host, &target, &owner).await;
    reopen(&host, &target, &owner).await;
    let after_reopen = prompt(&host, session, seen, "which word").await;
    let (root, stopped) = host.stop().await;
    let host = guard.during(start(root)).await;
    let after_restart = prompt(&host, session, seen, "which word again").await;
    let (_root, stopped_again) = host.stop().await;

    assert!(after_reopen.contains(WORD), "after a reopen");
    assert!(after_restart.contains(WORD), "after a restart");
    stopped.expect("first Host shutdown");
    stopped_again.expect("second Host shutdown");
}
