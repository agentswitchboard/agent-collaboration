use super::*;
use std::{fs as disk, os::unix::fs::MetadataExt};
use switchboard_account_contracts::{WorkspacePluginManifest, WorkspaceSkillFile};
use workspace_ids::WorkspaceId;

fn workspace(n: u8) -> WorkspaceId {
    format!("019ac19f-aa00-7000-8000-{n:012x}").parse().unwrap()
}

fn bundle(revision: u64, names: &[&str]) -> WorkspaceSkillBundle {
    let skills = names
        .iter()
        .map(|name| WorkspaceSkillSpec {
            name: (*name).into(),
            relative_files: vec![
                WorkspaceSkillFile {
                    path: "SKILL.md".into(),
                    content: format!("# {name} {revision}"),
                },
                WorkspaceSkillFile {
                    path: "scripts/run".into(),
                    content: "#!/bin/sh\nprintf 'fixture'\n".into(),
                },
                WorkspaceSkillFile {
                    path: "data.json".into(),
                    content: "{\"url\":\"https://example.invalid/?code=1\"}".into(),
                },
            ],
        })
        .collect::<Vec<_>>();
    WorkspaceSkillBundle {
        revision,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    }
}

#[test]
fn explicit_sync_pins_a_complete_idempotent_plugin_and_isolates_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (a, b) = (workspace(1), workspace(2));
    assert!(workspace_plugin_paths(root, &a).unwrap().is_empty());
    let original = bundle(7, &["beta", "alpha"]);
    let synced = sync_workspace_bundle(root, &a, &original).unwrap();
    assert_eq!(synced.state, ProjectionState::Projected);
    assert_eq!(
        synced.observed_digest.as_ref(),
        Some(&original.expected_digest)
    );
    let first = root.join("workspace-plugins").join(a.as_str());
    assert_eq!(
        workspace_plugin_paths(root, &a).unwrap(),
        std::slice::from_ref(&first)
    );
    let manifest =
        WorkspacePluginManifest::from_json(&disk::read(first.join("manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest.workspace_id, a);
    assert_eq!(manifest.bundle_revision, 7);
    assert_eq!(manifest.digest, original.expected_digest);
    assert_eq!(manifest.expected_skill_names, ["alpha", "beta"]);
    assert_eq!(
        disk::read_to_string(first.join(".claude-plugin/plugin.json")).unwrap(),
        r#"{"name":"switchboard","version":"0.0.7"}"#
    );
    let script = first.join("skills/alpha/scripts/run");
    let inode = script.metadata().unwrap().ino();
    assert_eq!(script.metadata().unwrap().mode() & 0o777, 0o755);
    assert_eq!(
        first
            .join("skills/alpha/data.json")
            .metadata()
            .unwrap()
            .mode()
            & 0o777,
        0o644
    );
    let output = std::process::Command::new(&script).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"fixture");
    sync_workspace_bundle(root, &a, &original).unwrap();
    assert_eq!(script.metadata().unwrap().ino(), inode);
    sync_workspace_bundle(root, &b, &bundle(8, &["alpha"])).unwrap();
    assert_eq!(
        workspace_plugin_paths(root, &a).unwrap(),
        std::slice::from_ref(&first)
    );
    assert_eq!(synced_workspaces(root).unwrap().len(), 2);
    let other = workspace_plugin_paths(root, &b).unwrap().pop().unwrap();
    assert_ne!(first, other);
    for conflict in [bundle(6, &["beta"]), bundle(7, &["different"])] {
        assert!(matches!(
            sync_workspace_bundle(root, &a, &conflict),
            Err(Error::RevisionConflict)
        ));
        assert_eq!(script.metadata().unwrap().ino(), inode);
    }
    sync_workspace_bundle(root, &a, &bundle(9, &["beta"])).unwrap();
    assert!(!script.exists());
    assert!(other.join("skills/alpha/scripts/run").is_file());
    assert_eq!(synced_workspaces(root).unwrap()[0].bundle.revision, 9);
}

#[test]
fn failed_staging_and_bad_inputs_leave_the_pinned_workspace_intact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let id = workspace(1);
    sync_workspace_bundle(root, &id, &bundle(1, &["first"])).unwrap();
    let mut bad = bundle(2, &["second"]);
    bad.expected_digest = "0".repeat(128);
    assert!(matches!(
        sync_workspace_bundle(root, &id, &bad),
        Err(Error::DigestMismatch)
    ));
    bad.skills[0].relative_files[1].path = "../escape".into();
    assert!(matches!(
        sync_workspace_bundle(root, &id, &bad),
        Err(Error::InvalidBundle(_))
    ));
    let path = workspace_plugin_paths(root, &id).unwrap().pop().unwrap();
    let result = tree::replace_directory(&path, |next| {
        disk::write(next.join("manifest.json"), "partial")?;
        Err(Error::Manifest)
    });
    assert!(matches!(result, Err(Error::Manifest)));
    assert_eq!(synced_workspaces(root).unwrap()[0].bundle.revision, 1);
    assert_eq!(disk::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn launch_uses_the_pinned_manifest_and_claude_never_reads_the_skill_tree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let id = workspace(1);
    let original = bundle(1, &["first"]);
    sync_workspace_bundle(root, &id, &original).unwrap();
    let path = workspace_plugin_paths(root, &id).unwrap().pop().unwrap();
    disk::write(path.join("skills/first/SKILL.md"), "local text").unwrap();
    let current = synced_workspaces(root).unwrap().pop().unwrap();
    assert_eq!(current.bundle.expected_digest, original.expected_digest);
    let skills = root.join("profile/skills");
    assert!(matches!(
        sync_codex_skills(&skills, &current),
        Err(Error::DigestMismatch)
    ));
    assert!(!skills.exists());
    disk::rename(path.join("skills"), path.join("unavailable")).unwrap();
    disk::remove_file(path.join(".claude-plugin/plugin.json")).unwrap();
    assert_eq!(
        workspace_plugin_paths(root, &id).unwrap(),
        std::slice::from_ref(&path)
    );
    assert!(synced_workspaces(root).is_err());
    sync_workspace_bundle(root, &id, &original).unwrap();
    assert_eq!(
        disk::read_to_string(path.join("skills/first/SKILL.md")).unwrap(),
        "# first 1"
    );
}

#[test]
fn both_launch_paths_reject_malformed_wrong_workspace_and_zero_revision_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let id = workspace(1);
    let original = bundle(1, &["first"]);
    sync_workspace_bundle(root, &id, &original).unwrap();
    let path = workspace_plugin_paths(root, &id).unwrap().pop().unwrap();
    let wrong = WorkspacePluginManifest::for_bundle(&workspace(2), &original);
    let mut zero = WorkspacePluginManifest::for_bundle(&id, &original);
    zero.bundle_revision = 0;
    for bytes in [
        b"{}".to_vec(),
        wrong.to_json().unwrap(),
        zero.to_json().unwrap(),
    ] {
        disk::write(path.join("manifest.json"), bytes).unwrap();
        assert!(matches!(synced_workspaces(root), Err(Error::Manifest)));
        assert!(matches!(
            workspace_plugin_paths(root, &id),
            Err(Error::Manifest)
        ));
    }
}

