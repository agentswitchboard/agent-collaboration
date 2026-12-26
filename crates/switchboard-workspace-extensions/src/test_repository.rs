//! A made-up GitHub on this disk, and a Router folder beside it.
use crate::{
    CommitId, GitHubCommit, GitHubCommits, MacRun, PluginFolder, PluginName, PluginProgram,
    PluginReference, PluginSource, PreparationRequest,
};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use workspace_ids::WorkspaceId;

pub(crate) const GIT: &str = "/usr/bin/git";

pub(crate) enum Entry<'a> {
    File(&'a [u8]),
    Program(&'a [u8]),
    Link(&'a str),
    Submodule,
}

pub(crate) struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = Self { root };
        for folder in ["home", "router", "github/owner"] {
            fs::create_dir_all(fixture.path().join(folder)).unwrap();
        }
        fixture.git(&["init", "--quiet", "--bare", "--template=", "."], b"");
        fixture.git(&["config", "uploadpack.allowAnySHA1InWant", "true"], b"");
        fixture
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn router(&self) -> PathBuf {
        self.path().join("router")
    }

    pub(crate) fn home(&self) -> PathBuf {
        self.path().join("home")
    }

    /// The repository's own Git, with nobody's configuration.
    pub(crate) fn git(&self, arguments: &[&str], input: &[u8]) -> String {
        let repository = self.path().join("github/owner/plugins");
        fs::create_dir_all(&repository).unwrap();
        let mut child = Command::new(GIT)
            .args(arguments)
            .current_dir(&repository)
            .env_clear()
            .env("HOME", self.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", "fixture")
            .env("GIT_CONFIG_KEY_1", "user.email")
            .env("GIT_CONFIG_VALUE_1", "fixture@example.invalid")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "git {arguments:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Goes straight into Git's store, so names that this disk cannot hold work as well.
    pub(crate) fn commit(&self, entries: &[(&str, Entry<'_>)]) -> GitHubCommit {
        self.git(&["read-tree", "--empty"], b"");
        for (path, entry) in entries {
            let (mode, contents) = match entry {
                Entry::File(contents) => ("100644", *contents),
                Entry::Program(contents) => ("100755", *contents),
                Entry::Link(target) => ("120000", target.as_bytes()),
                Entry::Submodule => ("160000", b"".as_slice()),
            };
            let object = match entry {
                Entry::Submodule => "1".repeat(40),
                Entry::File(_) | Entry::Program(_) | Entry::Link(_) => {
                    self.git(&["hash-object", "-w", "--stdin"], contents)
                }
            };
            let line = format!("{mode},{object},{path}");
            self.git(&["update-index", "--add", "--cacheinfo", &line], b"");
        }
        let tree = self.git(&["write-tree"], b"");
        self.at(&self.git(&["commit-tree", &tree, "-m", "fixture"], b""))
    }

    pub(crate) fn at(&self, commit: &str) -> GitHubCommit {
        GitHubCommit {
            owner: "owner".to_owned().try_into().unwrap(),
            repository: "plugins".to_owned().try_into().unwrap(),
            commit: CommitId::new(commit).unwrap(),
        }
    }

    pub(crate) fn environment(&self) -> Vec<(OsString, OsString)> {
        vec![
            ("HOME".into(), self.home().into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("GIT_DIR".into(), "/nowhere".into()),
        ]
    }

    pub(crate) fn source(&self) -> GitHubCommits {
        self.source_with(GIT.into())
    }

    pub(crate) fn source_with(&self, executable: PathBuf) -> GitHubCommits {
        GitHubCommits::from_folder(executable, self.environment(), self.path().join("github"))
    }
}

pub(crate) fn name(text: &str) -> PluginName {
    PluginName::new(text).unwrap()
}

pub(crate) fn plugin(plugin: &str, commit: &GitHubCommit, folder: &str) -> PluginReference {
    PluginReference {
        name: name(plugin),
        source: PluginSource::GitHub {
            commit: commit.clone(),
            folder: PluginFolder::new(folder).unwrap(),
        },
    }
}

pub(crate) fn workspace(number: u8) -> WorkspaceId {
    format!("019ac19f-aa00-7000-8000-{number:012x}")
        .parse()
        .unwrap()
}

pub(crate) const ALL_PROGRAMS: [PluginProgram; 3] = [
    PluginProgram::Claude,
    PluginProgram::Codex,
    PluginProgram::Antigravity,
];

pub(crate) fn request(plugins: Vec<PluginReference>) -> PreparationRequest {
    PreparationRequest {
        workspace_id: workspace(1),
        plugins,
        programs: BTreeSet::from(ALL_PROGRAMS),
    }
}

pub(crate) fn run(text: &str) -> MacRun {
    MacRun::new(text).unwrap()
}
