//! V12 physical crash cuts on the Tokio host for the three governance-side
//! writers: R45 Workspace Bot raise, R46 workspace collaboration accept and R47
//! recorded owner decision.
//!
//! The parent arranges the state through the real link and runtime, then
//! releases every store. A re-executed child process opens the same root as
//! its only owner, arms a hold on the writer's owning store, applies the
//! command through its production entrance and holds either with every
//! statement applied inside the open `BEGIN IMMEDIATE`, or after `COMMIT` with
//! the reply withheld. The parent kills it with OS `SIGKILL`.
//!
//! An uncut control applies the same command to a byte copy of the root and is
//! imaged while it holds at the same cut. The first read after the kill, taken
//! before any process reopens the root, must equal that image for every owner;
//! before commit the writer's owner must also equal its own pre-image byte for
//! byte. R47's atomic boundary is the owning Workspace batch: the Person actor
//! and the drain mark may commit in earlier Central batches
//! (`owner_decision_application.rs`, `apply_owner_decision_held`), so Central
//! and the Workspace are compared as separate owners. A retry then reaches the
//! control's final image and a replay writes nothing.
use std::{os::unix::process::ExitStatusExt as _, path::Path, process::Stdio};

use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_tokio::{
    ObjectStorage,
    test_support::{RootOwner, socket_root, start_session_link_fixture},
};
use fleet_runtime::HeldPause;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use super::{
    approval_writer_crash_cut_families::{Arranged, WriterFamily, ensure},
    approval_writer_crash_cut_images::{
        OWNER_DIRECTORIES, StoreImages, comparable, difference, known_ids, link_admissions, owner,
        owner_directory_entries, owner_images, without_link_admissions,
    },
    fixture::signed_clock,
};

const ROOT_ENV: &str = "V12_CRASH_CUT_ROOT";
const CUT_ENV: &str = "V12_CRASH_CUT";
const ARRANGED_ENV: &str = "V12_CRASH_CUT_ARRANGED";
/// POSIX `SIGKILL`; `start_kill` sends it on Unix.
const SIGKILL: i32 = 9;

/// Where the owning process stops in the writer's commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CrashCut {
    /// Every statement applied inside the open `BEGIN IMMEDIATE`, before `COMMIT`.
    BeforeCommit,
    /// `COMMIT` returned; the alarm publication and the reply are withheld.
    AfterCommit,
}

impl CrashCut {
    const ALL: [Self; 2] = [Self::BeforeCommit, Self::AfterCommit];

    const fn name(self) -> &'static str {
        match self {
            Self::BeforeCommit => "before-commit",
            Self::AfterCommit => "after-commit",
        }
    }

    fn from_name(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|cut| cut.name() == name)
            .ok_or_else(|| format!("unknown crash cut {name}").into())
    }

    fn marker(self) -> String {
        format!("V12_CRASH_CUT_HELD:{}", self.name())
    }

    /// Holds one owning store's next batch at this cut.
    fn hold(self, store: &ObjectStorage) -> HeldPause {
        match self {
            Self::BeforeCommit => store.hold_before_store_commit(),
            Self::AfterCommit => store.hold_alarm_publication(),
        }
    }
}

/// Copies every owner file of a released root, so a control applies the same
/// command to the same bytes.
fn copy_owners(from: &Path, to: &Path) -> Result<()> {
    for directory in OWNER_DIRECTORIES {
        let Some(entries) = owner_directory_entries(from, directory)? else {
            continue;
        };
        let target = to.join("modern").join(directory);
        std::fs::create_dir_all(&target)
            .map_err(|err| format!("create {} for control copy: {err}", target.display()))?;
        for entry in entries {
            let file = entry?.path();
            let name = file.file_name().ok_or("owner file name")?;
            let name = name.to_string_lossy();
            if name.ends_with(".sqlite") || name.ends_with(".sqlite-wal") {
                std::fs::copy(&file, target.join(&*name)).map_err(|err| {
                    format!("copy {} to {}: {err}", file.display(), target.display())
                })?;
            }
        }
    }
    Ok(())
}

/// The uncut control's images while it holds at the cut, its answer, and its
/// final images.
struct Control {
    at_cut: StoreImages,
    answer: String,
    finished: StoreImages,
}

