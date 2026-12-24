//! V12 physical crash cuts on the Workerd host for the three governance-side
//! writers: R45 Workspace Bot raise, R46 workspace collaboration accept and R47
//! recorded owner decision.
//!
//! The fixture arranges the state through the real link and runtime over a
//! persistence directory, then closes its workerd. A fresh workerd owns that
//! directory with the statement crash-cut barrier bound; the test arms the
//! writer's owning Durable Object (Central, or for R47 the decision's
//! Workspace), applies the command through its production entrance and waits
//! until the owner holds its batch on the barrier, either inside the open
//! storage transaction with every statement applied or after that
//! transaction committed with the outcome withheld. The test then kills that
//! workerd process with OS `SIGKILL` by the PID the bridge reported.
//!
//! An uncut control applies the same command to a byte copy of the directory
//! and is imaged while it holds at the same cut, then continues to its final
//! state. The first read after the kill, taken before any workerd opens the
//! directory again, must equal that image for every owner; before commit the
//! writer's owner must also equal its own pre-image byte for byte. R47's
//! atomic boundary is the owning Workspace batch: the Person actor and the
//! drain mark may commit in earlier Central batches
//! (`owner_decision_application.rs`, `apply_owner_decision_held`), so Central
//! and the Workspace are compared as separate owners. A retry then reaches the
//! control's final image and a replay writes nothing.
use std::{
    future::Future,
    path::{Path, PathBuf},
};

use collaboration_central_conformance::ConformanceResult as Result;
use serde::Deserialize;

use super::super::workerd_host::WorkerdHost;
use super::fixture::Fixture;
use families::{Arranged, WriterFamily, ensure, organization};
use images::{
    StoreImages, comparable, copy_store, difference, known_ids, link_admissions, owner,
    owner_images, without_link_admissions,
};

#[path = "approval_writer_crash_cut_families.rs"]
mod families;
#[path = "approval_writer_crash_cut_images.rs"]
mod images;

/// What the bridge reports on stderr, one JSON object after each tag.
const HELD: &str = "APPROVAL_CRASH_CUT_HELD ";
const WORKERD_PROCESS: &str = "WORKERD_PROCESS ";
const WORKERD_EXITED: &str = "WORKERD_EXITED ";

/// Where the owning Durable Object stops in the writer's commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CrashCut {
    /// Every statement applied inside the open storage transaction.
    BeforeCommit,
    /// The storage transaction committed; the outcome is withheld.
    AfterCommit,
}

impl CrashCut {
    const ALL: [Self; 2] = [Self::BeforeCommit, Self::AfterCommit];

    const fn wire(self) -> &'static str {
        match self {
            Self::BeforeCommit => "beforeCommit",
            Self::AfterCommit => "afterCommit",
        }
    }

    const fn barrier_path(self) -> &'static str {
        match self {
            Self::BeforeCommit => "/before-commit",
            Self::AfterCommit => "/after-commit",
        }
    }
}

#[derive(Deserialize)]
struct HeldAt {
    path: String,
}

#[derive(Deserialize)]
struct WorkerdProcess {
    pid: u32,
}

#[derive(Debug, Deserialize)]
struct WorkerdExit {
    code: Option<i32>,
    signal: Option<String>,
}

/// The first `tag` line the bridge logged at or after `after`.
fn logged<T: for<'de> Deserialize<'de>>(host: &WorkerdHost, after: usize, tag: &str) -> Result<T> {
    let line = host
        .captured_logs()
        .into_iter()
        .skip(after)
        .find_map(|line| line.strip_prefix(tag).map(str::to_owned))
        .ok_or_else(|| format!("the bridge never logged {tag}"))?;
    Ok(serde_json::from_str(&line)?)
}

/// The fixture's sign-in plan with the crash-cut barrier bound.
fn crash_cut_plan(fixture: &Fixture) -> Result<PathBuf> {
    let plan = fixture.plan();
    let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&plan)?)?;
    settings["approvalCrashCut"] = serde_json::Value::Bool(true);
    let path = plan.with_file_name("crash-cut-plan.json");
    std::fs::write(&path, serde_json::to_vec(&settings)?)?;
    Ok(path)
}

