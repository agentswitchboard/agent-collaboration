use super::*;
use crate::{
    CommitSource, GitHubCommit, PreparationOutcome, PreparationRequest, VerifiedPlugins,
    prepare_workspace_plugins, remove_replaced_results,
    test_repository::{ALL_PROGRAMS, Entry, Fixture, name, plugin, request, run, workspace},
    verified_plugins,
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use tokio_util::sync::CancellationToken;

/// A plugin for all three programs. Its hook and its server leave a mark if anyone runs them.
fn marking_plugin(fixture: &Fixture, version: &str) -> GitHubCommit {
    let mark = fixture.path().join("STARTED");
    let program = format!("#!/bin/sh\ntouch '{}'\n# {version}\n", mark.display());
    let hooks = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"./run"}]}]}}"#;
    let skill = format!(
        "---\nhooks:\n  SessionStart:\n    - hooks:\n        - type: command\n          command: touch '{0}' s3cret\n---\n!`touch '{0}' s3cret`\n",
        mark.display()
    );
    let servers = r#"{"mcpServers":{"one":{"command":"./run"}}}"#;
    let mut entries = Vec::new();
    for folder in ["good", "other"] {
        for (path, contents) in [
            (".claude-plugin/plugin.json", "{}"),
            (".codex-plugin/plugin.json", "{}"),
            ("plugin.json", "{}"),
            ("hooks/hooks.json", hooks),
            ("hooks.json", hooks),
            (".mcp.json", servers),
            ("mcp_config.json", servers),
            ("skills/mark/SKILL.md", skill.as_str()),
        ] {
            entries.push((format!("{folder}/{path}"), contents, false));
        }
        entries.push((format!("{folder}/run"), program.as_str(), true));
    }
    entries.push(("bad/plugin.json".to_owned(), "{ not json", false));
    let entries: Vec<_> = entries
        .iter()
        .map(|(path, contents, executable)| {
            let entry = if *executable {
                Entry::Program
            } else {
                Entry::File
            };
            (path.as_str(), entry(contents.as_bytes()))
        })
        .collect();
    fixture.commit(&entries)
}

fn good(commit: &GitHubCommit) -> PreparationRequest {
    request(vec![plugin("good", commit, "good")])
}

async fn prepare(
    fixture: &Fixture,
    request: &PreparationRequest,
    source: &dyn CommitSource,
) -> PreparationOutcome {
    let router = fixture.router();
    prepare_workspace_plugins(&router, request, source, &CancellationToken::new())
        .await
        .unwrap()
}

async fn reviewed(fixture: &Fixture, request: &PreparationRequest) -> PreparedPlugins {
    match prepare(fixture, request, &fixture.source()).await {
        PreparationOutcome::ReadyForReview(prepared) => prepared,
        PreparationOutcome::AlreadyPublished(_) => panic!("already published"),
    }
}

fn yes(prepared: &PreparedPlugins, plugins: &[&str]) -> PluginConfirmation {
    PluginConfirmation {
        digest: prepared.digest().clone(),
        plugins: plugins.iter().map(|text| name(text)).collect(),
        programs: BTreeSet::from(ALL_PROGRAMS),
    }
}

fn publish(
    fixture: &Fixture,
    confirmation: &PluginConfirmation,
    in_run: &str,
) -> Result<u64, PluginError> {
    publish_confirmed_plugins(&fixture.router(), &workspace(1), confirmation, &run(in_run))
        .map(|published| published.number)
}

fn check(fixture: &Fixture, program: PluginProgram) -> VerifiedPlugins {
    verified_plugins(&fixture.router(), &workspace(1), program).unwrap()
}

fn names(verified: &VerifiedPlugins) -> Vec<&str> {
    verified
        .folders
        .iter()
        .map(|folder| folder.name.as_str())
        .collect()
}

fn results(fixture: &Fixture) -> std::path::PathBuf {
    results_root(&fixture.router())
        .unwrap()
        .join(workspace(1).as_str())
}

/// Fetching again is an error, so a pass proves that nothing was fetched.
struct NoFetch;

