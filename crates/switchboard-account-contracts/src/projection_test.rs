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

#[test]
fn bundle_accepts_scripts_and_url_examples_up_to_the_canonical_byte_limit() {
    let script = "#!/bin/sh\necho 'https://example.test/?code=example&key=sample'\n";
    let skill = |content: String| WorkspaceSkillSpec {
        name: "test".into(),
        relative_files: vec![
            WorkspaceSkillFile {
                path: "SKILL.md".into(),
                content,
            },
            WorkspaceSkillFile {
                path: "bin/run".into(),
                content: script.into(),
            },
        ],
    };
    // Count, skill name and file count, two path/content length pairs and paths.
    let overhead = 4 + (8 + 4) + (8 + 8) + (8 + 7) + script.len();
    let mut content = "x".repeat(512 * 1024 - overhead);
    assert_eq!(
        canonical_skill_bundle_bytes(&[skill(content.clone())])
            .unwrap()
            .len(),
        512 * 1024
    );
    content.push('x');
    assert_eq!(
        validate_workspace_skill_bundle(&[skill(content)]),
        Err(Invalid::TooLarge)
    );
}

#[test]
fn relaxing_file_types_keeps_relative_paths_names_and_nul_checks() {
    let validate = |files: &[(&str, &str)]| {
        validate_workspace_skill_bundle(&[WorkspaceSkillSpec {
            name: "test".into(),
            relative_files: files
                .iter()
                .map(|&(path, content)| WorkspaceSkillFile {
                    path: path.into(),
                    content: content.into(),
                })
                .collect(),
        }])
    };
    let entry = ("SKILL.md", "instructions");
    for path in ["../run", "bin/../run", "/run", "bin/\0run", "bin//run"] {
        assert_eq!(validate(&[entry, (path, "")]), Err(Invalid::InvalidPath));
    }
    assert_eq!(validate(&[("run", "")]), Err(Invalid::MissingEntry));
    assert_eq!(
        validate(&[entry, ("run", "\0")]),
        Err(Invalid::UnsafeContent)
    );
    assert_eq!(
        validate(&[entry, ("skill.MD", "")]),
        Err(Invalid::PathCollision)
    );
    assert_eq!(
        validate(&[entry, ("Bin/a", ""), ("bin/b", "")]),
        Err(Invalid::PathCollision)
    );
    assert_eq!(
        validate(&[entry, ("bin", ""), ("bin/run", "")]),
        Err(Invalid::FileShadowsDirectory)
    );
}

#[test]
fn discovery_uses_write_outcome_probe_and_exact_missing_names() {
    use ExtensionDiscoveryStatus::{Failed, Matched, Partial, Unchecked};
    use ProjectionState::{DriftDetected, Projected, Syncing, Unprojected};
    let check = |written_state,
                 observed_at_ms,
                 error: Option<&str>,
                 found: &[&str],
                 status,
                 missing: &[&str]| {
        let observation = ProfileExtensionDiscovery {
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            bundle_revision: 1,
            written_state,
            expected_skill_names: BTreeSet::from(["a".to_owned(), "b".to_owned()]),
            discovered_skill_names: found.iter().map(|name| (*name).to_owned()).collect(),
            observed_at_ms,
            error_code: error.map(str::to_owned),
        };
        assert_eq!(observation.discovery_status(), status, "{observation:?}");
        assert_eq!(
            observation.missing_skill_names().collect::<Vec<_>>(),
            missing
        );
    };
    check(
        ProjectionState::Failed,
        None,
        None,
        &[],
        Failed,
        &["a", "b"],
    );
    check(Unprojected, Some(1), None, &["a", "b"], Unchecked, &[]);
    check(Syncing, Some(1), Some("stale"), &[], Unchecked, &["a", "b"]);
    check(DriftDetected, Some(1), None, &["a"], Unchecked, &["b"]);
    check(Projected, None, None, &[], Unchecked, &["a", "b"]);
    check(Projected, Some(1), Some("probe"), &["a", "b"], Failed, &[]);
    check(Projected, Some(1), None, &["b", "a", "extra"], Matched, &[]);
    check(Projected, Some(1), None, &["b"], Partial, &["a"]);
    check(Projected, Some(1), None, &[], Failed, &["a", "b"]);
}

const WORKSPACE_A: &str = "019abcde-f001-7a23-8b45-6789abcdef22";
const WORKSPACE_B: &str = "019abcde-f001-7a23-8b45-6789abcdef23";

fn evaluate_probe(
    workspace: &str,
    expected: &[&str],
    probe: ExtensionDiscoveryProbe<'_>,
) -> ProfileExtensionDiscovery {
    let write = ProjectionReport {
        state: ProjectionState::Projected,
        revision: 17,
        observed_digest: None,
    };
    let discovery = evaluate_extension_discovery(
        workspace.parse().unwrap(),
        &write,
        expected.iter().map(|name| (*name).to_owned()).collect(),
        probe,
    );
    assert_eq!(discovery.workspace_id.as_str(), workspace);
    assert_eq!(discovery.bundle_revision, 17);
    assert_eq!(discovery.written_state, ProjectionState::Projected);
    discovery
}