#[test]
fn concurrent_replacements_preserve_manual_files_and_detect_content_drift() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manual = root.join("manual");
    disk::write(&manual, b"keep").unwrap();
    std::thread::scope(|scope| {
        for revision in 1..=5 {
            scope.spawn(move || {
                let input = bundle(revision, &["demo"]);
                assert_eq!(
                    apply_workspace_skill_bundle(root, &input).unwrap(),
                    projected(&input)
                );
            });
        }
    });
    let final_bundle = bundle(6, &["demo"]);
    apply_workspace_skill_bundle(root, &final_bundle).unwrap();
    let file = root.join(MANAGED).join("demo/SKILL.md");
    disk::hard_link(&file, root.join("alias")).unwrap();
    disk::write(&file, "changed").unwrap();
    let drift = inspect_workspace_skill_projection(root, 6, &final_bundle.expected_digest).unwrap();
    assert_eq!(drift.state, ProjectionState::DriftDetected);
    assert_ne!(
        drift.observed_digest.as_ref(),
        Some(&final_bundle.expected_digest)
    );
    apply_workspace_skill_bundle(root, &final_bundle).unwrap();
    assert_eq!(disk::read_to_string(root.join("alias")).unwrap(), "changed");
    assert_eq!(disk::read_to_string(file).unwrap(), "# demo 6");
    apply_workspace_skill_bundle(root, &bundle(7, &[])).unwrap();
    assert_eq!(disk::read_dir(root.join(MANAGED)).unwrap().count(), 0);
    assert_eq!(disk::read(manual).unwrap(), b"keep");
}