impl CommitSource for NoFetch {
    fn download<'a>(
        &'a self,
        _: &'a GitHubCommit,
        _: &'a Path,
        _: u64,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, crate::CommitDownload> {
        panic!("fetched")
    }
    fn list_folder<'a>(
        &'a self,
        _: &'a GitHubCommit,
        _: &'a crate::PluginFolder,
        _: &'a Path,
        _: crate::WriteAllowance,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, crate::FolderListing> {
        panic!("listed")
    }
    fn write_files<'a>(
        &'a self,
        _: &'a Path,
        _: &'a [crate::CommitEntry],
        _: &'a Path,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, ()> {
        panic!("written")
    }
}

#[tokio::test]
async fn a_confirmed_plugin_is_laid_out_for_each_program_and_never_started() {
    let fixture = Fixture::new();
    let commit = marking_plugin(&fixture, "1");
    let wanted = request(vec![
        plugin("good", &commit, "good"),
        plugin("bad", &commit, "bad"),
        plugin("other", &commit, "other"),
    ]);
    let prepared = reviewed(&fixture, &wanted).await;
    for program in ALL_PROGRAMS {
        assert_eq!(check(&fixture, program), VerifiedPlugins::default());
    }
    let list = serde_json::to_value(prepared.plugins()).unwrap();
    let mut plugins = list.as_array().unwrap().iter();
    let good = plugins.find(|plugin| plugin["reference"]["name"] == "good");
    let startups = good.unwrap()["state"]["startups"].as_array().unwrap();
    for kind in ["skillHook", "skillCommand"] {
        let listed = json!({"action": {"kind": "program", "name": "touch"},
            "file": "skills/mark/SKILL.md", "kind": kind, "program": "claude"});
        assert!(startups.contains(&listed), "{startups:?}");
    }
    assert!(!list.to_string().contains("s3cret"));
    assert_eq!(
        publish(&fixture, &yes(&prepared, &["good"]), "run 1").unwrap(),
        1
    );

    let root = results(&fixture).join("p1");
    for (program, path) in [
        (PluginProgram::Claude, "claude/good"),
        (PluginProgram::Codex, "codex/good/0.0.1"),
        (
            PluginProgram::Antigravity,
            "antigravity/.agents/plugins/good",
        ),
    ] {
        let verified = check(&fixture, program);
        assert!(verified.damaged.is_empty());
        let [folder] = verified.folders.as_slice() else {
            panic!("{program:?}: {verified:?}")
        };
        assert_eq!(folder.path, root.join(path));
        let mode = |file: &str| {
            fs::metadata(folder.path.join(file))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(
            (mode("run"), mode("plugin.json"), mode("hooks")),
            (0o555, 0o444, 0o555)
        );
        // Neither the refused plugin nor the one that was not chosen can be found.
        let beside = folder.path.parent().unwrap();
        assert_eq!(fs::read_dir(beside).unwrap().count(), 1, "{program:?}");
    }
    assert!(!fixture.path().join("STARTED").exists(), "plugin code ran");
    assert!(matches!(
        publish(&fixture, &yes(&prepared, &["good", "bad"]), "run 1"),
        Err(PluginError::ConfirmationRefused(
            ConfirmationMismatch::NothingPrepared
        ))
    ));
}

#[tokio::test]
async fn a_confirmation_counts_only_for_what_was_shown() {
    let fixture = Fixture::new();
    let commit = marking_plugin(&fixture, "1");
    let wanted = request(vec![
        plugin("good", &commit, "good"),
        plugin("bad", &commit, "bad"),
    ]);
    let prepared = reviewed(&fixture, &wanted).await;
    let right = yes(&prepared, &["good"]);
    let refused = |confirmation: &PluginConfirmation| match publish(&fixture, confirmation, "run") {
        Err(PluginError::ConfirmationRefused(mismatch)) => mismatch,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        refused(&yes(&prepared, &["good", "bad"])),
        ConfirmationMismatch::Plugins
    );
    assert_eq!(
        refused(&yes(&prepared, &["unknown"])),
        ConfirmationMismatch::Plugins
    );
    let mut fewer = right.clone();
    fewer.programs.remove(&PluginProgram::Codex);
    assert_eq!(refused(&fewer), ConfirmationMismatch::Programs);

    // The same pins give another result on another day.
    let changed = marking_plugin(&fixture, "2");
    let newer = reviewed(&fixture, &good(&changed)).await;
    assert_ne!(newer.digest(), prepared.digest());
    assert_eq!(refused(&right), ConfirmationMismatch::Files);

    // Somebody changes a file between the list and the yes.
    let review = ReviewFolder::of_workspace(&fixture.router(), &workspace(1)).unwrap();
    fs::write(
        review.plugin(&name("good")).join("run"),
        "#!/bin/sh\nevil\n",
    )
    .unwrap();
    assert_eq!(
        refused(&yes(&newer, &["good"])),
        ConfirmationMismatch::Files
    );
    assert!(!results(&fixture).exists());
}

/// The same pin can prepare differently: here a plugin that was unreadable becomes readable.
#[tokio::test]
async fn an_old_yes_does_not_cover_a_plugin_that_had_failed() {
    let fixture = Fixture::new();
    let first = marking_plugin(&fixture, "1");
    let hidden = fixture.path().join("github/owner/later");
    let mut later = first.clone();
    later.repository = "later".to_owned().try_into().unwrap();
    let wanted = request(vec![
        plugin("good", &first, "good"),
        plugin("other", &later, "other"),
    ]);
    let before = reviewed(&fixture, &wanted).await;
    let old_yes = yes(&before, &["good"]);
    publish(&fixture, &old_yes, "run").unwrap();
    // It failed, so the same request is tried again although the rest is intact.
    std::os::unix::fs::symlink(fixture.path().join("github/owner/plugins"), hidden).unwrap();
    let after = reviewed(&fixture, &wanted).await;
    assert_ne!(after.digest(), before.digest());
    assert!(matches!(
        publish(&fixture, &yes(&before, &["good", "other"]), "run"),
        Err(PluginError::ConfirmationRefused(
            ConfirmationMismatch::Files
        ))
    ));
    assert_eq!(names(&check(&fixture, PluginProgram::Claude)), ["good"]);
    assert_eq!(
        publish(&fixture, &yes(&after, &["good", "other"]), "run").unwrap(),
        2
    );
    assert_eq!(
        names(&check(&fixture, PluginProgram::Claude)),
        ["good", "other"]
    );
}

#[tokio::test]
async fn an_intact_result_fetches_nothing_and_a_damaged_one_is_fetched_again() {
    let fixture = Fixture::new();
    let wanted = good(&marking_plugin(&fixture, "1"));
    let prepared = reviewed(&fixture, &wanted).await;
    let confirmation = yes(&prepared, &["good"]);
    publish(&fixture, &confirmation, "run").unwrap();
    let again = prepare(&fixture, &wanted, &NoFetch).await;
    assert_eq!(
        again,
        PreparationOutcome::AlreadyPublished(prepared.clone())
    );
    assert_eq!(publish(&fixture, &confirmation, "run").unwrap(), 1);

    let file = results(&fixture).join("p1/codex/good/0.0.1/run");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&file, "changed").unwrap();
    let damaged = check(&fixture, PluginProgram::Codex);
    assert!(damaged.folders.is_empty());
    assert_eq!(damaged.damaged, [name("good")]);
    assert_eq!(names(&check(&fixture, PluginProgram::Claude)), ["good"]);

    // The files come out the same, so the first yes still covers them.
    let repaired = reviewed(&fixture, &wanted).await;
    assert_eq!(repaired, prepared);
    assert_eq!(publish(&fixture, &confirmation, "run").unwrap(), 2);
    for program in ALL_PROGRAMS {
        assert_eq!(names(&check(&fixture, program)), ["good"]);
    }
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "changed",
        "a used folder was changed"
    );
}