async fn run_control(
    family: WriterFamily,
    cut: CrashCut,
    root: &Path,
    arranged: &Arranged,
) -> Result<Control> {
    let copy = socket_root()?;
    copy_owners(root, copy.path())?;
    let owner = RootOwner::open(copy.path(), signed_clock()?).await?;
    let mut held = family
        .hold_owner(&owner.host, arranged, |store| cut.hold(store))
        .await?;
    let origin = owner.origin();
    // Race the command against its hold, as the child does: a control that
    // answers without reaching the cut fails here, by name, not at a timeout.
    let mut apply = Box::pin(family.apply(&owner.host, &origin, arranged));
    let early = tokio::select! {
        applied = &mut apply => Some(applied),
        () = held.until_held() => None,
    };
    if let Some(applied) = early {
        drop(apply);
        // Release before joining shutdown: a batch that still reaches the
        // armed point must not wait on this hold while the close waits on it.
        held.release();
        owner.close().await?;
        return Err(format!(
            "the {family:?} control answered instead of holding at {cut:?}: {applied:?}"
        )
        .into());
    }
    let at_cut = owner_images(copy.path());
    held.release();
    let answer = apply.await;
    let control = Control {
        at_cut: at_cut?,
        answer: answer?,
        finished: owner_images(copy.path())?,
    };
    owner.close().await?;
    Ok(control)
}

/// The child half: own the parent's root, arm the cut and apply until killed.
async fn run_child_until_killed(family: WriterFamily) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var(ROOT_ENV)?);
    let cut = CrashCut::from_name(&std::env::var(CUT_ENV)?)?;
    let arranged: Arranged = serde_json::from_str(&std::env::var(ARRANGED_ENV)?)?;
    let owner = RootOwner::open(&root, signed_clock()?).await?;
    let mut held = family
        .hold_owner(&owner.host, &arranged, |store| cut.hold(store))
        .await?;
    let origin = owner.origin();
    let holding = async move {
        held.until_held().await;
        println!("{}", cut.marker());
        let never: std::convert::Infallible = std::future::pending().await;
        match never {}
    };
    tokio::select! {
        applied = family.apply(&owner.host, &origin, &arranged) => {
            Err(format!("{family:?} returned instead of holding at {cut:?}: {applied:?}").into())
        }
        never = holding => match never {},
    }
}

/// Starts the owning child, waits for it to hold at `cut`, and kills it.
async fn kill_owner_at(
    test_fn: &str,
    cut: CrashCut,
    root: &Path,
    arranged: &Arranged,
) -> Result<()> {
    let (_, module) = module_path!()
        .split_once("::")
        .ok_or("integration test module path")?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", &format!("{module}::{test_fn}"), "--nocapture"])
        .env(ROOT_ENV, root)
        .env(CUT_ENV, cut.name())
        .env(ARRANGED_ENV, serde_json::to_string(arranged)?)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("child stdout")?).lines();
    let marker = cut.marker();
    loop {
        match lines.next_line().await? {
            Some(line) if line == marker => break,
            Some(_) => {}
            None => {
                return Err(format!(
                    "the child exited before holding at {cut:?}; its selector may match nothing"
                )
                .into());
            }
        }
    }
    child.start_kill()?;
    let status = child.wait().await?;
    ensure(status.signal() == Some(SIGKILL), || {
        format!("the owning child must end by SIGKILL, got {status:?}")
    })
}

fn ensure_same(stage: &str, expected: &StoreImages, observed: &StoreImages) -> Result<()> {
    ensure(expected == observed, || {
        format!("{stage}:\n{}", difference(expected, observed))
    })
}

async fn crash_cut_family(family: WriterFamily, test_fn: &str) -> Result<()> {
    if std::env::var_os(ROOT_ENV).is_some() {
        return run_child_until_killed(family).await;
    }
    for cut in CrashCut::ALL {
        crash_cut_once(family, cut, test_fn).await?;
    }
    Ok(())
}