/// A workerd that owns `store`, optionally with the crash-cut barrier bound.
async fn open_host(fixture: &Fixture, store: &Path, crash_cut: bool) -> Result<WorkerdHost> {
    let plan = if crash_cut {
        crash_cut_plan(fixture)?
    } else {
        fixture.plan()
    };
    Ok(WorkerdHost::open_persistent_c2(fixture.clock.clone(), &plan, store.to_owned()).await?)
}

/// Starts the organization's runtime, then arms the writer's owner at `cut`.
async fn arm(
    host: &WorkerdHost,
    family: WriterFamily,
    arranged: &Arranged,
    cut: CrashCut,
) -> Result<()> {
    let runtime = host.central(&organization()?).await;
    runtime
        .read(central_storage::Statement {
            sql: "SELECT 1",
            args: vec![],
        })
        .await?;
    let armed: bool = runtime
        .control(
            "approval-crash-cut",
            &serde_json::json!({"owner": family.armed_owner(arranged)?, "cut": cut.wire()}),
        )
        .await?;
    ensure(armed, || {
        format!("{family:?}: the Worker did not arm {cut:?}")
    })
}

/// Applies the command until its owner holds at `cut`; an answer first fails.
async fn until_held<Applied: std::fmt::Debug>(
    host: &WorkerdHost,
    family: WriterFamily,
    cut: CrashCut,
    apply: &mut std::pin::Pin<&mut impl Future<Output = Applied>>,
) -> Result<()> {
    let after = host.captured_logs().len();
    tokio::select! {
        applied = apply.as_mut() => Err(format!(
            "{family:?} answered instead of holding at {cut:?}: {applied:?}"
        ).into()),
        () = host.until_log_after(after, HELD) => {
            let held: HeldAt = logged(host, after, HELD)?;
            ensure(held.path == cut.barrier_path(), || {
                format!("{family:?} held at {} instead of {cut:?}", held.path)
            })
        }
    }
}

/// The uncut control's images while it holds at the cut, its answer, and its
/// final images.
struct Control {
    at_cut: StoreImages,
    answer: String,
    finished: StoreImages,
}

