//! V3 physical crash cuts on the native SQLite approval store.
//!
//! For each write family, a re-executed child process owns the store file and
//! applies the command through the real applying service. It holds either with
//! every write applied inside the open `BEGIN IMMEDIATE`, or after `COMMIT`
//! with the reply withheld, until this process kills it with OS `SIGKILL`.
//!
//! The first read after the kill is a separate `sqlite3 .dump` under
//! `PRAGMA query_only = ON`: the first logical SQLite snapshot of the whole
//! store, taken before any product reopen, recovery or retry (not a guarantee
//! that the crash's file and WAL bytes stay untouched). It must equal the pre-image
//! for the cut before commit, and the image of an uncut control copy for the
//! cut after commit. A retry must then reach exactly the control image, and a
//! further replay must write nothing.
use std::{os::unix::process::ExitStatusExt as _, process::Stdio};

use approval_request_protocol::{RaiseReply, StopReply};
use central_engine_model::LAST_ALARM_GRID_UNIX_MILLIS;
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderCommand, ApprovalHolderScope,
    ApprovalSession,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use super::{
    approval_store_cases::{decide_input, first_holder, fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, key, person, provider, provider_stop, session, time},
    native_approval_store::{
        ApprovalTransactionEvidence, CrashCut, CrashCutAttachment, FixtureCommittedApply,
        NativeApprovalStoreFixture,
    },
};

const WORKSPACE_ENV: &str = "APPROVAL_CRASH_CUT_WORKSPACE";
const CLOCK_ENV: &str = "APPROVAL_CRASH_CUT_CLOCK_MILLIS";
const NEXT_ID_ENV: &str = "APPROVAL_CRASH_CUT_NEXT_ID";
const CUT_ENV: &str = "APPROVAL_CRASH_CUT";

/// The V3 write families, each applied through the real applying service.
#[derive(Clone, Copy, Debug)]
enum CrashFamily {
    GrantLease,
    LeaseDecision,
    RevokeLease,
    Raise,
    Decide,
    Deadline,
    StopMarker,
    Erasure,
    Retirement,
}

struct Applied {
    reply: Result<String, ApprovalApplyFailure>,
    writes: usize,
}

fn applied<Reply: std::fmt::Debug>(
    (outcome, evidence): (
        Result<FixtureCommittedApply<Reply>, ApprovalApplyFailure>,
        ApprovalTransactionEvidence,
    ),
) -> Applied {
    Applied {
        reply: outcome.map(|committed| format!("{committed:?}")),
        writes: evidence.sql_writes.len(),
    }
}

fn owner() -> (ApprovalHolderScope, ApprovalSession) {
    let holder = first_holder();
    let requester = session(&holder.run.enrollment, 0xa104);
    (holder, requester)
}

