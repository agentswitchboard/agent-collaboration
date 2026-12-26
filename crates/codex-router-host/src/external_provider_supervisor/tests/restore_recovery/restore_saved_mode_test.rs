//! A reopened session is asked for its saved permission mode again, also when
//! the agent reopens it in the mode it falls back to.

use super::*;
use crate::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
use acp_client_runtime::ProviderBehavior;
use acp_provider_adapters::{AntigravityAcpBehavior, ClaudeAcpBehavior, ClaudeSkillSource};
use provider_session_machines::{
    ProviderSettingKind,
    session_owner::{ObservationCause, PermissionModeReason},
};
use serde_json::{Value, json};

/// An agent that realizes the Router's auto with its own `auto`, and the
/// ask-first mode it falls back to.
struct AgentWithFallback {
    behavior: Arc<dyn ProviderBehavior>,
    fallback: &'static str,
}

fn agents_with_fallback() -> [AgentWithFallback; 2] {
    [
        AgentWithFallback {
            behavior: Arc::new(AntigravityAcpBehavior::default()),
            fallback: "default",
        },
        AgentWithFallback {
            behavior: Arc::new(ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated)),
            fallback: "acceptEdits",
        },
    ]
}

/// What the reopened session shows once a prompt has been answered in it.
#[derive(Debug, Eq, PartialEq)]
struct ReopenedMode {
    mode: Option<String>,
    cause: Option<ObservationCause>,
    reason: Option<PermissionModeReason>,
}

fn mode_catalogue(current: &str, fallback: &str) -> Value {
    json!({"configOptions": [{
        "id": "mode", "name": "Mode", "category": "mode", "type": "select",
        "currentValue": current,
        "options": [{"value": fallback, "name": fallback}, {"value": "auto", "name": "auto"}],
    }]})
}

/// Reopens a session saved with auto. The agent reopens it in `loaded` and
/// answers the one mode request it must then receive with `answered`; with
/// `None`, any mode request fails the script. A prompt must still be answered.
async fn reopen_session_saved_with_auto(
    agent: &AgentWithFallback,
    loaded: &str,
    answered: Option<&str>,
) -> ReopenedMode {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let mut store = rig.store().await;
    let mut record = store
        .session_record(&rig.target)
        .await
        .expect("read session setup")
        .expect("seeded session");
    record.resume.requested_mode = Some("auto".to_owned());
    store.record_session(&record).await.expect("save auto");

    let session = json!({"sessionId": rig.target.session_id});
    let mut script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}}),
        )
        .expect_request("load", "session/load", session.clone())
        .respond("load", mode_catalogue(loaded, agent.fallback));
    if let Some(answered) = answered {
        script = script
            .expect_request(
                "mode",
                "session/set_config_option",
                json!({"sessionId": rig.target.session_id, "configId": "mode", "value": "auto"}),
            )
            .respond("mode", mode_catalogue(answered, agent.fallback));
    }
    let script = script
        .expect_request("prompt", "session/prompt", session)
        .respond("prompt", json!({"stopReason": "end_turn"}));
    let (host, _hub) = bind_scripted_provider(
        binding(),
        script.launch(),
        Arc::new(Mutex::new(store)),
        agent.behavior.clone(),
        rig.clock.clone(),
    )
    .await
    .expect("scripted agent");

    rig.assert_loads(&host).await;
    let prompt = OperationId::generate();
    host.prompt(rig.prompt_request(prompt.clone(), "still usable"))
        .await
        .expect("prompt admitted");
    host.wait(wait_request(prompt))
        .await
        .expect("the agent got the expected mode requests, then answered the prompt");

    let owner = host.session_owner_for(&rig.target).expect("live owner");
    let mode = owner
        .catalog()
        .await
        .expect("live catalogue")
        .effective_settings()
        .mode;
    let snapshot = owner.snapshots().borrow().clone();
    let cause = snapshot
        .last_restore
        .expect("settled restore")
        .observed
        .get(&ProviderSettingKind::Mode)
        .and_then(|evidence| evidence.cause);
    host.shutdown().await.expect("fixture shutdown");
    ReopenedMode {
        mode,
        cause,
        reason: snapshot.mode_reason,
    }
}

#[tokio::test]
async fn a_session_reopened_in_its_fallback_mode_is_put_back_in_auto() {
    for agent in agents_with_fallback() {
        let reopened = reopen_session_saved_with_auto(&agent, agent.fallback, Some("auto")).await;
        assert_eq!(
            reopened,
            ReopenedMode {
                mode: Some("auto".to_owned()),
                cause: None,
                reason: None,
            },
            "reopened in {}",
            agent.fallback,
        );
    }
}

#[tokio::test]
async fn an_agent_that_answers_auto_with_its_fallback_stays_usable_and_says_so() {
    for agent in agents_with_fallback() {
        let reopened =
            reopen_session_saved_with_auto(&agent, agent.fallback, Some(agent.fallback)).await;
        assert_eq!(
            reopened,
            ReopenedMode {
                mode: Some(agent.fallback.to_owned()),
                cause: Some(ObservationCause::FellBack),
                reason: Some(PermissionModeReason::AgentFellBack),
            },
        );
    }
}

#[tokio::test]
async fn a_session_reopened_in_auto_is_not_asked_for_it_again() {
    for agent in agents_with_fallback() {
        let reopened = reopen_session_saved_with_auto(&agent, "auto", None).await;
        assert_eq!(
            reopened,
            ReopenedMode {
                mode: Some("auto".to_owned()),
                cause: None,
                reason: None,
            },
            "fallback {}",
            agent.fallback,
        );
    }
}
