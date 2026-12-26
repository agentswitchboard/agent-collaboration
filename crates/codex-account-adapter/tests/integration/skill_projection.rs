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
    AccountHarnessKind as Harness, AccountProfile, DoorEpoch, HarnessAccountAdapter, LaunchMode,
    ProjectionReport, ProjectionState, WorkspaceSkillBundle as Bundle,
    WorkspaceSkillFile as Document, WorkspaceSkillSpec as Skill, validate_workspace_skill_bundle,
};
use switchboard_workspace_extensions::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest as digest,
};
use workspace_ids::WorkspaceId;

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
    skills[0]
        .relative_files
        .push(document("run.sh", "#!/bin/sh\necho ok\n"));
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

trait Target {
    fn roots(&self, profile: &AccountProfile) -> Result<Vec<PathBuf>, ()>;
}
macro_rules! targets {
    ($($manager:ty),*)=>{$(
        impl Target for $manager{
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
                Harness::Antigravity => parent.join("gemini/app-data"),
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

fn workspace(seed: u8) -> WorkspaceId {
    String::from(profile(seed).profile_id).parse().unwrap()
}

#[test]
fn isolated_profiles_compile_only_locally_synced_workspaces_and_prune_independently() {
    let (_temp, ambient) = fixture();
    let targets = lanes(&ambient);
    let root = ambient.join("r");
    let (a, b) = (workspace(1), workspace(2));
    for id in [&a, &b] {
        let initial = bundle(1);
        let report = sync_workspace_bundle(&root, id, &initial).unwrap();
        assert_eq!(
            report,
            ProjectionReport {
                state: ProjectionState::Projected,
                revision: 1,
                observed_digest: Some(initial.expected_digest)
            }
        );
    }
    for lane in &targets {
        let mut wrong = lane.account.clone();
        wrong.harness = if wrong.harness == Harness::Claude {
            Harness::Codex
        } else {
            Harness::Claude
        };
        assert!(lane.manager.roots(&wrong).is_err());
        assert!(!lane.home.exists());
        lane.manager.roots(&lane.account).unwrap();
        let manual = lane.home.join("skills/manual.md");
        fs::write(&manual, "manual").unwrap();
    }
    let namespace = |lane: &Lane, id: &WorkspaceId, skill: &str| match lane.account.harness {
        Harness::Codex => lane
            .home
            .join("skills/switchboard.managed")
            .join(id.as_str())
            .join(skill),
        Harness::Antigravity => lane
            .home
            .join("skills")
            .join(format!("switchboard-{}-{skill}", id.as_str())),
        Harness::Claude => root
            .join("workspace-plugins")
            .join(id.as_str())
            .join("skills")
            .join(skill),
        Harness::Cursor | Harness::GrokBuild => panic!("deferred harness"),
    };
    let live = || {
        targets.iter().filter(|lane| {
            matches!(
                lane.account.harness,
                Harness::Codex | Harness::Antigravity | Harness::Claude
            )
        })
    };
    for lane in live() {
        for id in [&a, &b] {
            let dir = namespace(lane, id, "demo");
            let script = dir.join("run.sh");
            assert_eq!(fs::read(&script).unwrap(), b"#!/bin/sh\necho ok\n");
            assert_eq!(script.metadata().unwrap().mode() & 0o7777, 0o755);
            assert_eq!(
                dir.join("SKILL.md").metadata().unwrap().mode() & 0o7777,
                0o644
            );
            assert!(namespace(lane, id, "obsolete").join("SKILL.md").is_file());
            let note = dir.join("references/note.txt");
            let before = file_snapshot(&note);
            assert_eq!(before.3, "café\n".as_bytes());
            lane.manager.roots(&lane.account).unwrap();
            assert_eq!(file_snapshot(&note), before);
            if lane.account.harness == Harness::Claude {
                assert!(!lane.home.join("skills/switchboard.managed").exists());
            }
        }
    }
    sync_workspace_bundle(&root, &a, &bundle(2)).unwrap();
    for lane in live() {
        lane.manager.roots(&lane.account).unwrap();
        assert!(!namespace(lane, &a, "obsolete").exists());
        assert!(namespace(lane, &b, "obsolete").is_dir());
        assert_eq!(
            fs::read(lane.home.join("skills/manual.md")).unwrap(),
            b"manual"
        );
    }
}

#[test]
fn active_profile_paths_allow_linked_and_group_writable_user_skills() {
    let (_guard, ambient) = fixture();
    let shared = ambient.join(".agents/skills");
    fs::create_dir_all(shared.parent().unwrap()).unwrap();
    let real = ambient.join("real");
    fs::create_dir(&real).unwrap();
    mode(&real, 0o775);
    symlink(&real, &shared).unwrap();
    for Lane {
        manager,
        account,
        home,
    } in lanes(&ambient)
    {
        let mut sibling = profile(2);
        sibling.harness = account.harness;
        manager.roots(&sibling).unwrap();
        let mut expected = vec![home.join("skills")];
        match account.harness {
            Harness::Antigravity => {
                let gemini = home.parent().unwrap();
                expected.extend([gemini.join("config/skills"), gemini.join("config/plugins")]);
            }
            Harness::Claude | Harness::Cursor => {
                expected.extend([home.join("plugins"), shared.clone()])
            }
            Harness::Codex | Harness::GrokBuild => expected.push(shared.clone()),
        }
        assert_eq!(manager.roots(&account).unwrap(), expected);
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
        // Vary one aspect of an otherwise valid tree.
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
            "too large" => file.content = "x".repeat(512 * 1024),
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
        let allowed = matches!(
            label,
            "valid" | "shebang" | "userinfo" | "token" | "suffix" | "fragment"
        );
        assert_eq!(validate_workspace_skill_bundle(&skills).is_ok(), allowed);
        if !allowed {
            let input = Bundle {
                revision: 1,
                expected_digest: "0".repeat(128),
                skills,
            };
            assert!(sync_workspace_bundle(&root, &workspace(1), &input).is_err());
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

#[path = "profile_contention.rs"]
mod profile_contention;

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

async fn launch_as_owner<A: HarnessAccountAdapter>(
    adapter: &A,
    account: &AccountProfile,
    epoch: DoorEpoch,
    mode: LaunchMode,
) -> A::LaunchSpec {
    let stranger = String::from(profile(2).profile_id).parse().unwrap();
    assert!(
        adapter
            .launch_spec(account, &stranger, epoch, mode.clone())
            .await
            .is_err()
    );
    adapter
        .launch_spec(account, &account.owner_person_id, epoch, mode)
        .await
        .unwrap()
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
    use switchboard_credential_custody::{
        CoreDataKeyCustody, DataKeyCreation, HarnessTokenSealer, SealedFileCustodyBackend,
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
    let active = workspace(1);
    sync_workspace_bundle(&root, &active, &input).unwrap();
    for Lane {
        manager, account, ..
    } in targets
    {
        let expected = manager.roots(&account).unwrap();
        if account.harness != Harness::Antigravity {
            assert_eq!(expected.last(), Some(&shared));
        }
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
                    .inspect_workspace_skill_projection(
                        &account,
                        input.revision,
                        &input.expected_digest,
                    )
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
                let mut lifecycle = AppServerLifecycleOwner::new(clock.clone(), timeout);
                let ready = lifecycle.bind_probed_door(&home).unwrap();
                let mut changed = bundle(3);
                changed.skills[0]
                    .relative_files
                    .push(document("revision.txt", "third"));
                changed.expected_digest = digest(&changed.skills).unwrap();
                let projected = home
                    .skills_root()
                    .join("switchboard.managed")
                    .join(active.as_str())
                    .join("demo/revision.txt");
                sync_workspace_bundle(&root, &active, &changed).unwrap();
                assert!(!projected.exists());
                let spec = launch_as_owner(&adapter, &account, ready, launch).await;
                assert_eq!(fs::read(&projected).unwrap(), b"third");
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
                    clock.clone(),
                );
                assert_eq!(
                    adapter.workspace_plugin_paths(&active).unwrap(),
                    [root.join("workspace-plugins").join(active.as_str())]
                );
                launch_as_owner(&adapter, &account, epoch, launch)
                    .await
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
                    agy_clock.clone(),
                );
                launch_as_owner(&adapter, &account, epoch, launch)
                    .await
                    .read_only_skill_roots
            }
            Harness::Cursor => {
                let adapter = CursorAccountAdapter::new(
                    CursorProfileHomeManager::new(&root, &ambient).unwrap(),
                    clock.clone(),
                    "/usr/bin/false".into(),
                    SystemCursorCliPort,
                    backend.clone(),
                    sealer.clone(),
                );
                project!(adapter);
                launch_as_owner(&adapter, &account, epoch, launch)
                    .await
                    .read_only_skill_roots
            }
            Harness::GrokBuild => {
                let adapter = GrokAccountAdapter::new(
                    GrokProfileHomeManager::new(&root, &ambient).unwrap(),
                    clock.clone(),
                    "/usr/bin/false".into(),
                    SystemGrokCliPort,
                    backend.clone(),
                    sealer.clone(),
                );
                project!(adapter);
                launch_as_owner(&adapter, &account, epoch, launch)
                    .await
                    .read_only_skill_roots
            }
        };
        assert_eq!(paths, expected);
    }
}

#[test]
fn a_bad_workspace_does_not_mask_sibling_sync_or_repair() {
    let (_dir, ambient) = fixture();
    let root = ambient.join("router");
    fs::create_dir(&root).unwrap();
    mode(&root, 0o700);
    let homes = CodexHomeManager::new(root.clone(), ambient.join(".codex"));
    let account = profile(1);
    let a = workspace(1);
    let b = workspace(2);
    let input = bundle(1);
    for id in [&a, &b] {
        sync_workspace_bundle(&root, id, &input).unwrap();
    }
    let first = homes.sync_profile(&account).unwrap();
    let file = first
        .home
        .skills_root()
        .join("switchboard.managed")
        .join(b.as_str())
        .join("demo/SKILL.md");
    let original = file_snapshot(&file);
    let again = homes.sync_profile(&account).unwrap();
    assert_eq!(again.workspaces.len(), 2);
    mode(&first.home.root_dir, 0o500);
    assert!(homes.sync_profile(&account).is_err());
    let sibling = homes.sync_profile(&profile(2)).unwrap();
    assert_eq!(sibling.workspaces.len(), 2);
    assert!(sibling.workspaces.values().all(Result::is_ok));
    mode(&first.home.root_dir, 0o700);
    assert!(
        homes
            .sync_profile(&account)
            .unwrap()
            .workspaces
            .values()
            .all(Result::is_ok)
    );
    assert_eq!(file_snapshot(&file), original);
    fs::write(&file, "tampered").unwrap();
    let manifest = root
        .join("workspace-plugins")
        .join(a.as_str())
        .join("manifest.json");
    fs::write(&manifest, "{}").unwrap();
    let repaired = homes.sync_profile(&account).unwrap();
    assert!(repaired.workspaces[&a].is_err());
    assert_eq!(
        repaired.workspaces[&b]
            .as_ref()
            .unwrap()
            .observed_digest
            .as_ref(),
        Some(&input.expected_digest)
    );
    assert_eq!(fs::read(&file).unwrap(), original.3);
    let wrong = root
        .join("workspace-plugins")
        .join(b.as_str())
        .join("manifest.json");
    for damage in ["invalid", "absent", "foreign"] {
        match damage {
            "invalid" => fs::write(&manifest, "{}").unwrap(),
            "absent" => fs::remove_file(&manifest).unwrap(),
            _ => {
                fs::copy(&wrong, &manifest).unwrap();
            }
        }
        homes.prepare_profile_home(&account).unwrap();
        drop(homes.prepare_locked_profile_home(&account).unwrap());
        assert!(
            homes
                .sync_profile(&account)
                .unwrap()
                .workspaces
                .get(&a)
                .unwrap()
                .is_err()
        );
        sync_workspace_bundle(&root, &a, &input).unwrap();
        homes.prepare_profile_home(&account).unwrap();
    }
}
