//! Launching the signed crash child and reading the store it left behind, against an
//! independent record of what each confirmed prefix of the workload must look like.

use std::{
    collections::BTreeSet,
    path::Path,
    process::{Command, ExitStatus},
};

use switchboard_session_log::{
    ItemState, SearchReadScope, SessionLogKey, SessionLogStore, WaitLocalState,
};
use switchboard_session_payloads::{AssistantBody, ItemBody};

pub const SESSION: &str = "crash-session";

pub fn session_log_folder() -> tempfile::TempDir {
    // A closing SQLite connection can unlink another test process's WAL if it reuses the path.
    tempfile::Builder::new()
        .prefix(&format!("session-log-{}-", std::process::id()))
        .tempdir()
        .expect("temp folder")
}

/// What one child run came to: the steps it confirmed and whether it stopped outright.
pub struct ChildRun {
    pub confirmed: usize,
    pub aborted: bool,
}

pub fn run_child(
    log: &Path,
    workload: &str,
    kill: Option<(usize, &str)>,
    extra: &[&str],
) -> ChildRun {
    run_observed(log, workload, kill, extra, |_, _| {})
}

fn run_observed(
    log: &Path,
    workload: &str,
    kill: Option<(usize, &str)>,
    extra: &[&str],
    observe: impl FnOnce(ExitStatus, usize),
) -> ChildRun {
    let mut command = Command::new(env!("CARGO_BIN_EXE_session-log-writer-child"));
    command.arg(log).arg(workload);
    if let Some((step, point)) = kill {
        command.arg(step.to_string()).arg(point);
    }
    command.args(extra);
    let output = command.output().expect("crash child ran");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let confirmed = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("confirmed "))
        .filter_map(|step| step.parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    observe(output.status, confirmed);
    assert!(
        output.status.success() || output.status.code().is_none(),
        "the child either finished or was stopped outright: {output:?}"
    );
    ChildRun {
        confirmed,
        aborted: !output.status.success(),
    }
}

/// Owns one crash experiment until all of its assertions have run.
pub struct CrashCase {
    folder: tempfile::TempDir,
    evidence: Vec<String>,
    awaiting_read: bool,
}

impl CrashCase {
    pub fn new() -> Self {
        Self {
            folder: session_log_folder(),
            evidence: Vec::new(),
            awaiting_read: false,
        }
    }

    pub fn log(&self) -> std::path::PathBuf {
        self.folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME)
    }

    pub fn run(&mut self, workload: &str, kill: Option<(usize, &str)>, extra: &[&str]) -> ChildRun {
        let cut = kill.map_or_else(
            || "no cut".to_owned(),
            |(step, point)| format!("step={step} point={point}"),
        );
        self.evidence.push(format!("workload={workload} {cut}"));
        run_observed(&self.log(), workload, kill, extra, |status, confirmed| {
            self.evidence
                .push(format!("child={status} confirmed={confirmed}"));
            self.record_files("after child, before reopen");
            self.awaiting_read = true;
        })
    }

    pub async fn snapshot(&mut self, store: &mut SessionLogStore) -> Snapshot {
        self.awaiting_read = true;
        let snapshot = read_snapshot(store).await;
        self.record_files("after read_snapshot");
        snapshot
    }

    pub fn record_files(&mut self, stage: &str) {
        let mut files = match std::fs::read_dir(self.folder.path()) {
            Ok(entries) => entries
                .map(|entry| match entry {
                    Ok(file) => match file.metadata() {
                        Ok(metadata) => format!("{:?}={} bytes", file.file_name(), metadata.len()),
                        Err(error) => {
                            format!("{:?} metadata unavailable ({error})", file.file_name())
                        }
                    },
                    Err(error) => format!("directory entry unavailable ({error})"),
                })
                .collect::<Vec<_>>(),
            Err(error) => vec![format!("directory unavailable ({error})")],
        };
        files.sort();
        self.evidence.push(format!("{stage} {files:?}"));
        self.awaiting_read = false;
    }
}

impl Drop for CrashCase {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.folder.disable_cleanup(true);
            if self.awaiting_read {
                self.record_files("at failure before the read completed");
            }
            eprintln!(
                "kept crash evidence at {}\n{}",
                self.folder.path().display(),
                self.evidence.join("\n")
            );
        }
    }
}

/// The parts of the store a reader sees, in a form an independent record can state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    pub event_kinds: Vec<String>,
    pub view: Vec<(String, ItemState, String)>,
    pub searchable: BTreeSet<String>,
    pub drafts: Vec<(String, String)>,
    pub waits: Vec<(String, WaitLocalState)>,
}

impl Snapshot {
    pub fn kinds(mut self, kinds: &[&str]) -> Self {
        self.event_kinds = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        self
    }

    pub fn view(mut self, rows: &[(&str, ItemState, &str)]) -> Self {
        self.view = rows
            .iter()
            .map(|(item, state, text)| ((*item).to_owned(), *state, (*text).to_owned()))
            .collect();
        self
    }

    pub fn searchable(mut self, words: &[&str]) -> Self {
        self.searchable = words.iter().map(|word| (*word).to_owned()).collect();
        self
    }

    pub fn drafts(mut self, drafts: &[(&str, &str)]) -> Self {
        self.drafts = drafts
            .iter()
            .map(|(item, text)| ((*item).to_owned(), (*text).to_owned()))
            .collect();
        self
    }

    pub fn waits(mut self, waits: &[(&str, WaitLocalState)]) -> Self {
        self.waits = waits
            .iter()
            .map(|(private_ref, state)| ((*private_ref).to_owned(), *state))
            .collect();
        self
    }
}

const SEARCH_WORDS: [&str; 4] = ["alpha", "bravo", "charlie", "delta"];

pub async fn read_snapshot(store: &mut SessionLogStore) -> Snapshot {
    let key = SessionLogKey::new(SESSION);
    let Some(head) = store.head(&key).await.expect("head") else {
        return Snapshot::default();
    };
    let events = store
        .events_after(&head.history_id, 0, 1_000)
        .await
        .expect("events");
    let rebuilt = store
        .rebuild_view_from_log(&head.history_id)
        .await
        .expect("rebuilt view");
    let view = store.view(&head.history_id).await.expect("view");
    assert_eq!(
        view, rebuilt,
        "the kept view always equals the view rebuilt from the log"
    );
    let mut searchable = BTreeSet::new();
    for word in SEARCH_WORDS {
        if !store
            .search(word, &SearchReadScope::ThisMachine, 10)
            .await
            .expect("search")
            .is_empty()
        {
            searchable.insert(word.to_owned());
        }
    }
    let mut drafts = Vec::new();
    for item in ["item-a", "item-b"] {
        for draft in store.draft_texts(&key, item).await.expect("drafts") {
            drafts.push((item.to_owned(), draft.text));
        }
    }
    Snapshot {
        event_kinds: events
            .iter()
            .map(|event| event.record.payload.kind().to_owned())
            .collect(),
        view: view
            .iter()
            .map(|row| {
                let text = match &row.item.body {
                    ItemBody::Assistant {
                        body: AssistantBody::Message { text },
                        ..
                    } => text.text().to_owned(),
                    _ => String::new(),
                };
                (row.item.id.as_str().to_owned(), row.state, text)
            })
            .collect(),
        searchable,
        drafts,
        waits: store
            .approval_waits()
            .await
            .expect("waits")
            .into_iter()
            .map(|wait| (wait.private_ref, wait.local_state))
            .collect(),
    }
}
