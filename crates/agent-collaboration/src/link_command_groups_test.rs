use super::LINK_COMMAND_GROUPS;
use std::collections::BTreeMap;

fn literal_comparisons<'a>(source: &'a str, comparison: &'a str) -> impl Iterator<Item = &'a str> {
    source.split(comparison).skip(1).map(|literal| {
        literal
            .split_once('"')
            .expect("end of the command comparison literal")
            .0
    })
}

#[test]
fn documented_top_level_subcommands_match_the_collaboration_dispatcher() {
    let table: BTreeMap<String, Vec<String>> = serde_json::from_str(include_str!(
        "../../../verification/tooling/cli-subcommands.json"
    ))
    .expect("CLI subcommand table should be a JSON map");
    let entrypoint = include_str!("main.rs");
    let command_predicates = [
        ("approval", include_str!("approval_commands.rs")),
        ("keep_warm", include_str!("keep_warm_commands.rs")),
        ("message", include_str!("message_commands.rs")),
        ("schedule", include_str!("schedule_commands.rs")),
        ("skill", include_str!("skill_command.rs")),
        ("wake", include_str!("wake_commands.rs")),
    ];
    let mut commands: Vec<&str> = LINK_COMMAND_GROUPS.iter().map(|group| group.name).collect();

    // Each delegated classifier used by the entrypoint must contribute its commands.
    // Link groups come from their dispatch table above, and direct routes compare `arg`.
    assert_eq!(
        entrypoint.matches("if agent_collaboration::is_").count(),
        command_predicates.len() + 1,
        "the command table must cover every delegated classifier and the link groups"
    );
    assert!(entrypoint.contains("if agent_collaboration::is_link_command("));
    for (classifier, source) in command_predicates {
        assert!(entrypoint.contains(&format!("if agent_collaboration::is_{classifier}_command(")));
        commands.extend(literal_comparisons(source, "group == \""));
    }
    commands
        .extend(literal_comparisons(entrypoint, "arg == \"").filter(|name| !name.starts_with('-')));
    commands.sort_unstable();

    assert_eq!(commands, table["agent-collaboration"]);
}
