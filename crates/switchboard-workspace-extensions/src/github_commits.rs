//! Pinned commits of GitHub, read with the Mac's own Git.
//!
//! Git runs without the owner's configuration, hooks and prompts. Only the owner's
//! `credential.*` settings are passed on, through the environment, because other
//! processes can read a command line. Files are read from Git's store. There is no
//! checkout, so no filter, line-ending change or hook of the repository applies.
use crate::{
    CommitDownload, CommitEntry, CommitSource, FolderListing, GitHubCommit, PluginError,
    PluginFolder, SourceFuture, WriteAllowance,
    commit_listing::{TreeEntry, TreeObject, parse_tree_entry},
    git_process::{GitProcess, read_start},
};
use std::{
    ffi::{OsStr, OsString},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

/// Bash outside its POSIX mode counts `ulimit -f` in blocks of this size. `/bin/sh` is
/// another shell on each system, with 512 or 1024.
const LIMIT_BLOCK_BYTES: u64 = 1024;
/// The system itself stops a process that writes a larger file.
const WITH_FILE_SIZE_LIMIT: &str = r#"set +o posix && ulimit -f "$1" && shift && exec "$@""#;

const CLOSED_CONFIGURATION: &[(&str, &str)] = &[
    ("core.hooksPath", "/dev/null"),
    ("core.askPass", ""),
    ("core.attributesFile", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("protocol.allow", "never"),
    ("fetch.unpackLimit", "1"),
    ("transfer.unpackLimit", "1"),
    ("fetch.recurseSubmodules", "false"),
    ("gc.auto", "0"),
    ("maintenance.auto", "false"),
];

enum Remote {
    GitHub,
    #[cfg(test)]
    FolderOnThisDisk(PathBuf),
}

/// The Host gives the program's path and the environment. Neither is read here.
pub struct GitHubCommits {
    executable: PathBuf,
    environment: Vec<(OsString, OsString)>,
    remote: Remote,
}

type Setting = (OsString, OsString);

impl GitHubCommits {
    #[must_use]
    pub fn new(executable: PathBuf, environment: Vec<(OsString, OsString)>) -> Self {
        Self {
            executable,
            environment: environment
                .into_iter()
                .filter(|(name, _)| !name.as_bytes().starts_with(b"GIT_"))
                .collect(),
            remote: Remote::GitHub,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_folder(
        executable: PathBuf,
        environment: Vec<(OsString, OsString)>,
        repositories: PathBuf,
    ) -> Self {
        Self {
            remote: Remote::FolderOnThisDisk(repositories),
            ..Self::new(executable, environment)
        }
    }

    fn address(&self, commit: &GitHubCommit) -> String {
        let GitHubCommit {
            owner, repository, ..
        } = commit;
        match &self.remote {
            Remote::GitHub => format!("https://github.com/{owner}/{repository}.git"),
            #[cfg(test)]
            Remote::FolderOnThisDisk(root) => {
                format!("file://{}/{owner}/{repository}", root.display())
            }
        }
    }

    fn allowed_protocol(&self) -> &'static str {
        match self.remote {
            Remote::GitHub => "protocol.https.allow",
            #[cfg(test)]
            Remote::FolderOnThisDisk(_) => "protocol.file.allow",
        }
    }

    /// Every variable of the owner's environment except Git's own.
    fn with_environment(&self, mut command: Command) -> Command {
        command
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn closed(&self, command: Command, credentials: &[Setting]) -> Command {
        let mut command = self.with_environment(command);
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_NO_REPLACE_OBJECTS", "1");
        let protocol = (self.allowed_protocol(), "always");
        let settings = CLOSED_CONFIGURATION
            .iter()
            .chain([&protocol])
            .map(|(name, value)| (OsStr::new(name), OsStr::new(value)))
            .chain(credentials.iter().map(|(n, v)| (n.as_ref(), v.as_ref())));
        let mut count = 0;
        for (name, value) in settings {
            command
                .env(format!("GIT_CONFIG_KEY_{count}"), name)
                .env(format!("GIT_CONFIG_VALUE_{count}"), value);
            count += 1;
        }
        command.env("GIT_CONFIG_COUNT", count.to_string());
        command
    }

    fn in_store(&self, store: &Path, arguments: &[&str]) -> Command {
        let mut command = self.closed(Command::new(&self.executable), &[]);
        command.arg("--git-dir").arg(store).args(arguments);
        command
    }

    /// The only command that sees the owner's configuration. It prints settings and
    /// starts nothing.
    async fn owner_credentials(
        &self,
        directory: &Path,
        cancel: &CancellationToken,
    ) -> Result<Vec<Setting>, PluginError> {
        let directory = tokio::fs::canonicalize(directory).await?;
        let mut command = self.with_environment(Command::new(&self.executable));
        command
            .args(["config", "--includes", "--null", "--get-regexp"])
            .arg(r"^credential\.")
            // No repository around the Router's folder may add settings.
            .env(
                "GIT_CEILING_DIRECTORIES",
                directory.parent().unwrap_or(&directory),
            )
            .current_dir(&directory)
            .stdout(Stdio::piped());
        let mut process = GitProcess::start(command)?;
        let stdout = process.child.stdout.take();
        let (status, output) = process
            .finish(cancel, async {
                match stdout {
                    Some(pipe) => read_start(pipe, 256 * 1024).await,
                    None => Ok(Vec::new()),
                }
            })
            .await?;
        // Git ends with 1 when no setting matches.
        if !status.success() {
            return Ok(Vec::new());
        }
        Ok(output
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .map(|record| {
                let mut parts = record.splitn(2, |byte| *byte == b'\n');
                let name = parts.next().unwrap_or_default();
                // A name without a value means true.
                let value = parts.next().unwrap_or(b"true");
                (
                    OsStr::from_bytes(name).to_owned(),
                    OsStr::from_bytes(value).to_owned(),
                )
            })
            .collect())
    }

    async fn download_commit(
        &self,
        commit: &GitHubCommit,
        store: &Path,
        limit_bytes: u64,
        cancel: &CancellationToken,
    ) -> Result<CommitDownload, PluginError> {
        let blocks = limit_bytes / LIMIT_BLOCK_BYTES;
        if blocks == 0 {
            return Ok(CommitDownload::OverLimit { reached: 0 });
        }
        tokio::fs::create_dir(store).await?;
        let credentials = self.owner_credentials(store, cancel).await?;
        let mut init = self.closed(Command::new(&self.executable), &[]);
        init.args(["init", "--quiet", "--bare", "--template="])
            .arg(store);
        let (status, ()) = GitProcess::start(init)?
            .finish(cancel, async { Ok(()) })
            .await?;
        if !status.success() {
            return Err(PluginError::SourceUnreadable("Git could not make a store"));
        }

        let mut shell = Command::new("/bin/bash");
        shell
            // `-p` keeps Bash from running a file that the environment names.
            .args([
                "-p",
                "-c",
                WITH_FILE_SIZE_LIMIT,
                "bash",
                &blocks.to_string(),
            ])
            .arg(&self.executable)
            .arg("--git-dir")
            .arg(store)
            .args(["fetch", "--quiet", "--depth", "1", "--no-tags"])
            .args(["--no-recurse-submodules", "--no-write-fetch-head"])
            .args([&self.address(commit), commit.commit.as_str()]);
        let mut fetch = self.closed(shell, &credentials);
        fetch.stderr(Stdio::piped());
        let mut process = GitProcess::start(fetch)?;
        let stderr = process.child.stderr.take();
        let (status, message) = process
            .finish(cancel, async {
                match stderr {
                    Some(pipe) => read_start(pipe, 1024).await,
                    None => Ok(Vec::new()),
                }
            })
            .await?;
        let packs = pack_sizes(store).await?;
        if !status.success() {
            let largest = packs.iter().copied().max().unwrap_or(0);
            if largest >= blocks * LIMIT_BLOCK_BYTES {
                return Ok(CommitDownload::OverLimit { reached: largest });
            }
            tracing::warn!(
                message = %String::from_utf8_lossy(&message).trim(),
                "Git could not download a workspace plugin"
            );
            return Err(PluginError::SourceUnreadable(
                "Git could not download the commit with this Mac's access",
            ));
        }
        self.check_is_commit(commit, store, cancel).await?;
        Ok(CommitDownload::Complete {
            bytes: packs.iter().sum(),
        })
    }

    /// The id of a tag object has the same form.
    async fn check_is_commit(
        &self,
        commit: &GitHubCommit,
        store: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), PluginError> {
        let mut command = self.in_store(store, &["cat-file", "-t", commit.commit.as_str()]);
        command.stdout(Stdio::piped());
        let mut process = GitProcess::start(command)?;
        let stdout = process.child.stdout.take();
        let (_, kind) = process
            .finish(cancel, async {
                match stdout {
                    Some(pipe) => read_start(pipe, 64).await,
                    None => Ok(Vec::new()),
                }
            })
            .await?;
        if kind != b"commit\n" {
            return Err(PluginError::SourceUnreadable("the id is not a commit"));
        }
        Ok(())
    }

    /// Follow the folder one name at a time, so a link on the way is seen as one.
    async fn folder_object(
        &self,
        commit: &GitHubCommit,
        folder: &PluginFolder,
        store: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, PluginError> {
        let mut object = commit.commit.as_str().to_owned();
        for name in folder.components() {
            let arguments = ["ls-tree", "-z", object.as_str(), "--", name];
            let mut found = None;
            self.for_each_tree_entry(store, &arguments, cancel, |entry| {
                found = Some(entry.object);
                Ok(true)
            })
            .await?;
            object = match found {
                Some(TreeObject::Folder { object }) => object,
                Some(TreeObject::Link) => {
                    return Err(PluginError::invalid("the plugin's folder is a link"));
                }
                Some(TreeObject::File { .. } | TreeObject::Submodule) | None => {
                    return Err(PluginError::SourceUnreadable(
                        "the commit has no such folder",
                    ));
                }
            };
        }
        Ok(object)
    }

    /// `each` returns whether to go on. A stop ends Git at once.
    async fn for_each_tree_entry(
        &self,
        store: &Path,
        arguments: &[&str],
        cancel: &CancellationToken,
        mut each: impl FnMut(TreeEntry) -> Result<bool, PluginError> + Send,
    ) -> Result<(), PluginError> {
        let mut command = self.in_store(store, arguments);
        command.stdout(Stdio::piped());
        let mut process = GitProcess::start(command)?;
        let stdout = process.child.stdout.take();
        let (status, stopped) = process
            .finish(cancel, async {
                let Some(pipe) = stdout else { return Ok(false) };
                let mut records = BufReader::new(pipe);
                let mut record = Vec::new();
                while records.read_until(0, &mut record).await? != 0 {
                    if record.pop() != Some(0) {
                        break;
                    }
                    // Closing the pipe is what ends Git.
                    if !each(parse_tree_entry(&record)?)? {
                        return Ok(true);
                    }
                    record.clear();
                }
                Ok(false)
            })
            .await?;
        if !status.success() && !stopped {
            return Err(PluginError::SourceUnreadable("the folder is not readable"));
        }
        Ok(())
    }

    async fn list(
        &self,
        commit: &GitHubCommit,
        folder: &PluginFolder,
        store: &Path,
        allowance: WriteAllowance,
        cancel: &CancellationToken,
    ) -> Result<FolderListing, PluginError> {
        let object = self.folder_object(commit, folder, store, cancel).await?;
        let arguments = ["ls-tree", "-r", "-t", "-l", "-z", object.as_str()];
        let mut entries = Vec::new();
        let (mut bytes, mut files, mut folders) = (0_u64, 0, 0);
        let mut over = false;
        self.for_each_tree_entry(store, &arguments, cancel, |TreeEntry { path, object }| {
            entries.push(match object {
                TreeObject::Folder { .. } => {
                    folders += 1;
                    CommitEntry::Folder { path }
                }
                TreeObject::File {
                    object,
                    size,
                    executable,
                } => {
                    files += 1;
                    bytes = bytes.saturating_add(size);
                    CommitEntry::File {
                        path,
                        object,
                        size,
                        executable,
                    }
                }
                TreeObject::Link => {
                    return Err(PluginError::invalid(format!("{path} is a link")));
                }
                TreeObject::Submodule => {
                    return Err(PluginError::invalid(format!("{path} is a submodule")));
                }
            });
            // Empty folders count too: a commit can name the same one without end.
            over = bytes > allowance.bytes || files.max(folders) > allowance.files;
            Ok(!over)
        })
        .await?;
        Ok(if over {
            FolderListing::OverLimit {
                bytes,
                files: files.max(folders),
            }
        } else {
            FolderListing::Complete(entries)
        })
    }

    async fn write(
        &self,
        store: &Path,
        entries: &[CommitEntry],
        destination: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), PluginError> {
        let mut command = self.in_store(store, &["cat-file", "--batch", "--buffer"]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = GitProcess::start(command)?;
        let (stdin, stdout) = (process.child.stdin.take(), process.child.stdout.take());
        let (Some(mut requests), Some(answers)) = (stdin, stdout) else {
            return Err(PluginError::SourceUnreadable("Git could not be started"));
        };
        let mut list = String::new();
        for entry in entries {
            if let CommitEntry::File { object, .. } = entry {
                list.push_str(object);
                list.push('\n');
            }
        }
        let (status, _) = process
            .finish(cancel, async {
                tokio::try_join!(
                    async {
                        requests.write_all(list.as_bytes()).await?;
                        drop(requests);
                        Ok(())
                    },
                    write_answers(BufReader::new(answers), entries, destination),
                )
            })
            .await?;
        if !status.success() {
            return Err(PluginError::SourceUnreadable("a file is not readable"));
        }
        Ok(())
    }
}

/// Git answers each request with a line of id, type and size, the contents and a line end.
async fn write_answers(
    mut answers: BufReader<tokio::process::ChildStdout>,
    entries: &[CommitEntry],
    destination: &Path,
) -> Result<(), PluginError> {
    let mut line = String::new();
    for entry in entries {
        match entry {
            CommitEntry::Folder { path } => tokio::fs::create_dir(destination.join(path))
                .await
                .map_err(|error| two_names_for_one_file(error, path))?,
            CommitEntry::File {
                path,
                object,
                size,
                executable,
            } => {
                line.clear();
                answers.read_line(&mut line).await?;
                if line != format!("{object} blob {size}\n") {
                    return Err(PluginError::SourceUnreadable("a file is not readable"));
                }
                let mut file = tokio::fs::File::create_new(destination.join(path))
                    .await
                    .map_err(|error| two_names_for_one_file(error, path))?;
                let written = tokio::io::copy(&mut (&mut answers).take(*size), &mut file).await?;
                if written != *size || answers.read_u8().await? != b'\n' {
                    return Err(PluginError::SourceUnreadable("a file is not readable"));
                }
                let mode = if *executable { 0o755 } else { 0o644 };
                file.set_permissions(std::fs::Permissions::from_mode(mode))
                    .await?;
                file.flush().await?;
            }
        }
    }
    Ok(())
}

/// Git tells `A` from `a`. The Mac's disk usually does not.
fn two_names_for_one_file(error: std::io::Error, path: &str) -> PluginError {
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        PluginError::invalid(format!(
            "{path} has the same name as another file on this Mac"
        ))
    } else {
        error.into()
    }
}

/// Also finds the unfinished pack of a download that the size limit ended.
async fn pack_sizes(store: &Path) -> Result<Vec<u64>, PluginError> {
    let mut sizes = Vec::new();
    let mut files = tokio::fs::read_dir(store.join("objects/pack")).await?;
    while let Some(file) = files.next_entry().await? {
        let name = file.file_name();
        if name.as_bytes().ends_with(b".pack") || name.as_bytes().starts_with(b"tmp_pack") {
            sizes.push(file.metadata().await?.len());
        }
    }
    Ok(sizes)
}

impl CommitSource for GitHubCommits {
    fn download<'a>(
        &'a self,
        commit: &'a GitHubCommit,
        store: &'a Path,
        limit_bytes: u64,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, CommitDownload> {
        Box::pin(self.download_commit(commit, store, limit_bytes, cancel))
    }

    fn list_folder<'a>(
        &'a self,
        commit: &'a GitHubCommit,
        folder: &'a PluginFolder,
        store: &'a Path,
        allowance: WriteAllowance,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, FolderListing> {
        Box::pin(self.list(commit, folder, store, allowance, cancel))
    }

    fn write_files<'a>(
        &'a self,
        store: &'a Path,
        entries: &'a [CommitEntry],
        destination: &'a Path,
        cancel: &'a CancellationToken,
    ) -> SourceFuture<'a, ()> {
        Box::pin(self.write(store, entries, destination, cancel))
    }
}

#[cfg(test)]
#[path = "github_commits_test.rs"]
mod tests;
