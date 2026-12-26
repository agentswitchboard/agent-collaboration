use super::*;
use crate::{
    StartedAction, StartupKind,
    test_repository::{Entry, Fixture, name, plugin, request},
};
use std::{fs, sync::Mutex};

const MANIFEST: Entry<'static> = Entry::File(br#"{"name":"one"}"#);

fn state(prepared: &PreparedPlugins, wanted: &str) -> PreparedState {
    let found = prepared
        .plugins()
        .iter()
        .find(|plugin| plugin.reference.name == name(wanted));
    found.unwrap().state.clone()
}

fn refusal(prepared: &PreparedPlugins, wanted: &str) -> (&'static str, String) {
    match state(prepared, wanted) {
        PreparedState::Refused { code, reason } => (code.as_str(), reason),
        PreparedState::Ready { .. } => panic!("{wanted} was not refused"),
    }
}

async fn review(fixture: &Fixture, request: &PreparationRequest) -> PreparedPlugins {
    let source = fixture.source();
    match prepare_workspace_plugins(
        &fixture.router(),
        request,
        &source,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    {
        PreparationOutcome::ReadyForReview(prepared) => prepared,
        PreparationOutcome::AlreadyPublished(_) => panic!("nothing was published"),
    }
}

#[tokio::test]
async fn a_refused_plugin_is_shown_with_its_reason_beside_a_good_one() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[
        ("one/.claude-plugin/plugin.json", MANIFEST),
        ("one/.codex-plugin/plugin.json", MANIFEST),
        (
            "one/hooks/hooks.json",
            Entry::File(br#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"KEY=s3cret node x --token s3cret"}]}]}}"#),
        ),
        ("mod/.claude-plugin/plugin.json", Entry::File(b"{}")),
        ("mod/hooks/hooks.json", Entry::File(br#"{"modules":["./s3cret.js"]}"#)),
        ("linked/plugin.json", Entry::File(b"{}")),
        ("linked/secret", Entry::Link("/etc/passwd")),
        ("readme/README.md", Entry::File(b"no manifest")),
    ]);
    let prepared = review(
        &fixture,
        &request(vec![
            plugin("readme", &commit, "readme"),
            plugin("one", &commit, "one"),
            plugin("mod", &commit, "mod"),
            plugin("linked", &commit, "linked"),
            plugin("gone", &fixture.at(&"0".repeat(40)), ""),
        ]),
    )
    .await;
    let PreparedState::Ready {
        programs, startups, ..
    } = state(&prepared, "one")
    else {
        panic!("the good plugin was refused")
    };
    assert_eq!(
        programs,
        BTreeSet::from([PluginProgram::Claude, PluginProgram::Codex])
    );
    assert_eq!(startups.len(), 2);
    for startup in startups {
        assert_eq!(startup.kind, StartupKind::Hook);
        assert_eq!(
            startup.action,
            StartedAction::Program {
                name: "node".to_owned()
            }
        );
        assert_eq!(startup.file, "hooks/hooks.json");
    }
    let (code, reason) = refusal(&prepared, "mod");
    assert!(
        code == "plugin_invalid" && reason.contains("a mod"),
        "{reason}"
    );
    let (code, reason) = refusal(&prepared, "linked");
    assert!(
        code == "plugin_invalid" && reason.contains("secret is a link"),
        "{reason}"
    );
    assert_eq!(refusal(&prepared, "readme").0, "plugin_unusable");
    assert_eq!(refusal(&prepared, "gone").0, "plugin_source_unreadable");

    // Only the good plugin's files stay, and the list never repeats an argument.
    let folder =
        ReviewFolder::of_workspace(&fixture.router(), &request(vec![]).workspace_id).unwrap();
    let left: Vec<_> = fs::read_dir(folder.path().join("plugins"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["one"]);
    assert!(
        !fs::read_to_string(folder.list())
            .unwrap()
            .contains("s3cret")
    );
    // The Git stores are gone with the stage.
    let review_root = review_root(&fixture.router()).unwrap();
    assert_eq!(fs::read_dir(review_root).unwrap().count(), 1);
}

/// Gives each commit a made-up size, without a repository.
#[derive(Default)]
struct Sizes {
    download: u64,
    file: u64,
    files: usize,
    downloads: Mutex<Vec<u64>>,
    written: Mutex<usize>,
}

impl CommitSource for Sizes {
    fn download<'a>(
        &'a self,
        _: &'a GitHubCommit,
        _: &'a Path,
        limit_bytes: u64,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, CommitDownload> {
        self.downloads.lock().unwrap().push(limit_bytes);
        let done = if self.download > limit_bytes {
            CommitDownload::OverLimit {
                reached: limit_bytes,
            }
        } else {
            CommitDownload::Complete {
                bytes: self.download,
            }
        };
        Box::pin(async move { Ok(done) })
    }

    fn list_folder<'a>(
        &'a self,
        _: &'a GitHubCommit,
        _: &'a PluginFolder,
        _: &'a Path,
        allowance: WriteAllowance,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, FolderListing> {
        let bytes = self.file * self.files as u64;
        let listing = if bytes > allowance.bytes || self.files > allowance.files {
            FolderListing::OverLimit {
                bytes,
                files: self.files,
            }
        } else {
            FolderListing::Complete(vec![
                CommitEntry::File {
                    path: "x".to_owned(),
                    object: String::new(),
                    size: self.file,
                    executable: false,
                };
                self.files
            ])
        };
        Box::pin(async move { Ok(listing) })
    }

    fn write_files<'a>(
        &'a self,
        _: &'a Path,
        _: &'a [CommitEntry],
        destination: &'a Path,
        _: &'a CancellationToken,
    ) -> crate::SourceFuture<'a, ()> {
        *self.written.lock().unwrap() += 1;
        Box::pin(async move { Ok(fs::write(destination.join("plugin.json"), "{}")?) })
    }
}

/// Four plugins of four commits: two fit, the third passes the limit, and the Sync stops there.
#[tokio::test]
async fn each_limit_counts_over_all_plugins_and_stops_the_sync() {
    let fixture = Fixture::new();
    let mib = 1024 * 1024;
    for (sizes, downloads, limit) in [
        (
            Sizes {
                download: 30 * mib,
                file: 1,
                files: 1,
                ..Sizes::default()
            },
            3,
            MAX_DOWNLOAD_BYTES,
        ),
        (
            Sizes {
                download: 1,
                file: 30 * mib,
                files: 1,
                ..Sizes::default()
            },
            3,
            MAX_WRITTEN_BYTES,
        ),
        (
            Sizes {
                download: 1,
                file: 1,
                files: 4_000,
                ..Sizes::default()
            },
            3,
            10_000,
        ),
    ] {
        let plugins =
            (1..=4).map(|n| plugin(&format!("p{n}"), &fixture.at(&n.to_string().repeat(40)), ""));
        let outcome = prepare_workspace_plugins(
            &fixture.router(),
            &request(plugins.collect()),
            &sizes,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        let PreparationOutcome::ReadyForReview(prepared) = outcome else {
            panic!("nothing was published")
        };
        assert!(matches!(
            state(&prepared, "p1"),
            PreparedState::Ready { .. }
        ));
        assert!(matches!(
            state(&prepared, "p2"),
            PreparedState::Ready { .. }
        ));
        let (code, reason) = refusal(&prepared, "p3");
        assert_eq!(code, "plugin_invalid");
        assert!(reason.contains(&limit.to_string()), "{reason}");
        assert_eq!(refusal(&prepared, "p4").1, reason);
        // No byte of the third plugin was written, and the fourth was not even fetched.
        assert_eq!(*sizes.written.lock().unwrap(), 2);
        let asked = sizes.downloads.lock().unwrap();
        assert_eq!(asked.len(), downloads);
        assert_eq!(asked[1], MAX_DOWNLOAD_BYTES - sizes.download);
    }
}

#[tokio::test]
async fn plugins_of_one_commit_share_one_download() {
    let fixture = Fixture::new();
    let (router, cancel) = (fixture.router(), CancellationToken::new());
    let sizes = Sizes {
        download: 1,
        file: 1,
        files: 1,
        ..Sizes::default()
    };
    let commit = fixture.at(&"a".repeat(40));
    let wanted = request(vec![
        plugin("one", &commit, "one"),
        plugin("two", &commit, "two"),
    ]);
    prepare_workspace_plugins(&router, &wanted, &sizes, &cancel)
        .await
        .unwrap();
    assert_eq!(sizes.downloads.lock().unwrap().len(), 1);

    let twice = request(vec![
        plugin("one", &commit, "one"),
        plugin("one", &commit, "two"),
    ]);
    assert!(
        prepare_workspace_plugins(&router, &twice, &sizes, &cancel)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_cancelled_download_leaves_the_earlier_review() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[("plugin.json", MANIFEST)]);
    let wanted = request(vec![plugin("one", &commit, "")]);
    let before = review(&fixture, &wanted).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let run =
        prepare_workspace_plugins(&fixture.router(), &wanted, &fixture.source(), &cancel).await;
    assert!(matches!(run, Err(PluginError::Cancelled)));
    let folder = ReviewFolder::of_workspace(&fixture.router(), &wanted.workspace_id).unwrap();
    let left: PreparedPlugins = serde_json::from_slice(&fs::read(folder.list()).unwrap()).unwrap();
    assert_eq!(left, before);
    assert_eq!(
        fs::read_dir(folder.path().parent().unwrap())
            .unwrap()
            .count(),
        1
    );
}