impl CrashFamily {
    /// Commits the state the family's command applies to.
    async fn seed(self) -> NativeApprovalStoreFixture {
        let (fixture, holder, requester) = fixture_with_owner().await;
        let waiting = provider(&key(&holder.run, 1), &requester, "Crash cut");
        match self {
            Self::GrantLease | Self::LeaseDecision | Self::RevokeLease => {
                super::approval_atomicity_person::person_attachment(&fixture, &holder).await;
                super::approval_lease_upgrade::allow_run(&fixture).await;
                if !matches!(self, Self::GrantLease) {
                    Self::GrantLease.apply_lease(&fixture).await.reply.unwrap();
                }
                if matches!(self, Self::LeaseDecision) {
                    let lease_id = only_lease(&fixture).await;
                    let run = super::approval_lease_upgrade::LiveRun(holder.clone());
                    let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
                    let (applied, _) = fixture
                        .apply_on_loan(None, async |loan, commit, ids| {
                            let mut store = fleet_approvals::ApprovalApplyingStore::new(
                                &commit,
                                loan,
                                &super::native_approval_store::StoredSessionFacts,
                                &fixture.clock,
                                ids,
                            )
                            .with_lease_capabilities(&run);
                            store.acknowledge_lease(&admission, lease_id).await
                        })
                        .await;
                    let (proof, pending) = applied.unwrap();
                    assert_eq!(
                        pending.take_fixture_reply(&proof).unwrap(),
                        approval_request_protocol::ActivateApprovalLeaseAckReply::Armed {}
                    );
                }
            }
            Self::Raise | Self::StopMarker => {}
            Self::Decide | Self::Deadline => {
                let (raised, _) = raise_and_commit(&fixture, &holder, &waiting).await;
                assert!(matches!(raised, RaiseReply::Receipt { .. }));
            }
            Self::Erasure => {
                let (raised, _) = raise_and_commit(&fixture, &holder, &waiting).await;
                assert!(matches!(raised, RaiseReply::Receipt { .. }));
                let (stopped, _) = fixture
                    .apply(None, async |store| {
                        store
                            .stop_from_holder(
                                &ApprovalHolderAdmission::for_fixture_scope(&holder),
                                provider_stop(&waiting),
                            )
                            .await
                    })
                    .await;
                assert!(matches!(stopped.unwrap().reply, StopReply::Stands { .. }));
            }
            Self::Retirement => {
                for ordinal in 1..=3 {
                    let raise = provider(&key(&holder.run, ordinal), &requester, "Outstanding");
                    let (raised, _) = raise_and_commit(&fixture, &holder, &raise).await;
                    assert!(matches!(raised, RaiseReply::Receipt { .. }));
                }
            }
        }
        fixture
    }

    /// Applies the family's one command; a retry or replay applies it again.
    async fn apply(self, fixture: &NativeApprovalStoreFixture) -> Applied {
        let (holder, requester) = owner();
        let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
        let waiting = provider(&key(&holder.run, 1), &requester, "Crash cut");
        match self {
            Self::GrantLease | Self::LeaseDecision | Self::RevokeLease => {
                self.apply_lease(fixture).await
            }
            Self::Raise => applied(
                fixture
                    .apply(None, async |store| {
                        store
                            .apply_holder_command(
                                &admission,
                                ApprovalHolderCommand::Raise(Box::new(waiting.clone())),
                            )
                            .await
                    })
                    .await,
            ),
            Self::Decide => applied(
                fixture
                    .apply(None, async |store| {
                        store
                            .fixture_decide_approval(
                                &holder.organization_id,
                                person(11),
                                decide_input(waiting.request_id(), 101, 1),
                            )
                            .await
                    })
                    .await,
            ),
            Self::Deadline => {
                let Some(due) = fixture.due_rows(time(HOUR), 1).await.into_iter().next() else {
                    return nothing_due();
                };
                fixture.clock.set_millis(HOUR);
                applied(
                    fixture
                        .apply(None, async |store| {
                            store.apply_approval_deadline(&due.key, time(HOUR)).await
                        })
                        .await,
                )
            }
            Self::StopMarker => {
                let unseen = provider(&key(&holder.run, 2), &requester, "Never raised");
                applied(
                    fixture
                        .apply(None, async |store| {
                            store
                                .apply_holder_command(
                                    &admission,
                                    ApprovalHolderCommand::Stop(provider_stop(&unseen)),
                                )
                                .await
                        })
                        .await,
                )
            }
            Self::Erasure => {
                let Some(due) = fixture
                    .due_rows(time(LAST_ALARM_GRID_UNIX_MILLIS), 2)
                    .await
                    .into_iter()
                    .next()
                else {
                    return nothing_due();
                };
                fixture.clock.set_millis(due.effective_due_ms);
                applied(
                    fixture
                        .apply(None, async |store| {
                            store
                                .apply_approval_due_work(&due.key, time(due.occurrence_ms))
                                .await
                        })
                        .await,
                )
            }
            Self::Retirement => applied(
                fixture
                    .apply(None, async |store| {
                        store.retire_approval_run(&admission).await
                    })
                    .await,
            ),
        }
    }
}