async fn crash_cut_once(family: WriterFamily, cut: CrashCut, test_fn: &str) -> Result<()> {
    // Arrange: the committed state, released by this process.
    let mut fixture = start_session_link_fixture(signed_clock()?).await?;
    let arranged = family.arrange(&fixture).await?;
    fixture.release_stores().await?;
    let root = fixture.root_path().to_owned();
    let pre = owner_images(&root)?;
    let known = known_ids(&pre);
    let cut_owner = family.cut_owner(&arranged)?;
    let pre_owner = owner(&pre, &cut_owner)?;
    let connections = family.link_connections_per_apply();

    // The uncut control holds at the same cut on a byte copy. Before commit
    // the writer's owner is untouched; after commit it already holds the final
    // state, so the held batch is the writer's one atomic batch.
    let control = run_control(family, cut, &root, &arranged).await?;
    let expected_first = comparable(&control.at_cut, &known);
    let expected_final = comparable(&control.finished, &known);
    ensure(
        link_admissions(&control.finished) == link_admissions(&pre) + connections,
        || format!("{family:?}: the control admitted an unexpected number of connections"),
    )?;
    match cut {
        CrashCut::BeforeCommit => ensure(owner(&control.at_cut, &cut_owner)? == pre_owner, || {
            format!("{family:?}: the control held after its writer's owner changed")
        })?,
        CrashCut::AfterCommit => {
            ensure(
                owner(&expected_first, &cut_owner)? == owner(&expected_final, &cut_owner)?,
                || {
                    format!(
                        "{family:?}: the writer's owner changed after the held commit:\n{}",
                        difference(&expected_first, &expected_final)
                    )
                },
            )?;
            ensure(owner(&control.at_cut, &cut_owner)? != pre_owner, || {
                format!("{family:?}: the control held before its writer committed")
            })?;
        }
    }
    family.check_final_effect(&pre, &control.finished, &cut_owner)?;

    // Act: the owning process dies at the cut.
    kill_owner_at(test_fn, cut, &root, &arranged).await?;

    // Assert: the first read, before any process reopens the root.
    let first = owner_images(&root)?;
    if cut == CrashCut::BeforeCommit {
        ensure(owner(&first, &cut_owner)? == pre_owner, || {
            format!(
                "{family:?} {cut:?}: the writer's owner differs from its pre-image:\n{}",
                difference(&pre, &first)
            )
        })?;
    }
    ensure_same(
        &format!(
            "{family:?} {cut:?}: first read after SIGKILL differs from the control at the cut"
        ),
        &expected_first,
        &comparable(&first, &known),
    )?;

    // A retry reaches the control's final image; a replay writes nothing. Each
    // further signed-in connection adds only its own bearer's admission row.
    fixture.restart_host().await?;
    let origin = fixture.origin();
    let retried = family.apply(&fixture.host, &origin, &arranged).await?;
    let retried_images = owner_images(&root)?;
    if cut == CrashCut::AfterCommit {
        ensure(
            owner(&retried_images, &cut_owner)? == owner(&first, &cut_owner)?,
            || format!("{family:?}: the retry wrote the committed writer again"),
        )?;
    }
    if family.answer_is_exact() {
        ensure(retried == control.answer, || {
            format!(
                "{family:?} {cut:?}: retry answered {retried}, the control {}",
                control.answer
            )
        })?;
    }
    ensure(
        link_admissions(&retried_images) == link_admissions(&control.finished) + connections,
        || format!("{family:?} {cut:?}: the retry admitted an unexpected number of connections"),
    )?;
    ensure_same(
        &format!("{family:?} {cut:?}: retry did not reach the control's final image"),
        &comparable(&without_link_admissions(&control.finished), &known),
        &comparable(&without_link_admissions(&retried_images), &known),
    )?;
    let replayed = family.apply(&fixture.host, &origin, &arranged).await?;
    ensure(replayed == retried, || {
        format!("{family:?} {cut:?}: replay answered {replayed}, the retry {retried}")
    })?;
    let replayed_images = owner_images(&root)?;
    ensure(
        link_admissions(&replayed_images) == link_admissions(&retried_images) + connections,
        || format!("{family:?} {cut:?}: the replay admitted an unexpected number of connections"),
    )?;
    ensure_same(
        &format!("{family:?} {cut:?}: replay wrote"),
        &without_link_admissions(&retried_images),
        &without_link_admissions(&replayed_images),
    )?;
    println!(
        "{family:?} {cut:?}: first read matched the control at the cut; retry reached its final image; replay wrote nothing"
    );
    fixture.close().await
}

#[tokio::test]
async fn bot_raise_crash_cuts_keep_the_exact_owner_images_and_one_effect() -> Result<()> {
    crash_cut_family(
        WriterFamily::BotRaise,
        "bot_raise_crash_cuts_keep_the_exact_owner_images_and_one_effect",
    )
    .await
}

#[tokio::test]
async fn collaboration_accept_crash_cuts_keep_the_exact_owner_images_and_one_effect() -> Result<()>
{
    crash_cut_family(
        WriterFamily::CollaborationAccept,
        "collaboration_accept_crash_cuts_keep_the_exact_owner_images_and_one_effect",
    )
    .await
}

#[tokio::test]
async fn owner_decision_crash_cuts_keep_the_exact_owner_images_and_one_effect() -> Result<()> {
    crash_cut_family(
        WriterFamily::OwnerDecisionRecord,
        "owner_decision_crash_cuts_keep_the_exact_owner_images_and_one_effect",
    )
    .await
}
