use super::*;
use crate::{
    PluginFailureCode,
    test_repository::{Entry, Fixture, GIT},
};
use std::{fs, process::Command as StdCommand};

const EVERYTHING: WriteAllowance = WriteAllowance {
    bytes: 1 << 30,
    files: 10_000,
};
const DOWNLOAD: u64 = 64 << 20;

fn folder(path: &str) -> PluginFolder {
    PluginFolder::new(path).unwrap()
}

/// Every place where the owner's configuration could make Git run or change something.
fn hostile_configuration(fixture: &Fixture) {
    let hooks = fixture.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    let mark = fixture.path().join("MARK");
    for hook in [
        "reference-transaction",
        "post-checkout",
        "post-index-change",
        "pre-auto-gc",
    ] {
        let path = hooks.join(hook);
        fs::write(
            &path,
            format!("#!/bin/sh\necho hook >> '{}'\n", mark.display()),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(
        fixture.home().join(".gitconfig"),
        format!(
            "[core]\n\thooksPath = {hooks}\n[filter \"mark\"]\n\tsmudge = echo filter >> '{mark}'; cat\n\
             \trequired = true\n[url \"file:///nowhere/\"]\n\tinsteadOf = file://\n\
             [init]\n\ttemplateDir = {hooks}\n[credential]\n\thelper = echo helper >> '{mark}'\n",
            hooks = hooks.display(),
            mark = mark.display(),
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn no_git_command_uses_the_owners_hooks_filters_or_rewrites() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[
        (
            ".gitattributes",
            Entry::File(b"*.txt filter=mark text eol=crlf\n"),
        ),
        ("plugins/one/a.txt", Entry::File(b"plain\ntext\n")),
        ("plugins/one/bin/run", Entry::Program(b"#!/bin/sh\n")),
    ]);
    hostile_configuration(&fixture);
    let mark = fixture.path().join("MARK");
    // The control: an ordinary `init` of this owner does run a hook.
    let control = StdCommand::new(GIT)
        .args(["init", "--quiet", "--bare", "--template="])
        .arg(fixture.path().join("control"))
        .env_clear()
        .env("HOME", fixture.home())
        .status()
        .unwrap();
    assert!(control.success() && mark.exists(), "the trap does not work");
    fs::remove_file(&mark).unwrap();

    let (source, cancel) = (fixture.source(), CancellationToken::new());
    let store = fixture.path().join("store");
    let done = source
        .download(&commit, &store, DOWNLOAD, &cancel)
        .await
        .unwrap();
    assert!(matches!(done, CommitDownload::Complete { bytes } if bytes > 0));
    let listing = source
        .list_folder(&commit, &folder("plugins/one"), &store, EVERYTHING, &cancel)
        .await
        .unwrap();
    let FolderListing::Complete(entries) = listing else {
        panic!("over the limit")
    };
    let written = fixture.path().join("written");
    fs::create_dir(&written).unwrap();
    source
        .write_files(&store, &entries, &written, &cancel)
        .await
        .unwrap();

    assert_eq!(fs::read(written.join("a.txt")).unwrap(), b"plain\ntext\n");
    let mode = |path: &str| {
        fs::metadata(written.join(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!((mode("a.txt"), mode("bin/run")), (0o644, 0o755));
    assert!(!mark.exists(), "{}", fs::read_to_string(&mark).unwrap());
}

#[tokio::test]
async fn only_the_owners_credential_settings_are_passed_on() {
    let fixture = Fixture::new();
    fs::write(
        fixture.home().join(".gitconfig"),
        "[user]\n\tname = Owner\n[http]\n\tproxy = http://example.invalid\n[credential]\n\thelper =\n\
         \thelper = first\n[include]\n\tpath = more\n",
    )
    .unwrap();
    fs::write(
        fixture.home().join("more"),
        "[credential \"https://github.com\"]\n\thelper = !gh auth git-credential\n\tuseHttpPath\n",
    )
    .unwrap();
    let source = fixture.source();
    let found = source
        .owner_credentials(&fixture.router(), &CancellationToken::new())
        .await
        .unwrap();
    let text: Vec<_> = found
        .iter()
        .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
        // Git itself can come with a helper in the system's own settings.
        .skip_while(|(_, value)| !value.is_empty())
        .collect();
    assert_eq!(
        text,
        [
            ("credential.helper", ""),
            ("credential.helper", "first"),
            (
                "credential.https://github.com.helper",
                "!gh auth git-credential"
            ),
            ("credential.https://github.com.usehttppath", "true"),
        ]
    );
    // What the download's Git then sees.
    let mut command = source.closed(Command::new(GIT), &found);
    command
        .args(["config", "--list"])
        .current_dir(fixture.router());
    let seen = command
        .stdout(Stdio::piped())
        .output()
        .await
        .unwrap()
        .stdout;
    let seen = String::from_utf8(seen).unwrap();
    assert!(seen.contains("credential.helper=first"), "{seen}");
    assert!(seen.contains("core.hookspath=/dev/null"), "{seen}");
    assert!(
        !seen.contains("user.name") && !seen.contains("http.proxy"),
        "{seen}"
    );
}

#[test]
fn github_is_reached_over_https_only() {
    let source = GitHubCommits::new(GIT.into(), Vec::new());
    let commit = Fixture::new().at(&"a".repeat(40));
    assert_eq!(
        source.address(&commit),
        "https://github.com/owner/plugins.git"
    );
    assert_eq!(source.allowed_protocol(), "protocol.https.allow");
}

#[tokio::test]
async fn the_system_stops_a_download_at_the_limit() {
    let fixture = Fixture::new();
    // Numbers in a fixed order that do not compress to nothing.
    let mut state = 1_u32;
    let large: Vec<u8> = std::iter::repeat_with(|| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state.to_be_bytes()[0]
    })
    .take(3 << 20)
    .collect();
    let commit = fixture.commit(&[("large", Entry::File(&large))]);
    let (source, cancel) = (fixture.source(), CancellationToken::new());
    let limit = 1 << 20;
    let store = fixture.path().join("small");
    let stopped = source
        .download(&commit, &store, limit, &cancel)
        .await
        .unwrap();
    assert_eq!(stopped, CommitDownload::OverLimit { reached: limit });
    for file in fs::read_dir(store.join("objects/pack")).unwrap() {
        assert!(file.unwrap().metadata().unwrap().len() <= limit);
    }
    let whole = source
        .download(&commit, &fixture.path().join("large"), 4 << 20, &cancel)
        .await
        .unwrap();
    assert!(matches!(whole, CommitDownload::Complete { bytes } if bytes > limit));
}

#[tokio::test]
async fn sizes_and_forbidden_entries_are_known_before_a_file_is_written() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[
        ("good/a", Entry::File(b"12345")),
        ("good/b", Entry::File(b"12345")),
        ("linked/a", Entry::Link("../good/a")),
        ("module/a", Entry::Submodule),
        ("alias", Entry::Link("good")),
        ("deep/alias", Entry::Link("../good")),
    ]);
    let (source, cancel) = (fixture.source(), CancellationToken::new());
    let store = fixture.path().join("store");
    source
        .download(&commit, &store, DOWNLOAD, &cancel)
        .await
        .unwrap();
    for (bytes, files, complete) in [(10, 2, true), (9, 2, false), (10, 1, false)] {
        let allowance = WriteAllowance { bytes, files };
        let listing = source
            .list_folder(&commit, &folder("good"), &store, allowance, &cancel)
            .await
            .unwrap();
        assert_eq!(matches!(listing, FolderListing::Complete(_)), complete);
    }
    use PluginFailureCode::{PluginInvalid, PluginSourceUnreadable};
    for (path, code) in [
        ("", PluginInvalid),
        ("linked", PluginInvalid),
        ("module", PluginInvalid),
        ("alias", PluginInvalid),
        ("deep/alias/x", PluginInvalid),
        ("missing", PluginSourceUnreadable),
        ("good/a", PluginSourceUnreadable),
        ("good/a/b", PluginSourceUnreadable),
        (":(top)good", PluginSourceUnreadable),
    ] {
        let error = source
            .list_folder(&commit, &folder(path), &store, EVERYTHING, &cancel)
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some(code), "{path}: {error}");
    }
}

#[tokio::test]
async fn an_id_that_is_missing_or_not_a_commit_is_unreadable() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[("a", Entry::File(b"a"))]);
    fixture.git(
        &["tag", "-a", "-m", "tag", "v1", commit.commit.as_str()],
        b"",
    );
    let tag = fixture.at(&fixture.git(&["rev-parse", "v1"], b""));
    let (source, cancel) = (fixture.source(), CancellationToken::new());
    for (number, id) in [tag, fixture.at(&"0123".repeat(10))].iter().enumerate() {
        let store = fixture.path().join(format!("store-{number}"));
        let error = source
            .download(id, &store, DOWNLOAD, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            error.code(),
            Some(PluginFailureCode::PluginSourceUnreadable)
        );
    }
}

