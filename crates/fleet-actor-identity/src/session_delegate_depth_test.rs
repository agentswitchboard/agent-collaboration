use super::MAX_DELEGATE_DEPTH;

/// The skill tells every agent how deep it may go. It is read as it is written.
#[test]
fn the_skill_names_the_depth_that_is_enforced() {
    let skill = include_str!("../../../agent-skills/agent-collaboration/SKILL.md");
    let words = [
        "No level",
        "One level",
        "Two levels",
        "Three levels",
        "Four levels",
    ];
    let depth = words[MAX_DELEGATE_DEPTH];
    assert!(
        skill.contains(&format!("**{depth} of delegates:**")),
        "the skill has to name the depth `{depth}`"
    );
    let named = words
        .iter()
        .filter(|words| skill.contains(&format!("{words} of delegates")));
    assert_eq!(named.count(), 1);
}
