use super::*;

#[test]
fn central_canonical_utf8_known_answer_and_permutations() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../collaboration-central-core/tests/fixtures/workspace-skill-digest.json"
    ))
    .unwrap();
    let mut skills: Vec<WorkspaceSkillSpec> =
        serde_json::from_value(fixture["skills"].clone()).unwrap();
    let canonical = |skills: &[WorkspaceSkillSpec]| {
        canonical_skill_bundle_bytes(skills)
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert_eq!(canonical(&skills), fixture["canonicalHex"]);
    skills.reverse();
    for skill in &mut skills {
        skill.relative_files.reverse();
    }
    assert_eq!(canonical(&skills), fixture["canonicalHex"]);
    let mut second = skills.first().unwrap().clone();
    second.name = "another".into();
    skills.push(second);
    let expected = canonical(&skills);
    skills.reverse();
    assert_eq!(canonical(&skills), expected);
    assert_eq!(canonical(&[]), "00000000");
}
