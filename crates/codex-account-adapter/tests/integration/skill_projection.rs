//! Public home-manager journey across the five independently owned profile layouts.
use super::profile;
use antigravity_account_adapter::AntigravityHomeManager;
use claude_account_adapter::ClaudeHomeManager;
use codex_account_adapter::CodexHomeManager;
use cursor_account_adapter::CursorProfileHomeManager;
use grok_account_adapter::GrokProfileHomeManager;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{
    AccountHarnessKind as Harness, AccountProfile, AdapterPortError, ProfileHomeKind,
    ProjectionReport, ProjectionState, WorkspaceSkillBundle as Bundle,
    WorkspaceSkillFile as Document, WorkspaceSkillSpec as Skill, validate_workspace_skill_bundle,
};
use switchboard_credential_custody::skill_projection::{
    SkillProjectionError, apply_workspace_skill_bundle, workspace_skill_bundle_digest as digest,
};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    mode(&root, 0o700);
    (dir, root)
}

fn mode(path: &Path, value: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(value)).unwrap();
}

fn central() -> (Vec<Skill>, String) {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../collaboration-central-core/tests/fixtures/workspace-skill-digest.json"
    ))
    .unwrap();
    (
        serde_json::from_value(fixture["skills"].clone()).unwrap(),
        fixture["sha512"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn mac_sha512_agrees_with_central_including_utf8() {
    let (mut skills, expected) = central();
    assert_eq!(
        expected,
        "e4736b45bf707b53a5ac63019145c038663d939d0cc35ff59ccb428ffceaa8a7d661e6b4b52c85e2a4610ab89c430d0a457ae0c7f6ed3e9adb14c8d65a6b27c2"
    );
    assert_eq!(digest(&skills).unwrap(), expected);
    skills[0].relative_files.reverse();
    assert_eq!(digest(&skills).unwrap(), expected);
    skills[0].relative_files[0].content.replace_range(..1, "C");
    assert_ne!(digest(&skills).unwrap(), expected);
}

fn document(path: &str, content: &str) -> Document {
    Document {
        path: path.into(),
        content: content.into(),
    }
}
fn bundle(revision: u64) -> Bundle {
    let (mut skills, _) = central();
    if revision == 1 {
        skills.push(Skill {
            name: "obsolete".into(),
            relative_files: vec![document("SKILL.md", "old")],
        });
    }
    let expected_digest = digest(&skills).unwrap();
    skills.reverse();
    Bundle {
        revision,
        expected_digest,
        skills,
    }
}

type Outcome = Result<ProjectionReport, AdapterPortError>;
trait Target {
    fn apply(&self, profile: &AccountProfile, bundle: &Bundle) -> Outcome;
    fn inspect(&self, profile: &AccountProfile, bundle: &Bundle) -> Outcome;
    fn roots(&self, profile: &AccountProfile) -> Result<Vec<PathBuf>, ()>;
}
macro_rules! targets {
    ($($manager:ty),*)=>{$(
        impl Target for $manager{
            fn apply(&self,p:&AccountProfile,b:&Bundle)->Outcome{self.apply_workspace_skill_bundle(p,b)}
            fn inspect(&self,p:&AccountProfile,b:&Bundle)->Outcome{self.inspect_workspace_skill_projection(p,b.revision,&b.expected_digest)}
            fn roots(&self,p:&AccountProfile)->Result<Vec<PathBuf>,()>{self.profile_skill_read_only_roots(p).map_err(|_|())}
        }
    )*};
}
targets!(
    CodexHomeManager,
    ClaudeHomeManager,
    AntigravityHomeManager,
    CursorProfileHomeManager,
    GrokProfileHomeManager
);

struct Lane {
    manager: Box<dyn Target>,
    account: AccountProfile,
    home: PathBuf,
}

fn lanes(ambient: &Path) -> Vec<Lane> {
    let root = ambient.join("r");
    fs::create_dir(&root).unwrap();
    mode(&root, 0o700);
    let targets: [(Harness, Box<dyn Target>, &str); 5] = [
        (
            Harness::Codex,
            Box::new(CodexHomeManager::for_router_root(&root, ambient.join(".codex")).unwrap()),
            "harness-profiles",
        ),
        (
            Harness::Claude,
            Box::new(ClaudeHomeManager::for_router_root(&root, ambient.join(".claude")).unwrap()),
            "accounts/claude",
        ),
        (
            Harness::Antigravity,
            Box::new(
                AntigravityHomeManager::for_router_root(&root, ambient.join(".gemini")).unwrap(),
            ),
            "accounts/antigravity",
        ),
        (
            Harness::Cursor,
            Box::new(CursorProfileHomeManager::new(&root, ambient).unwrap()),
            "harness-profiles/cursor",
        ),
        (
            Harness::GrokBuild,
            Box::new(GrokProfileHomeManager::new(&root, ambient).unwrap()),
            "harness-profiles/grok",
        ),
    ];
    targets
        .into_iter()
        .map(|(harness, manager, dir)| {
            let mut account = profile(1);
            account.harness = harness;
            let parent = root.join(dir).join(String::from(account.profile_id));
            let home = match harness {
                Harness::Claude => parent.join("config"),
                Harness::Antigravity => parent.join("home/.gemini/antigravity-cli"),
                Harness::Codex | Harness::Cursor | Harness::GrokBuild => parent,
            };
            Lane {
                manager,
                account,
                home,
            }
        })
        .collect()
}

fn file_snapshot(path: &Path) -> (u64, i64, i64, Vec<u8>) {
    let meta = fs::symlink_metadata(path).unwrap();
    assert!(meta.is_file());
    (
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        fs::read(path).unwrap(),
    )
}

#[test]
fn every_adapter_reconciles_the_exact_tree_without_rewriting_or_touching_manual_files() {
    let (_temp, ambient) = fixture();
    let first = bundle(1);
    let second = bundle(2);
    for Lane {
        manager,
        account,
        home,
    } in lanes(&ambient)
    {
        let root = home.join("skills");
        manager.roots(&account).unwrap();
        let manual = root.join("manual.md");
        fs::write(&manual, b"manual").unwrap();
        let before = file_snapshot(&manual);
        let managed = root.join("switchboard.managed");
        let snapshot = || {
            first
                .skills
                .iter()
                .flat_map(|skill| {
                    skill.relative_files.iter().map(|file| {
                        let path = managed.join(&skill.name).join(&file.path);
                        let stamp = file_snapshot(&path);
                        assert_eq!(stamp.3, file.content.as_bytes());
                        assert_eq!(path.metadata().unwrap().mode() & 0o7777, 0o600);
                        stamp
                    })
                })
                .collect::<Vec<_>>()
        };
        let expected = ProjectionReport {
            state: ProjectionState::Projected,
            revision: 1,
            observed_digest: Some(first.expected_digest.clone()),
        };
        assert_eq!(manager.apply(&account, &first).unwrap(), expected);
        assert_eq!(manager.inspect(&account, &first).unwrap(), expected);
        assert_eq!(fs::read_dir(&managed).unwrap().count(), 2);
        let files = snapshot();
        assert_eq!(files.len(), 3);
        assert_eq!(manager.apply(&account, &first).unwrap(), expected);
        assert_eq!(snapshot(), files);
        assert_eq!(
            manager.apply(&account, &second).unwrap().state,
            ProjectionState::Projected
        );
        assert!(!managed.join("obsolete").exists());
        assert_eq!(fs::read_dir(&managed).unwrap().count(), 1);
        assert_eq!(
            fs::read(managed.join("demo/SKILL.md")).unwrap(),
            b"# Demo\n"
        );
        assert_eq!(
            fs::read_to_string(managed.join("demo/references/note.txt")).unwrap(),
            "café\n"
        );
        assert_eq!(file_snapshot(&manual), before);
        fs::write(managed.join("demo/SKILL.md"), "drift").unwrap();
        assert_eq!(
            manager.inspect(&account, &second).unwrap().state,
            ProjectionState::DriftDetected
        );
    }
}

#[test]
fn rejected_profiles_never_provision_and_one_failed_harness_leaves_four_projected() {
    let (_dir, ambient) = fixture();
    let targets = lanes(&ambient);
    let input = bundle(2);
    for lane in &targets {
        let mut wrong = lane.account.clone();
        wrong.home = ProfileHomeKind::DefaultHome;
        assert_eq!(
            lane.manager.apply(&wrong, &input),
            Err(AdapterPortError::NotSupported)
        );
        wrong.home = ProfileHomeKind::ManagedIsolated;
        wrong.harness = if wrong.harness == Harness::Claude {
            Harness::Codex
        } else {
            Harness::Claude
        };
        assert_eq!(
            lane.manager.apply(&wrong, &input),
            Err(AdapterPortError::NotSupported)
        );
        assert!(lane.manager.inspect(&wrong, &input).is_err());
    }
    assert_eq!(fs::read_dir(ambient.join("r")).unwrap().count(), 0);
    let failed = &targets[2];
    failed.manager.roots(&failed.account).unwrap();
    let bad = failed.home.join("skills");
    fs::remove_dir(&bad).unwrap();
    symlink(&ambient, &bad).unwrap();
    let outcomes: Vec<_> = targets
        .iter()
        .map(|lane| lane.manager.apply(&lane.account, &input))
        .collect();
    for (lane, result) in targets.iter().zip(outcomes) {
        let report = result.unwrap();
        if lane.account.harness == Harness::Antigravity {
            assert_eq!(report.state, ProjectionState::Failed);
            assert_eq!(report.observed_digest, None);
            assert!(!ambient.join("switchboard.managed").exists());
            assert!(!ambient.join(".switchboard.managed.lock").exists());
        } else {
            assert_eq!(report.state, ProjectionState::Projected);
            assert_eq!(
                fs::read(lane.home.join("skills/switchboard.managed/demo/SKILL.md")).unwrap(),
                b"# Demo\n"
            );
        }
    }
}

#[test]
fn exact_active_profile_paths_and_only_safe_ambient_skills() {
    let (_guard, ambient) = fixture();
    let targets = lanes(&ambient);
    let shared = ambient.join(".agents/skills");
    for Lane {
        manager,
        account,
        home,
    } in &targets
    {
        let mut sibling = profile(2);
        sibling.harness = account.harness;
        manager.roots(&sibling).unwrap();
        let mut expected = vec![home.join("skills")];
        if matches!(
            account.harness,
            Harness::Claude | Harness::Antigravity | Harness::Cursor
        ) {
            expected.push(home.join("plugins"));
        }
        assert_eq!(manager.roots(account).unwrap(), expected);
        assert!(!shared.exists());
        fs::create_dir_all(&shared).unwrap();
        expected.push(shared.clone());
        for permission in [0o755, 0o700] {
            mode(&shared, permission);
            assert_eq!(manager.roots(account).unwrap(), expected);
        }
        for permission in [0o775, 0o777] {
            mode(&shared, permission);
            assert!(manager.roots(account).is_err());
        }
        fs::remove_dir(&shared).unwrap();
        symlink(home.join("skills"), &shared).unwrap();
        assert!(manager.roots(account).is_err());
        fs::remove_file(&shared).unwrap();
    }
}

#[test]
fn hostile_skill_inputs_are_rejected_before_any_disk_effect() {
    use hegel::generators as gs;
    use reach_test_support::ReachTracker;
    let labels = [
        "valid",
        "name traversal",
        "name nul",
        "unicode",
        "case",
        "file shadow",
        "path traversal",
        "absolute",
        "backslash",
        "path nul",
        "shebang",
        "userinfo",
        "token",
        "missing",
        "too large",
        "duplicate",
        "suffix",
        "folder case",
        "unicode path",
        "fragment",
        "long name",
        "long path",
        "content nul",
        "dot",
    ];
    let mut reach = ReachTracker::new(&labels);
    let (_temp, root) = fixture();
    let mut cases = 0;
    hegel::Hegel::new(|case| {
        let seed = case.draw(gs::integers::<u32>());
        let name = format!("docs-{seed}");
        let mut skill = Skill {
            name: name.clone(),
            relative_files: vec![
                document("SKILL.md", "description"),
                document(&format!("refs/{seed}.txt"), "public"),
            ],
        };
        let index = usize::from(
            case.draw(gs::integers::<u8>().max_value(u8::try_from(labels.len() - 1).unwrap())),
        );
        let label = labels[index];
        // Construct exactly one contract violation in an otherwise valid tree.
        // Expected acceptance is determined by the draw, independently of the validator.
        let file = &mut skill.relative_files[1];
        match label {
            "valid" => file.content = format!("https://docs.test/{seed}?page=1"),
            "name traversal" => skill.name = format!("{name}..x"),
            "name nul" => skill.name.push('\0'),
            "unicode" => skill.name.push_str("e\u{301}"),
            "case" => file.path = "skill.md".into(),
            "file shadow" => file.path = format!("Skill.md/{seed}.txt"),
            "path traversal" => file.path = format!("../{seed}.md"),
            "absolute" => file.path.insert(0, '/'),
            "backslash" => file.path = format!("refs\\{seed}.md"),
            "path nul" => file.path.insert(0, '\0'),
            "shebang" => file.content = " \n#!/bin/sh".into(),
            "userinfo" => file.content = format!("[link](https://u:{seed}@example.com)"),
            "token" => file.content = format!("https://example.com?token={seed}"),
            "missing" => {
                skill.relative_files.remove(0);
            }
            "too large" => file.content = "x".repeat(192 * 1024),
            "duplicate" => {}
            "suffix" => file.path = format!("refs/{seed}.sh"),
            "folder case" => skill
                .relative_files
                .push(document("Refs/another.md", "text")),
            "unicode path" => file.path = format!("café/{seed}.md"),
            "fragment" => file.content = format!("https://example.com/#apiKey={seed}"),
            "long name" => skill.name = "a".repeat(65),
            "long path" => file.path = format!("{}.md", "x".repeat(510)),
            "content nul" => file.content.push('\0'),
            "dot" => file.path = format!("refs/.hidden/{seed}.txt"),
            _ => panic!("unknown skill input class {label}"),
        }
        let skills = if label == "duplicate" {
            vec![skill.clone(), skill]
        } else {
            vec![skill]
        };
        assert_eq!(
            validate_workspace_skill_bundle(&skills).is_ok(),
            label == "valid"
        );
        if label != "valid" {
            let input = Bundle {
                revision: 1,
                expected_digest: "0".repeat(128),
                skills,
            };
            assert!(matches!(
                apply_workspace_skill_bundle(&root, &input),
                Err(SkillProjectionError::InvalidBundle(_))
            ));
            assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        }
        reach.mark(label);
        cases += 1;
    })
    .settings(hegel::Settings::new().test_cases(500))
    .run();
    reach.assert_all_reached();
    assert!(cases >= 300);
    eprintln!("cases={cases} {reach:?}");
}

struct Clock(std::sync::Arc<router_clock::ManualClock>);
impl antigravity_account_adapter::AntigravityClock for Clock {
    fn now_ms(&self) -> i64 {
        router_clock::RuntimeClock::utc_now(&*self.0).timestamp_millis()
    }
    fn sleep_for(
        &self,
        duration: std::time::Duration,
    ) -> antigravity_account_adapter::ClockSleep<'_> {
        router_clock::RuntimeClock::sleep_for(&*self.0, duration)
    }
}

#[tokio::test]
async fn real_adapter_launch_and_digest_ports_share_the_prepared_profile() {
    use antigravity_account_adapter::{AntigravityAccountAdapter, NativeAntigravityCli};
    use claude_account_adapter::{ClaudeAccountAdapter, NativeClaudeCli};
    use codex_account_adapter::{
        AppServerLifecycleOwner, CodexAccountAdapter, UnixSocketCodexConnector,
    };
    use cursor_account_adapter::{CursorAccountAdapter, SystemCursorCliPort};
    use grok_account_adapter::{GrokAccountAdapter, SystemGrokCliPort};
    use std::{sync::Arc, time::Duration};
    use switchboard_account_contracts::{
        CredentialClass, DoorEpoch, HarnessAccountAdapter, LaunchMode,
    };
    use switchboard_credential_custody::{
        CoreDataKeyCustody, DataKeyCreation, HarnessTokenSealer, HeldVaultCustodyPort,
        SealedFileCustodyBackend,
    };
    let (_temp, ambient) = fixture();
    let targets = lanes(&ambient);
    let root = ambient.join("r");
    let shared = ambient.join(".agents/skills");
    fs::create_dir_all(&shared).unwrap();
    mode(&shared, 0o755);
    let clock = super::manual_clock();
    let agy_clock = Arc::new(Clock(clock.clone()));
    let timeout = Duration::from_secs(5);
    let backend = Arc::new(SealedFileCustodyBackend::open(ambient.join("custody"), 100).unwrap());
    let store = backend.store_id();
    let sealer = Arc::new(HarnessTokenSealer::from_key(
        CoreDataKeyCustody::new(backend.as_ref(), store)
            .load(DataKeyCreation::MayCreate)
            .unwrap(),
    ));
    let epoch = DoorEpoch::initial().next().unwrap();
    let input = bundle(2);
    for Lane {
        manager, account, ..
    } in targets
    {
        let CredentialClass::Personal {
            owner_person_id: owner,
        } = &account.credential
        else {
            panic!("expected a personal account fixture")
        };
        let expected = manager.roots(&account).unwrap();
        assert_eq!(expected.last(), Some(&shared));
        let session = workspace_ids::SessionRef {
            machine_id: String::from(account.profile_id).parse().unwrap(),
            session_id: "restore".parse().unwrap(),
        };
        let launch = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        macro_rules! project {
            ($adapter:expr) => {{
                let written = $adapter
                    .apply_workspace_skill_bundle(&account, &input)
                    .unwrap();
                assert_eq!(written.state, ProjectionState::Projected);
                let inspected = $adapter
                    .project_extensions(&account, input.revision, &input.expected_digest)
                    .await
                    .unwrap();
                assert_eq!(inspected, written);
                assert_eq!(
                    inspected.observed_digest.as_ref(),
                    Some(&input.expected_digest)
                );
            }};
        }
        let paths = match account.harness {
            Harness::Codex => {
                let homes =
                    CodexHomeManager::for_router_root(&root, ambient.join(".codex")).unwrap();
                let home = homes.prepare_profile_home(&account).unwrap();
                let adapter = CodexAccountAdapter::new(
                    homes,
                    UnixSocketCodexConnector::new(clock.clone(), timeout),
                    clock.clone(),
                    "/usr/bin/false".into(),
                    false,
                    timeout,
                );
                project!(adapter);
                let mut lifecycle = AppServerLifecycleOwner::new(clock.clone(), timeout);
                let ready = lifecycle.bind_probed_door(&home).unwrap();
                let spec = adapter
                    .launch_spec_for_requester(&account, owner, ready, launch)
                    .await
                    .unwrap();
                let mut altered = spec.clone();
                altered.read_only_skill_roots.pop();
                assert!(
                    lifecycle
                        .bind_session_launch(&session, account.profile_id, altered)
                        .is_err()
                );
                lifecycle
                    .bind_session_launch(&session, account.profile_id, spec)
                    .unwrap()
                    .read_only_skill_roots
            }
            Harness::Claude => {
                let adapter = ClaudeAccountAdapter::new(
                    ClaudeHomeManager::for_router_root(&root, ambient.join(".claude")).unwrap(),
                    NativeClaudeCli::new("/usr/bin/false".into(), clock.clone(), timeout, vec![]),
                    backend.clone(),
                    store,
                    HeldVaultCustodyPort,
                    clock.clone(),
                );
                project!(adapter);
                adapter
                    .launch_spec_for_requester(&account, owner, epoch, launch)
                    .await
                    .unwrap()
                    .read_only_skill_roots
            }
            Harness::Antigravity => {
                let adapter = AntigravityAccountAdapter::new(
                    AntigravityHomeManager::for_router_root(&root, ambient.join(".gemini"))
                        .unwrap(),
                    NativeAntigravityCli::new(
                        "/usr/bin/false".into(),
                        agy_clock.clone(),
                        timeout,
                        vec![],
                    ),
                    backend.clone(),
                    store,
                    HeldVaultCustodyPort,
                    agy_clock.clone(),
                );
                project!(adapter);
                adapter
                    .launch_spec_for_requester(&account, owner, epoch, launch)
                    .await
                    .unwrap()
                    .read_only_skill_roots
            }
            Harness::Cursor => {
                let adapter = CursorAccountAdapter::new(
                    CursorProfileHomeManager::new(&root, &ambient).unwrap(),
                    clock.clone(),
                    "/usr/bin/false".into(),
                    SystemCursorCliPort,
                    HeldVaultCustodyPort,
                    backend.clone(),
                    sealer.clone(),
                );
                project!(adapter);
                adapter
                    .launch_for(&account, Some(owner), epoch, launch)
                    .await
                    .unwrap()
                    .read_only_skill_roots
            }
            Harness::GrokBuild => {
                let adapter = GrokAccountAdapter::new(
                    GrokProfileHomeManager::new(&root, &ambient).unwrap(),
                    clock.clone(),
                    "/usr/bin/false".into(),
                    SystemGrokCliPort,
                    HeldVaultCustodyPort,
                    backend.clone(),
                    sealer.clone(),
                );
                project!(adapter);
                adapter
                    .launch_for(&account, Some(owner), epoch, launch)
                    .await
                    .unwrap()
                    .read_only_skill_roots
            }
        };
        assert_eq!(paths, expected);
    }
}
