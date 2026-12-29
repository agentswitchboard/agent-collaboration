//! Physical crash cuts for the native approval store: the process that owns the
//! SQLite file holds at a named point of its commit until the parent kills it
//! with OS `SIGKILL`.
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicI64, AtomicU64, Ordering},
};

use super::{NativeApprovalStoreFixture, StoreClock};

/// Where the owning process stops inside the applying transaction's commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CrashCut {
    /// Every write applied inside the open `BEGIN IMMEDIATE`, before `COMMIT`.
    BeforeCommit,
    /// `COMMIT` returned; the reply and released effects are withheld.
    AfterCommit,
}

impl CrashCut {
    pub const ALL: [Self; 2] = [Self::BeforeCommit, Self::AfterCommit];

    pub const fn name(self) -> &'static str {
        match self {
            Self::BeforeCommit => "before-commit",
            Self::AfterCommit => "after-commit",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cut| cut.name() == name)
    }

    /// The line the owning process prints once it holds at this cut.
    pub fn marker(self) -> String {
        format!("APPROVAL_CRASH_CUT_HELD:{}", self.name())
    }

    /// Announces the cut and never returns; only the parent's `SIGKILL` ends it.
    pub(super) async fn hold_until_killed(self) -> ! {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{}", self.marker()).unwrap();
        stdout.flush().unwrap();
        drop(stdout);
        let never: std::convert::Infallible = std::future::pending().await;
        match never {}
    }
}

/// What a crash-cut child needs to apply the same command as its parent would.
#[derive(Clone, Debug)]
pub struct CrashCutAttachment {
    pub workspace: PathBuf,
    pub clock_millis: i64,
    pub next_id: u64,
}

impl NativeApprovalStoreFixture {
    /// The next applying commit holds at `cut` instead of returning.
    pub fn arm_crash_cut(&self, cut: CrashCut) {
        *self
            .armed_crash_cut
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cut);
    }

    pub(super) fn take_crash_cut(&self) -> Option<CrashCut> {
        self.armed_crash_cut
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// The workspace, clock and identity counter a child continues from.
    pub fn crash_cut_attachment(&self) -> CrashCutAttachment {
        CrashCutAttachment {
            workspace: self.workspace.clone(),
            clock_millis: self.clock.0.load(Ordering::Relaxed),
            next_id: self.ids.load(Ordering::Relaxed),
        }
    }

    /// Opens a parent's store in a child without migrating, seeding or owning it.
    pub fn attach(attachment: &CrashCutAttachment) -> Self {
        assert!(
            attachment.workspace.join("approvals.sqlite").is_file(),
            "a crash-cut child must attach to an existing store"
        );
        Self {
            workspace: attachment.workspace.clone(),
            clock: StoreClock(AtomicI64::new(attachment.clock_millis)),
            ids: AtomicU64::new(attachment.next_id),
            clock_ids: std::sync::atomic::AtomicBool::new(false),
            vm_steps: None,
            owns_workspace: false,
            armed_crash_cut: std::sync::Mutex::new(None),
        }
    }

    /// A byte copy of this closed store, continuing from the same clock and
    /// identity counter, that applies the command without a cut.
    pub fn fork_control(&self) -> Self {
        let attachment = self.crash_cut_attachment();
        let workspace = PathBuf::from(format!("{}-control", attachment.workspace.display()));
        std::fs::create_dir(&workspace).unwrap();
        for suffix in ["", "-wal"] {
            let source = PathBuf::from(format!("{}{suffix}", self.database_path().display()));
            if source.exists() {
                let target = workspace.join(format!("approvals.sqlite{suffix}"));
                std::fs::copy(&source, target).unwrap();
            }
        }
        Self {
            workspace,
            clock: StoreClock(AtomicI64::new(attachment.clock_millis)),
            ids: AtomicU64::new(attachment.next_id),
            clock_ids: std::sync::atomic::AtomicBool::new(self.clock_ids.load(Ordering::Relaxed)),
            vm_steps: None,
            owns_workspace: true,
            armed_crash_cut: std::sync::Mutex::new(None),
        }
    }

    /// Every schema object and row in the store, read by a separate `sqlite3`
    /// process with `PRAGMA query_only = ON`: the first logical SQLite snapshot,
    /// taken before any store open, migration, recovery or retry by product
    /// code. It is not a claim that the file and WAL bytes stay untouched:
    /// `sqlite3` itself may checkpoint or recover the WAL when it opens them.
    pub fn whole_store_image(&self) -> String {
        whole_store_image(&self.database_path())
    }
}

fn whole_store_image(database: &Path) -> String {
    let output = std::process::Command::new("sqlite3")
        .arg("-batch")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg("-cmd")
        .arg("PRAGMA query_only = ON;")
        .arg(database)
        .arg(".dump")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "read-only sqlite3 image failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let image = String::from_utf8(output.stdout).unwrap();
    assert!(
        is_complete_dump(&image),
        "sqlite3 printed an incomplete or failed dump of {}:\n{image}",
        database.display()
    );
    assert!(
        image.contains("approval_lifecycle_requests"),
        "the read-only image must include the approval schema"
    );
    image
}

/// `sqlite3` can exit 0 after printing an error (`ERROR:` or its
/// `/**** ERROR:` banner) and `ROLLBACK;`. Only a dump with no error line whose
/// last non-empty line is exactly `COMMIT;` is a whole image.
fn is_complete_dump(image: &str) -> bool {
    !image
        .lines()
        .any(|line| line.starts_with("ERROR:") || line.starts_with("/**** ERROR:"))
        && image.lines().map(str::trim).rfind(|line| !line.is_empty()) == Some("COMMIT;")
}