async fn only_lease(fixture: &NativeApprovalStoreFixture) -> workspace_ids::ApprovalGrantLeaseId {
    let ids = fixture
        .inspect_rows("SELECT approval_grant_lease_id FROM approval_grant_leases")
        .await;
    let [id] = ids.as_slice() else {
        panic!("expected one grant")
    };
    id.parse().unwrap()
}

impl CrashFamily {
    async fn apply_lease(self, fixture: &NativeApprovalStoreFixture) -> Applied {
        use super::native_approval_store::{FIXTURE_WORKSPACE, StoredSessionFacts};
        use approval_request_protocol::{
            ApprovalLeaseDurationPreset, ApprovalLeaseTarget, GrantApprovalLeaseRequest,
            RevokeApprovalLeaseRequest,
        };
        use fleet_signin::approval_person_commands::{
            ApprovalLeaseCommand, ApprovalLeaseOperation, ApprovalPersonOperation,
        };
        let (holder, requester) = owner();
        let run = super::approval_lease_upgrade::LiveRun(holder.clone());
        if matches!(self, Self::LeaseDecision) {
            let request = provider(&key(&holder.run, 7), &requester, "Lease crash cut");
            let admission = ApprovalHolderAdmission::for_fixture_scope(&holder);
            let (result, evidence) = fixture
                .apply_on_loan(None, async |loan, commit, ids| {
                    let mut store = fleet_approvals::ApprovalApplyingStore::new(
                        &commit,
                        loan,
                        &StoredSessionFacts,
                        &fixture.clock,
                        ids,
                    )
                    .with_lease_capabilities(&run);
                    let reply = store
                        .raise_from_holder(&admission, Box::new(request))
                        .await?;
                    Ok((reply, store.finish_effects()))
                })
                .await;
            let writes = evidence.sql_writes.len();
            return Applied {
                writes,
                reply: result.map(|(proof, (reply, effects))| {
                    let offers = effects.release(&proof).unwrap();
                    assert_eq!(offers.endings.len(), usize::from(writes > 0));
                    format!("{:?}", reply.take_fixture_reply(&proof).unwrap())
                }),
            };
        }
        let web = super::approval_atomicity_person::socket_attachment(
            fixture,
            &holder,
            "web",
            &["approval:decide"],
        );
        let operation = if matches!(self, Self::GrantLease) {
            ApprovalLeaseOperation::Grant(GrantApprovalLeaseRequest {
                target: ApprovalLeaseTarget::WorkspaceRoot {
                    workspace_id: FIXTURE_WORKSPACE.parse().unwrap(),
                },
                duration_preset: ApprovalLeaseDurationPreset::OneHour,
                operation_id: super::fixtures::operation_id(611),
            })
        } else {
            ApprovalLeaseOperation::Revoke(RevokeApprovalLeaseRequest {
                approval_grant_lease_id: only_lease(fixture).await,
                operation_id: super::fixtures::operation_id(612),
            })
        };
        let command = ApprovalPersonOperation::Lease(ApprovalLeaseCommand {
            organization: holder.organization_id,
            operation,
        });
        let (result, evidence) = fixture
            .apply_on_loan(None, async |loan, commit, ids| {
                let admitted = fleet_signin::admit_person_link_approval(&web, command, loan)
                    .await?
                    .unwrap();
                let applied = fleet_approvals::apply_person_with_capabilities(
                    admitted,
                    &commit,
                    ids,
                    Some(&run),
                )
                .await?
                .unwrap();
                Ok(applied.reply)
            })
            .await;
        Applied {
            writes: evidence.sql_writes.len(),
            reply: result.map(|(proof, reply)| {
                let fleet_approvals::PersonApprovalStoreReply::Lease(pending) = reply else {
                    panic!("wrong lease receipt")
                };
                format!("{:?}", pending.take_fixture_reply(&proof).unwrap())
            }),
        }
    }
}

fn nothing_due() -> Applied {
    Applied {
        reply: Ok("nothing due".to_owned()),
        writes: 0,
    }
}