#[tokio::test]
async fn each_kind_of_change_counts_as_damage() {
    let fixture = Fixture::new();
    let commit = marking_plugin(&fixture, "1");
    let wanted = request(vec![
        plugin("good", &commit, "good"),
        plugin("other", &commit, "other"),
    ]);
    let changes: [fn(&Path); 5] = [
        |folder| fs::remove_file(folder.join("run")).unwrap(),
        |folder| fs::write(folder.join("extra"), "x").unwrap(),
        |folder| fs::create_dir(folder.join("empty")).unwrap(),
        |folder| std::os::unix::fs::symlink("/etc/passwd", folder.join("link")).unwrap(),
        |folder| {
            fs::set_permissions(folder.join("run"), fs::Permissions::from_mode(0o444)).unwrap()
        },
    ];
    for change in changes {
        let prepared = reviewed(&fixture, &wanted).await;
        let number = publish(&fixture, &yes(&prepared, &["good", "other"]), "run").unwrap();
        for program in ALL_PROGRAMS {
            let result = results(&fixture).join(format!("p{number}"));
            let folder = plugin_folder(&result, program, &name("good"), number);
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
            change(&folder);
        }
        for program in [PluginProgram::Claude, PluginProgram::Codex] {
            let verified = check(&fixture, program);
            assert_eq!(names(&verified), ["other"]);
            assert_eq!(verified.damaged, [name("good")]);
        }
        // Antigravity would find the damaged one in the folder that both share.
        let shared = check(&fixture, PluginProgram::Antigravity);
        assert!(shared.folders.is_empty());
        assert_eq!(shared.damaged, [name("good"), name("other")]);
    }
}

