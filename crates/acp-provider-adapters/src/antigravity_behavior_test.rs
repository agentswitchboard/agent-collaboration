use super::AntigravityAcpBehavior;
use acp_client_runtime::{PreparedCompact, ProviderBehavior, ProviderError, SteerWire};
use session_event_model::{PromptContent, ProviderSubmission, SelectedSkill, SkillInvocationName};

/// Oracle: e-antigravity-real-session.md steering timeline — agy rejects
/// `_session/steering` with -32601 and steers by a concurrent prompt.
#[test]
fn antigravity_steers_by_concurrent_prompt_not_the_router_extension() {
    assert_eq!(
        AntigravityAcpBehavior.steer_wire(),
        SteerWire::ConcurrentPrompt
    );
}

/// Oracle: real-session step 10 — agy advertises the `compact` slash command.
#[test]
fn compaction_is_the_compact_slash_command() {
    let Ok(PreparedCompact::Prompt(content)) = AntigravityAcpBehavior.compact() else {
        panic!("Antigravity compacts by its own command")
    };

    assert_eq!(
        content,
        vec![PromptContent::text("/compact".into()).expect("fixture text")]
    );
}

/// Oracle: D83 and the agy mode list — Router auto is agy's own `auto`, with
/// the ask-first `default` as fallback; never a run-everything mode.
#[test]
fn router_auto_is_antigravitys_own_auto_falling_back_to_default() {
    let auto = AntigravityAcpBehavior.auto_permission_mode();

    assert_eq!(auto.realized_by, Some("auto"));
    assert_eq!(auto.fallback, Some("default"));
}

#[test]
fn slash_commands_pass_through_and_unclassified_skills_are_refused() {
    let behavior: &dyn ProviderBehavior = &AntigravityAcpBehavior;
    let content = vec![PromptContent::text("/review the diff".into()).expect("fixture text")];

    assert_eq!(
        behavior.prepare(ProviderSubmission::plain(content.clone())),
        Ok(content.clone())
    );
    assert_eq!(
        behavior.prepare(ProviderSubmission {
            content,
            selected: vec![SelectedSkill {
                invocation_name: SkillInvocationName::new("review").expect("fixture name"),
            }],
        }),
        Err(ProviderError::SourceUnavailable)
    );
}