/// The child half: attach to the parent's store, arm the cut and apply.
async fn run_child_until_killed(
    family: CrashFamily,
    cut: CrashCut,
    attachment: CrashCutAttachment,
) {
    let fixture = NativeApprovalStoreFixture::attach(&attachment);
    fixture.arm_crash_cut(cut);
    let applied = family.apply(&fixture).await;
    panic!(
        "{family:?} returned instead of holding at {cut:?}: {:?} with {} writes",
        applied.reply, applied.writes
    );
}

/// A child is started with the workspace variable; the rest must then be present.
fn child_request() -> Option<(CrashCut, CrashCutAttachment)> {
    std::env::var_os(WORKSPACE_ENV).map(|workspace| child_attachment(workspace.into()))
}

fn child_attachment(workspace: std::path::PathBuf) -> (CrashCut, CrashCutAttachment) {
    let cut = CrashCut::from_name(&std::env::var(CUT_ENV).unwrap()).unwrap();
    let attachment = CrashCutAttachment {
        workspace,
        clock_millis: std::env::var(CLOCK_ENV).unwrap().parse().unwrap(),
        next_id: std::env::var(NEXT_ID_ENV).unwrap().parse().unwrap(),
    };
    (cut, attachment)
}

/// Starts the owning child, waits for it to hold at `cut`, and kills it.
async fn kill_owner_at(test_fn: &str, cut: CrashCut, attachment: &CrashCutAttachment) {
    let (_, module) = module_path!()
        .split_once("::")
        .expect("integration test module path");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{test_fn}"), "--nocapture"])
        .env(WORKSPACE_ENV, &attachment.workspace)
        .env(CLOCK_ENV, attachment.clock_millis.to_string())
        .env(NEXT_ID_ENV, attachment.next_id.to_string())
        .env(CUT_ENV, cut.name())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let marker = cut.marker();
    loop {
        match lines.next_line().await.unwrap() {
            Some(line) if line == marker => break,
            Some(_) => {}
            None => {
                panic!("the child exited before holding at {cut:?}; its selector may match nothing")
            }
        }
    }
    child.start_kill().unwrap();
    let status = child.wait().await.unwrap();
    assert_eq!(
        status.signal(),
        Some(SIGKILL),
        "the owning child must end by SIGKILL, got {status:?}"
    );
}

const DUE_ENTRY_ROW: &str = "INSERT INTO engine_due_entries VALUES('";

/// An image comparable with one from a different copy of the store. The due
/// table's key is minted by the engine from its time and random bits, not from
/// the fixture's identity source, so each copy mints its own. That one column
/// is checked as a UUIDv7 and masked; every other column and the row count
/// stay exact.
fn comparable_across_copies(image: &str) -> String {
    image
        .lines()
        .map(|line| match line.strip_prefix(DUE_ENTRY_ROW) {
            Some(rest) => {
                let (key, remainder) = rest.split_at(36);
                let parsed = uuid::Uuid::parse_str(key).expect("due entry key must be a UUID");
                assert_eq!(parsed.get_version_num(), 7, "due entry key must be UUIDv7");
                format!("{DUE_ENTRY_ROW}<minted due entry key>{remainder}\n")
            }
            None => format!("{line}\n"),
        })
        .collect()
}

/// The dump lines present in only one image, for a failure message.
fn image_difference(expected: &str, observed: &str) -> String {
    let expected_lines: std::collections::BTreeSet<_> = expected.lines().collect();
    let observed_lines: std::collections::BTreeSet<_> = observed.lines().collect();
    let missing = expected_lines
        .difference(&observed_lines)
        .map(|line| format!("- {line}"));
    let extra = observed_lines
        .difference(&expected_lines)
        .map(|line| format!("+ {line}"));
    let changed: Vec<_> = missing.chain(extra).collect();
    if changed.is_empty() {
        "same lines in a different order".to_owned()
    } else {
        changed.join("\n")
    }
}

/// POSIX `SIGKILL`; `start_kill` sends it on Unix.
const SIGKILL: i32 = 9;