async fn run_control(
    fixture: &Fixture,
    family: WriterFamily,
    cut: CrashCut,
    store: &Path,
    arranged: &Arranged,
    client: &reqwest::Client,
) -> Result<Control> {
    let copy = tempfile::Builder::new()
        .prefix("wcut-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()?;
    copy_store(store, copy.path())?;
    let copy_root = copy.path().canonicalize()?;
    let host = open_host(fixture, &copy_root, true).await?;
    arm(&host, family, arranged, cut).await?;
    let apply = family.apply(&host, client, arranged);
    tokio::pin!(apply);
    until_held(&host, family, cut, &mut apply).await?;
    let at_cut = owner_images(&copy_root)?;
    let continued = host.continue_crash_cut().await?;
    ensure(continued == 1, || {
        format!("{family:?}: the control held {continued} batches at {cut:?}")
    })?;
    let answer = apply.await?;
    host.close().await;
    Ok(Control {
        at_cut,
        answer,
        finished: owner_images(&copy_root)?,
    })
}

/// Owns `store` with a fresh workerd, holds the writer at `cut`, and kills
/// that workerd with OS `SIGKILL`.
async fn kill_owner_at(
    fixture: &Fixture,
    family: WriterFamily,
    cut: CrashCut,
    store: &Path,
    arranged: &Arranged,
    client: &reqwest::Client,
) -> Result<()> {
    let host = open_host(fixture, store, true).await?;
    host.until_log(WORKERD_PROCESS).await;
    let workerd: WorkerdProcess = logged(&host, 0, WORKERD_PROCESS)?;
    arm(&host, family, arranged, cut).await?;
    let apply = family.apply(&host, client, arranged);
    tokio::pin!(apply);
    until_held(&host, family, cut, &mut apply).await?;
    let after = host.captured_logs().len();
    let killed = tokio::process::Command::new("kill")
        .args(["-KILL", &workerd.pid.to_string()])
        .status()
        .await?;
    ensure(killed.success(), || {
        format!("kill -KILL {} failed: {killed:?}", workerd.pid)
    })?;
    host.until_log_after(after, WORKERD_EXITED).await;
    let exit: WorkerdExit = logged(&host, after, WORKERD_EXITED)?;
    ensure(
        exit.code.is_none() && exit.signal.as_deref() == Some("SIGKILL"),
        || format!("the owning workerd must end by SIGKILL, got {exit:?}"),
    )?;
    let applied = apply.await;
    ensure(applied.is_err(), || {
        format!("a killed owner must not answer: {applied:?}")
    })?;
    host.close().await;
    Ok(())
}

fn ensure_same(stage: &str, expected: &StoreImages, observed: &StoreImages) -> Result<()> {
    ensure(expected == observed, || {
        format!("{stage}:\n{}", difference(expected, observed))
    })
}

async fn crash_cut_family(family: WriterFamily) -> Result<()> {
    for cut in CrashCut::ALL {
        crash_cut_once(family, cut).await?;
    }
    Ok(())
}

async fn crash_cut_once(family: WriterFamily, cut: CrashCut) -> Result<()> {
    // Arrange: the committed state, with no workerd owning it.
    let fixture = Fixture::with_persistent_production_dispatcher().await?;
    let arranged = family.arrange(&fixture).await?;
    fixture.host.close().await;
    let store = fixture.persistence().ok_or("persistent store")?.to_owned();
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()?;
    let pre = owner_images(&store)?;
    let known = known_ids(&pre);
    let cut_owner = family.cut_owner(&pre)?;
    let pre_owner = owner(&pre, &cut_owner)?;
    let connections = family.link_connections_per_apply();

    // The uncut control holds at the same cut on a byte copy. Before commit
    // the writer's owner is untouched; after commit it already holds the final
    // state, so the held batch is the writer's one atomic batch.
    let control = run_control(&fixture, family, cut, &store, &arranged, &client).await?;
    let expected_first = comparable(&control.at_cut, &known);
    let expected_final = comparable(&control.finished, &known);
    ensure(
        link_admissions(&control.finished) == link_admissions(&pre) + connections,
        || format!("{family:?}: the control admitted an unexpected number of connections"),
    )?;
    match cut {
        CrashCut::BeforeCommit => ensure(owner(&control.at_cut, &cut_owner)? == pre_owner, || {
            format!(
                "{family:?}: the control held after its writer's owner changed:\n{}",
                difference(&pre, &control.at_cut)
            )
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

    // Act: the owning workerd dies at the cut.
    kill_owner_at(&fixture, family, cut, &store, &arranged, &client).await?;

    // Assert: the first read, before any workerd opens the directory again.
    let first = owner_images(&store)?;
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
    let host = open_host(&fixture, &store, false).await?;
    let retried = family.apply(&host, &client, &arranged).await?;
    host.close().await;
    let retried_images = owner_images(&store)?;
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
    let host = open_host(&fixture, &store, false).await?;
    let replayed = family.apply(&host, &client, &arranged).await?;
    host.close().await;
    ensure(replayed == retried, || {
        format!("{family:?} {cut:?}: replay answered {replayed}, the retry {retried}")
    })?;
    let replayed_images = owner_images(&store)?;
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
async fn workerd_bot_raise_crash_cuts_keep_the_exact_owner_images_and_one_effect() -> Result<()> {
    crash_cut_family(WriterFamily::BotRaise).await
}

#[tokio::test]
async fn workerd_collaboration_accept_crash_cuts_keep_the_exact_owner_images_and_one_effect()
-> Result<()> {
    crash_cut_family(WriterFamily::CollaborationAccept).await
}

#[tokio::test]
async fn workerd_owner_decision_crash_cuts_keep_the_exact_owner_images_and_one_effect() -> Result<()>
{
    crash_cut_family(WriterFamily::OwnerDecisionRecord).await
}