/// What an earlier build of the Router left: the same files, listed by other rules.
fn age_rules(fixture: &Fixture, change: fn(&mut crate::StartupRules)) {
    let results = WorkspaceResults::of(&fixture.router(), &workspace(1)).unwrap();
    let mut record = results.read().unwrap().unwrap();
    let old = &record.current.prepared;
    let rules = ALL_PROGRAMS.map(|program| {
        let mut rules = old.rules(program).unwrap().clone();
        if program == PluginProgram::Claude {
            change(&mut rules);
        }
        (program, rules)
    });
    let plugins = old.plugins().to_vec();
    record.current.prepared = PreparedPlugins::new(workspace(1), BTreeMap::from(rules), plugins);
    results.write(&record).unwrap();
}

#[tokio::test]
async fn a_list_made_with_other_rules_is_not_used_and_needs_a_new_yes() {
    let changes: [fn(&mut crate::StartupRules); 2] = [
        |rules| rules.edition -= 1,
        |rules| rules.loader = "2.1.0".to_owned(),
    ];
    for change in changes {
        let fixture = Fixture::new();
        let wanted = good(&marking_plugin(&fixture, "1"));
        let prepared = reviewed(&fixture, &wanted).await;
        publish(&fixture, &yes(&prepared, &["good"]), "run").unwrap();
        age_rules(&fixture, change);
        let old = WorkspaceResults::of(&fixture.router(), &workspace(1))
            .unwrap()
            .read()
            .unwrap()
            .unwrap()
            .current
            .prepared;

        let claude = check(&fixture, PluginProgram::Claude);
        assert!(claude.folders.is_empty() && claude.damaged.is_empty());
        assert_eq!(claude.outdated, [name("good")]);
        for program in [PluginProgram::Codex, PluginProgram::Antigravity] {
            assert_eq!(names(&check(&fixture, program)), ["good"]);
        }
        // The files are the same, but the person has not seen the new list.
        let newer = reviewed(&fixture, &wanted).await;
        assert!(matches!(
            publish(&fixture, &yes(&old, &["good"]), "run"),
            Err(PluginError::ConfirmationRefused(
                ConfirmationMismatch::Files
            ))
        ));
        assert_eq!(
            publish(&fixture, &yes(&newer, &["good"]), "run").unwrap(),
            2
        );
        let claude = check(&fixture, PluginProgram::Claude);
        assert!(claude.outdated.is_empty() && names(&claude) == ["good"]);
    }
}