#[test]
fn claude_commands_only_describe_the_session_workspace_and_switchboard_plugin() {
    let active = WORKSPACE_A.parse().unwrap();
    let commands = [
        "review",
        "deploy",
        "personal:deploy",
        "other-switchboard:deploy",
        "switchboard:",
        "switchboard:review",
        "switchboard:review",
        "switchboard:deploy:extra",
    ]
    .map(str::to_owned);
    let probe = || ExtensionDiscoveryProbe::Claude {
        observed_at_ms: 81,
        session_workspace_id: &active,
        commands: &commands,
    };
    let here = evaluate_probe(WORKSPACE_A, &["review", "deploy"], probe());
    assert_eq!(here.observed_at_ms, Some(81));
    assert_eq!(
        here.discovered_skill_names,
        BTreeSet::from(["review".to_owned()])
    );
    assert!(here.missing_skill_names().eq(["deploy"]));
    assert_eq!(here.discovery_status(), ExtensionDiscoveryStatus::Partial);
    let elsewhere = evaluate_probe(WORKSPACE_B, &["review"], probe());
    assert_eq!(elsewhere.observed_at_ms, None);
    assert!(elsewhere.discovered_skill_names.is_empty());
    assert_eq!(
        elsewhere.discovery_status(),
        ExtensionDiscoveryStatus::Unchecked
    );
}

#[test]
fn codex_matches_the_directory_under_this_profile_and_full_workspace_id() {
    let paths = [
        "/profile/skills/deploy/SKILL.md".to_owned(),
        format!("/other/skills/switchboard.managed/{WORKSPACE_A}/deploy/SKILL.md"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}0/deploy/SKILL.md"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}/../deploy/SKILL.md"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}/deploy/../../other/SKILL.md"),
        format!(
            "/profile/skills/switchboard.managed/{WORKSPACE_A}/deploy/sub/../../other/SKILL.md"
        ),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}/.hidden/SKILL.md"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}/deploy"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_A}/review/SKILL.md"),
        format!("/profile/skills/switchboard.managed/{WORKSPACE_B}/deploy/SKILL.md"),
    ]
    .map(PathBuf::from);
    let probe = || ExtensionDiscoveryProbe::Codex {
        observed_at_ms: 82,
        codex_home: Path::new("/profile"),
        paths: &paths,
    };
    let a = evaluate_probe(WORKSPACE_A, &["deploy", "review"], probe());
    assert_eq!(a.observed_at_ms, Some(82));
    assert_eq!(
        a.discovered_skill_names,
        BTreeSet::from(["review".to_owned()])
    );
    assert!(a.missing_skill_names().eq(["deploy"]));
    assert_eq!(a.discovery_status(), ExtensionDiscoveryStatus::Partial);
    let b = evaluate_probe(WORKSPACE_B, &["deploy"], probe());
    assert_eq!(
        b.discovered_skill_names,
        BTreeSet::from(["deploy".to_owned()])
    );
    assert_eq!(b.discovery_status(), ExtensionDiscoveryStatus::Matched);
}

#[test]
fn antigravity_matches_complete_workspace_prefixes_and_preserves_long_skill_names() {
    let skill = "review-production-release-readiness";
    let commands = [
        skill.to_owned(),
        format!("switchboard-019abcde-f001-{skill}"),
        format!("switchboard-{WORKSPACE_B}-{skill}"),
        format!("switchboard-{WORKSPACE_A}0-{skill}"),
        format!("switchboard-{WORKSPACE_A}-"),
    ];
    let probe = || ExtensionDiscoveryProbe::Antigravity {
        observed_at_ms: 83,
        commands: &commands,
    };
    let a = evaluate_probe(WORKSPACE_A, &[skill], probe());
    assert_eq!(a.observed_at_ms, Some(83));
    assert!(a.discovered_skill_names.is_empty());
    assert!(a.missing_skill_names().eq([skill]));
    assert_eq!(a.discovery_status(), ExtensionDiscoveryStatus::Failed);
    let b = evaluate_probe(WORKSPACE_B, &[skill], probe());
    assert_eq!(b.discovered_skill_names, BTreeSet::from([skill.to_owned()]));
    assert_eq!(b.discovery_status(), ExtensionDiscoveryStatus::Matched);
}

#[test]
fn an_empty_bundle_still_requires_a_successful_probe_and_a_projected_write() {
    let unchecked = evaluate_probe(WORKSPACE_A, &[], ExtensionDiscoveryProbe::Unchecked);
    assert_eq!(unchecked.observed_at_ms, None);
    assert_eq!(
        unchecked.discovery_status(),
        ExtensionDiscoveryStatus::Unchecked
    );
    let error = evaluate_probe(
        WORKSPACE_A,
        &[],
        ExtensionDiscoveryProbe::Failed {
            observed_at_ms: 0,
            error_code: "timeout",
        },
    );
    assert_eq!(error.observed_at_ms, Some(0));
    assert_eq!(error.error_code.as_deref(), Some("timeout"));
    assert_eq!(error.discovery_status(), ExtensionDiscoveryStatus::Failed);
    let probe = || ExtensionDiscoveryProbe::Antigravity {
        observed_at_ms: 0,
        commands: &[],
    };
    let empty = evaluate_probe(WORKSPACE_A, &[], probe());
    assert_eq!(empty.discovery_status(), ExtensionDiscoveryStatus::Matched);
    for (state, expected) in [
        (ProjectionState::Failed, ExtensionDiscoveryStatus::Failed),
        (
            ProjectionState::Unprojected,
            ExtensionDiscoveryStatus::Unchecked,
        ),
        (
            ProjectionState::Syncing,
            ExtensionDiscoveryStatus::Unchecked,
        ),
        (
            ProjectionState::DriftDetected,
            ExtensionDiscoveryStatus::Unchecked,
        ),
    ] {
        let write = ProjectionReport {
            state,
            revision: 7,
            observed_digest: None,
        };
        let discovery = evaluate_extension_discovery(
            WORKSPACE_A.parse().unwrap(),
            &write,
            BTreeSet::new(),
            probe(),
        );
        assert_eq!(discovery.discovery_status(), expected);
    }
}
