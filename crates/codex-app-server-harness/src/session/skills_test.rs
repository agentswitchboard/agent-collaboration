use super::*;

fn advertised(name: &str) -> Value {
    json!({"name":name,"enabled":true,"path":format!("/local/{name}/SKILL.md"),
           "description":"long description","scope":"repo"})
}

#[test]
fn only_current_enabled_unambiguous_skills_get_dispatch_paths() {
    let mut disabled = advertised("disabled");
    disabled["enabled"] = json!(false);
    let mut active = advertised("active");
    active["shortDescription"] = json!("short");
    let mut duplicate = advertised("duplicate");
    duplicate["path"] = json!("/other/SKILL.md");
    let mut system = advertised("system");
    system["scope"] = json!("admin");
    system["interface"] = json!({"shortDescription":"system short"});
    let response = json!({"data":[
        {"cwd":"/other","skills":[advertised("unrelated")],"errors":[]},
        {"cwd":"/repo","skills":[disabled,active,advertised("duplicate"),duplicate,
            advertised("bad name"),system,advertised("plain")],
         "errors":[{"path":"/local/failed/SKILL.md","message":"private diagnostic"}]}
    ]});

    let (paths, view) = inventory(response, Path::new("/repo"));

    let SkillView::Available { skills, errors } = view else {
        panic!("expected the current skill inventory")
    };
    assert_eq!(paths.len(), 3);
    assert_eq!(
        paths.get("active").unwrap(),
        Path::new("/local/active/SKILL.md")
    );
    assert!(
        skills
            .iter()
            .all(|skill| paths.contains_key(skill.invocation_name.as_str()))
    );
    assert_eq!(
        skills
            .iter()
            .map(|s| (s.invocation_name.as_str(), s.description.as_str(), s.scope))
            .collect::<Vec<_>>(),
        [
            ("active", "short", ProviderSkillScope::Repo),
            ("system", "system short", ProviderSkillScope::System),
            ("plain", "long description", ProviderSkillScope::Repo),
        ]
    );
    assert_eq!(
        errors
            .iter()
            .map(|error| (error.advertised_name.as_str(), error.reason))
            .collect::<Vec<_>>(),
        [
            ("failed", SkillRowErrorReason::MalformedMetadata),
            ("duplicate", SkillRowErrorReason::AmbiguousName),
            ("bad name", SkillRowErrorReason::UninvocableName),
        ]
    );
}

#[test]
fn inventory_caps_client_and_wire_views_together() {
    let skills: Vec<_> = (0..=1024)
        .map(|i| advertised(&format!("skill-{i}")))
        .collect();
    let (paths, view) = inventory(
        json!({"data":[{"cwd":"/repo","skills":skills,"errors":[]}]}),
        Path::new("/repo"),
    );
    assert_eq!(paths.len(), 1024);
    assert!(!paths.contains_key("skill-1024"));
    assert!(matches!(view,SkillView::Available {skills,..} if skills.len()==1024));
}

#[test]
fn malformed_discovery_does_not_publish_partial_paths() {
    let (paths, view) = inventory(
        json!({"data":[{"cwd":"/repo","skills":[advertised("ok"),{}],"errors":[]}]}),
        Path::new("/repo"),
    );
    assert!(paths.is_empty());
    assert_eq!(
        view,
        SkillView::Unavailable(SkillSourceError::MalformedMetadata)
    );
}