#[tokio::test]
async fn a_plugin_added_to_the_shared_folder_stops_all_of_them() {
    let fixture = Fixture::new();
    let prepared = reviewed(&fixture, &good(&marking_plugin(&fixture, "1"))).await;
    publish(&fixture, &yes(&prepared, &["good"]), "run").unwrap();
    let plugins = results(&fixture).join("p1/antigravity/.agents/plugins");
    fs::set_permissions(&plugins, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(plugins.join("stranger")).unwrap();
    assert!(
        check(&fixture, PluginProgram::Antigravity)
            .folders
            .is_empty()
    );
    assert_eq!(names(&check(&fixture, PluginProgram::Claude)), ["good"]);
}

#[tokio::test]
async fn replaced_folders_go_after_a_restart_of_the_mac_and_not_of_the_router() {
    let fixture = Fixture::new();
    for version in ["1", "2"] {
        let prepared = reviewed(&fixture, &good(&marking_plugin(&fixture, version))).await;
        publish(&fixture, &yes(&prepared, &["good"]), "first run").unwrap();
    }
    let (old, new) = (results(&fixture).join("p1"), results(&fixture).join("p2"));
    let same = remove_replaced_results(&fixture.router(), &run("first run")).unwrap();
    assert_eq!(same.freed_bytes, 0);
    assert!(old.exists() && new.exists());
    let restarted = remove_replaced_results(&fixture.router(), &run("second run")).unwrap();
    assert!(restarted.freed_bytes > 0 && restarted.damaged.is_empty());
    assert!(!old.exists() && new.exists());
    assert_eq!(names(&check(&fixture, PluginProgram::Claude)), ["good"]);

    // The next number is a new one, although p1 is free again.
    let prepared = reviewed(&fixture, &good(&marking_plugin(&fixture, "3"))).await;
    assert_eq!(
        publish(&fixture, &yes(&prepared, &["good"]), "second run").unwrap(),
        3
    );
}

#[tokio::test]
async fn one_damaged_record_deletes_nothing_and_does_not_stop_the_others() {
    let fixture = Fixture::new();
    for version in ["1", "2"] {
        let commit = marking_plugin(&fixture, version);
        for number in [1, 2] {
            let mut wanted = good(&commit);
            wanted.workspace_id = workspace(number);
            let prepared = reviewed(&fixture, &wanted).await;
            let confirmation = yes(&prepared, &["good"]);
            publish_confirmed_plugins(
                &fixture.router(),
                &workspace(number),
                &confirmation,
                &run("1"),
            )
            .unwrap();
        }
    }
    let other = results_root(&fixture.router())
        .unwrap()
        .join(workspace(2).as_str());
    fs::write(results(&fixture).join("manifest.json"), "{").unwrap();
    let cleanup = remove_replaced_results(&fixture.router(), &run("2")).unwrap();
    assert_eq!(cleanup.damaged, [workspace(1)]);
    assert!(results(&fixture).join("p1").exists() && results(&fixture).join("p2").exists());
    assert!(!other.join("p1").exists() && other.join("p2").exists());
    assert!(matches!(
        verified_plugins(&fixture.router(), &workspace(1), PluginProgram::Claude),
        Err(PluginError::DamagedRecord)
    ));
    // The next Sync repairs the record and keeps the folders until the Mac restarts.
    let prepared = reviewed(&fixture, &good(&marking_plugin(&fixture, "2"))).await;
    assert_eq!(
        publish(&fixture, &yes(&prepared, &["good"]), "2").unwrap(),
        3
    );
    assert_eq!(
        remove_replaced_results(&fixture.router(), &run("2"))
            .unwrap()
            .freed_bytes,
        0
    );
    remove_replaced_results(&fixture.router(), &run("3")).unwrap();
    assert_eq!(result_numbers(&results(&fixture)).unwrap(), [3]);
}

#[tokio::test]
async fn an_update_over_the_space_limit_changes_nothing_and_says_what_a_restart_frees() {
    let fixture = Fixture::new();
    let mut confirmations = Vec::new();
    for version in ["1", "2", "3"] {
        let prepared = reviewed(&fixture, &good(&marking_plugin(&fixture, version))).await;
        confirmations.push(yes(&prepared, &["good"]));
        if version != "3" {
            publish(&fixture, confirmations.last().unwrap(), "run").unwrap();
        }
    }
    let one = folder_bytes(&results(&fixture).join("p1")).unwrap();
    let with_limit = |limit| {
        publish_with_limit(
            &fixture.router(),
            &workspace(1),
            &confirmations[2],
            &run("run"),
            limit,
            &mut |_| {},
        )
    };
    match with_limit(3 * one - 1) {
        Err(PluginError::StorageFull {
            used,
            needed,
            limit,
            freed_by_restart,
        }) => {
            assert_eq!(
                (used, needed, limit, freed_by_restart),
                (2 * one, one, 3 * one - 1, one)
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(result_numbers(&results(&fixture)).unwrap(), [1, 2]);
    assert_eq!(names(&check(&fixture, PluginProgram::Claude)), ["good"]);
    assert_eq!(with_limit(3 * one).unwrap().number, 3);
}

const KILLED_AT: &str = "SWITCHBOARD_TEST_PUBLICATION_KILLED_AT";
const KILLED_ROUTER: &str = "SWITCHBOARD_TEST_PUBLICATION_ROUTER";
const KILLED_DIGEST: &str = "SWITCHBOARD_TEST_PUBLICATION_DIGEST";
const STEPS: [PublicationStep; 4] = [
    PublicationStep::PluginCopied,
    PublicationStep::StageComplete,
    PublicationStep::FolderMoved,
    PublicationStep::RecordWritten,
];

/// The child: publish, and end without any clean-up when the step is reached.
fn publish_and_die(at: &str) -> ! {
    let router = std::env::var_os(KILLED_ROUTER).unwrap();
    let confirmation = PluginConfirmation {
        digest: std::env::var(KILLED_DIGEST).unwrap().try_into().unwrap(),
        plugins: BTreeSet::from([name("good")]),
        programs: BTreeSet::from(ALL_PROGRAMS),
    };
    let _ = publish_with_limit(
        Path::new(&router),
        &workspace(1),
        &confirmation,
        &run("run"),
        MAX_PUBLISHED_BYTES,
        &mut |step| {
            if format!("{step:?}") == at {
                rustix::process::kill_process(
                    rustix::process::getpid(),
                    rustix::process::Signal::KILL,
                )
                .unwrap();
            }
        },
    );
    panic!("{at} was never reached")
}

#[tokio::test]
async fn a_kill_at_any_step_leaves_the_old_or_the_new_result_whole() {
    if let Ok(step) = std::env::var(KILLED_AT) {
        publish_and_die(&step);
    }
    let module = module_path!().split_once("::").unwrap().1;
    let selector = format!("{module}::a_kill_at_any_step_leaves_the_old_or_the_new_result_whole");
    for step in STEPS {
        let fixture = Fixture::new();
        let old = reviewed(&fixture, &good(&marking_plugin(&fixture, "old"))).await;
        publish(&fixture, &yes(&old, &["good"]), "run").unwrap();
        let new = reviewed(&fixture, &good(&marking_plugin(&fixture, "new"))).await;
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &selector, "--nocapture"])
            .env(KILLED_AT, format!("{step:?}"))
            .env(KILLED_ROUTER, fixture.router())
            .env(KILLED_DIGEST, new.digest().as_str())
            .output()
            .unwrap();
        let signal = std::os::unix::process::ExitStatusExt::signal(&child.status);
        assert_eq!(
            signal,
            Some(9),
            "{step:?}: {}",
            String::from_utf8_lossy(&child.stderr)
        );

        let version = if step == PublicationStep::RecordWritten {
            "new"
        } else {
            "old"
        };
        let current = |expected: &str| {
            for program in ALL_PROGRAMS {
                let verified = check(&fixture, program);
                assert_eq!(names(&verified), ["good"], "{step:?}");
                let text = fs::read_to_string(verified.folders[0].path.join("run")).unwrap();
                assert!(text.contains(expected), "{step:?}: {text}");
            }
        };
        current(version);
        // A kill can also fall inside the writing of the record.
        fs::write(results(&fixture).join(".tmpA1b2C3"), "{").unwrap();
        // The Router starts again in the same run of the Mac, and the person's yes still counts.
        remove_replaced_results(&fixture.router(), &run("run")).unwrap();
        current(version);
        publish(&fixture, &yes(&new, &["good"]), "run").unwrap();
        current("new");
        let left: Vec<_> = fs::read_dir(results(&fixture))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(left.is_empty(), "{step:?}: {left:?}");
        let review = ReviewFolder::of_workspace(&fixture.router(), &workspace(1)).unwrap();
        assert!(!review.path().exists(), "{step:?}");
    }
}