async fn crash_cut_family(family: CrashFamily, test_fn: &str) {
    if let Some((cut, attachment)) = child_request() {
        run_child_until_killed(family, cut, attachment).await;
        return;
    }
    for cut in CrashCut::ALL {
        // Arrange: the committed pre-image and an uncut control's post-image.
        let fixture = family.seed().await;
        let pre_image = fixture.whole_store_image();
        let control = fixture.fork_control();
        let controlled = family.apply(&control).await;
        controlled.reply.as_ref().unwrap();
        assert!(controlled.writes > 0, "{family:?} must write");
        let post_image = comparable_across_copies(&control.whole_store_image());
        assert_ne!(
            comparable_across_copies(&pre_image),
            post_image,
            "{family:?} must change the store"
        );

        // Act: the owning process dies at the cut.
        kill_owner_at(test_fn, cut, &fixture.crash_cut_attachment()).await;

        // Assert: the first read, before any retry or recovery. Before commit it
        // is the same copy's pre-image, byte for byte.
        let first_read = fixture.whole_store_image();
        let (expected_first, observed_first) = match cut {
            CrashCut::BeforeCommit => (pre_image.clone(), first_read.clone()),
            CrashCut::AfterCommit => (post_image.clone(), comparable_across_copies(&first_read)),
        };
        assert!(
            observed_first == expected_first,
            "{family:?} {cut:?}: first read after SIGKILL differs from the expected image:\n{}",
            image_difference(&expected_first, &observed_first)
        );

        // A retry reaches exactly the control image; a replay writes nothing.
        let retried = family.apply(&fixture).await;
        let retried_image = fixture.whole_store_image();
        match cut {
            CrashCut::BeforeCommit => {
                assert_eq!(retried.writes, controlled.writes);
                assert_eq!(
                    retried.reply.as_ref().unwrap(),
                    controlled.reply.as_ref().unwrap()
                );
            }
            CrashCut::AfterCommit => {
                retried.reply.as_ref().unwrap();
                assert_eq!(retried.writes, 0, "{family:?} retry wrote again");
                assert!(
                    retried_image == first_read,
                    "{family:?} retry changed the store"
                );
            }
        }
        let comparable_retry = comparable_across_copies(&retried_image);
        assert!(
            comparable_retry == post_image,
            "{family:?} {cut:?}: retry did not reach the control image:\n{}",
            image_difference(&post_image, &comparable_retry)
        );
        let replayed = family.apply(&fixture).await;
        replayed.reply.as_ref().unwrap();
        assert_eq!(replayed.writes, 0, "{family:?} {cut:?}: replay wrote");
        assert!(fixture.whole_store_image() == retried_image);
        println!(
            "{family:?} {cut:?}: first read matched, retry {} writes, replay 0 writes",
            retried.writes
        );
    }
}

#[tokio::test]
async fn raise_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::Raise,
        "raise_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}

#[tokio::test]
async fn decide_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::Decide,
        "decide_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}

#[tokio::test]
async fn deadline_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::Deadline,
        "deadline_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}

#[tokio::test]
async fn stop_marker_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::StopMarker,
        "stop_marker_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}

#[tokio::test]
async fn erasure_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::Erasure,
        "erasure_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}

#[tokio::test]
async fn retirement_crash_cuts_keep_the_exact_image_and_one_effect() {
    crash_cut_family(
        CrashFamily::Retirement,
        "retirement_crash_cuts_keep_the_exact_image_and_one_effect",
    )
    .await;
}
#[tokio::test]
async fn approval_lease_grant_crash_cuts_preserve_replay() {
    crash_cut_family(
        CrashFamily::GrantLease,
        "approval_lease_grant_crash_cuts_preserve_replay",
    )
    .await;
}

#[tokio::test]
async fn approval_lease_decision_crash_cuts_preserve_replay() {
    crash_cut_family(
        CrashFamily::LeaseDecision,
        "approval_lease_decision_crash_cuts_preserve_replay",
    )
    .await;
}

#[tokio::test]
async fn approval_lease_revoke_crash_cuts_preserve_replay() {
    crash_cut_family(
        CrashFamily::RevokeLease,
        "approval_lease_revoke_crash_cuts_preserve_replay",
    )
    .await;
}
