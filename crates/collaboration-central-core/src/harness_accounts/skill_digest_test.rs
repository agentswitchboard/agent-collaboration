use super::*;

#[test]
fn content_digest_matches_the_shared_vector_independent_of_input_order() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vector {
        skills: Vec<WorkspaceSkillEntryWire>,
        canonical_hex: String,
        sha512: String,
    }
    let mut vector: Vector = serde_json::from_str(include_str!(
        "../../tests/fixtures/workspace-skill-digest.json"
    ))
    .unwrap();
    let bytes = canonical(&vector.skills).unwrap();
    assert_eq!(
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        vector.canonical_hex
    );
    assert_eq!(digest(&vector.skills).unwrap().as_str(), vector.sha512);
    vector.skills[0].relative_files.reverse();
    assert_eq!(digest(&vector.skills).unwrap().as_str(), vector.sha512);
    let mut another = vector.skills[0].clone();
    another.name = "alpha".into();
    vector.skills.push(another);
    let both = digest(&vector.skills).unwrap();
    vector.skills.reverse();
    assert_eq!(digest(&vector.skills).unwrap(), both);
    vector.skills[0].relative_files[0].content.push('!');
    assert_ne!(digest(&vector.skills).unwrap(), both);
}
