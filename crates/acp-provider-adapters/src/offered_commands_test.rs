use crate::{AntigravityAcpBehavior, ClaudeAcpBehavior, ClaudeSkillSource, CursorAcpBehavior};
use acp_client_runtime::{ProviderBehavior, ProviderCommand, ProviderUpdate};
use serde_json::json;
use session_event_model::SkillView;

#[test]
fn each_agent_separates_its_commands_and_preserves_the_input_hint() {
    let update = ProviderUpdate::Commands {
        metadata: Some(json!({"codexRouter":{"skillStatus":"available"}})),
        commands: vec![
            ProviderCommand {
                invocation_name: "review".into(),
                description: "Review (project skill)".into(),
                input_hint: None,
                metadata: Some(json!({"codexRouter":{"kind":"skill"}})),
            },
            ProviderCommand {
                invocation_name: "run".into(),
                description: "Run (project)".into(),
                input_hint: Some("task".into()),
                metadata: None,
            },
        ],
    };
    let claude = ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated);
    for agent in [&claude as &dyn ProviderBehavior, &CursorAcpBehavior] {
        let facts = agent.observe(update.clone()).unwrap();
        assert!(
            matches!(facts.skill_view, Some(SkillView::Available { skills, .. }) if skills.len()==1 && skills[0].invocation_name.as_str()=="review")
        );
        assert_eq!(facts.offered_commands.len(), 1);
        assert_eq!(facts.offered_commands[0].name, "run");
        assert_eq!(
            facts.offered_commands[0].input_hint.as_deref(),
            Some("task")
        );
    }
    let facts = AntigravityAcpBehavior.observe(update).unwrap();
    assert!(matches!(facts.skill_view, Some(SkillView::Unavailable(_))));
    assert_eq!(
        facts
            .offered_commands
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["review", "run"]
    );
}