/// A Mac's disk takes `A` and `a` for one file. The second must not replace the first.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn two_names_for_one_file_refuse_the_plugin() {
    let fixture = Fixture::new();
    let (source, cancel) = (fixture.source(), CancellationToken::new());
    for (number, pair) in [["Read", "read"], ["Dir/a", "dir/b"], ["x", "X/y"]]
        .iter()
        .enumerate()
    {
        let commit = fixture.commit(&pair.map(|path| (path, Entry::File(b"x"))));
        let store = fixture.path().join(format!("store-{number}"));
        source
            .download(&commit, &store, DOWNLOAD, &cancel)
            .await
            .unwrap();
        let listing = source
            .list_folder(&commit, &folder(""), &store, EVERYTHING, &cancel)
            .await
            .unwrap();
        let FolderListing::Complete(entries) = listing else {
            panic!("over the limit")
        };
        let written = fixture.path().join(format!("written-{number}"));
        fs::create_dir(&written).unwrap();
        let error = source
            .write_files(&store, &entries, &written, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            error.code(),
            Some(PluginFailureCode::PluginInvalid),
            "{pair:?}"
        );
    }
}

#[tokio::test]
async fn cancelling_ends_git_and_everything_it_started() {
    let fixture = Fixture::new();
    let commit = fixture.commit(&[("a", Entry::File(b"a"))]);
    let (slow, started) = (
        fixture.path().join("slow-git"),
        fixture.path().join("started"),
    );
    fs::write(
        &slow,
        format!(
            "#!/bin/sh\ncase \" $* \" in *' fetch '*) sleep 1000 & echo $! > '{0}.part'; mv '{0}.part' '{0}'; wait;; esac\nexec {GIT} \"$@\"\n",
            started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
    let (source, cancel) = (fixture.source_with(slow), CancellationToken::new());
    let store = fixture.path().join("store");
    let download = source.download(&commit, &store, DOWNLOAD, &cancel);
    let stop = async {
        while !started.exists() {
            tokio::task::yield_now().await;
        }
        cancel.cancel();
    };
    let (ended, ()) = tokio::join!(download, stop);
    assert!(matches!(ended, Err(PluginError::Cancelled)));
    let helper = fs::read_to_string(&started)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let helper = rustix::process::Pid::from_raw(helper).unwrap();
    // The signal was sent. The system may still be taking the process away.
    while rustix::process::test_kill_process(helper).is_ok() {
        tokio::task::yield_now().await;
    }
}
