#![expect(
    clippy::unwrap_used,
    reason = "A failed fixture or store action aborts the generated history at the failing step."
)]

use std::{collections::BTreeMap, path::Path};

use chrono::{DateTime, Utc};
use hegel::{TestCase, generators as gs};
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE,
    pending_session_admission_store::{
        NewPendingSessionAdmission, PendingSessionAdmissionStore, StoredInteractiveHarness,
    },
};

use super::{clock_at, pending};

#[derive(Clone, Copy, Debug)]
enum Action {
    Upsert,
    DeleteApproval,
    DeleteSession,
    Prune,
    Reopen,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Transition {
    Inserted,
    Refreshed,
    Replaced,
    DeletedApproval,
    ApprovalAbsent,
    DeletedSession,
    SessionAbsent,
    Pruned,
    NothingExpired,
    ReopenedWithWork,
    ReopenedEmpty,
}

struct ExpectedAdmission {
    write: NewPendingSessionAdmission,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[test]
fn generated_pending_admission_histories_match_the_queue_model() {
    const CASES: u64 = 64;
    const SEED: u64 = 0x5e71;
    let mut hits = BTreeMap::new();
    let mut histories = 0;
    hegel::Hegel::new(|case| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(check_history(case, &mut hits));
        histories += 1;
    })
    .settings(hegel::Settings::new().test_cases(CASES).seed(Some(SEED)))
    .run();
    assert!(histories >= CASES);
    for transition in [
        Transition::Inserted,
        Transition::Refreshed,
        Transition::Replaced,
        Transition::DeletedApproval,
        Transition::ApprovalAbsent,
        Transition::DeletedSession,
        Transition::SessionAbsent,
        Transition::Pruned,
        Transition::NothingExpired,
        Transition::ReopenedWithWork,
        Transition::ReopenedEmpty,
    ] {
        let reached = hits.get(&transition).copied().unwrap_or(0);
        println!("{transition:?}: {reached} across {histories} histories, seed {SEED:#x}");
        assert!(
            reached > 0,
            "generated histories never reached {transition:?}"
        );
    }
}

async fn check_history(case: TestCase, hits: &mut BTreeMap<Transition, usize>) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let mut expected = Vec::<ExpectedAdmission>::new();
    // A small key pool makes a later operation likely to hit an earlier write.
    let actions = case.draw(
        gs::vecs(gs::sampled_from(vec![
            Action::Upsert,
            Action::Upsert,
            Action::Upsert,
            Action::DeleteApproval,
            Action::DeleteSession,
            Action::Prune,
            Action::Reopen,
        ]))
        .min_size(12)
        .max_size(40),
    );
    for (step, action) in actions.into_iter().enumerate() {
        let second = i64::try_from(step).unwrap();
        let now = clock_at(second);
        let approval = case.draw(gs::integers::<u8>().min_value(1).max_value(3));
        let session = case.draw(gs::integers::<u8>().min_value(1).max_value(2));
        let ttl = case.draw(gs::integers::<i64>().min_value(0).max_value(3));
        let mut write = pending(approval, session, clock_at(second + ttl));
        if case.draw(gs::booleans()) {
            write.endpoint_id = "claude-local".to_owned();
            write.harness = StoredInteractiveHarness::Claude;
        }
        if case.draw(gs::booleans()) {
            write.endpoint_service_id = "019f0000-0000-7000-8000-000000000206".to_owned();
        }

        let transition = match action {
            Action::Upsert => {
                let same_approval = expected
                    .iter()
                    .find(|entry| entry.write.approval_id == write.approval_id);
                let created_at = same_approval.map_or(now, |entry| entry.created_at);
                let transition = if same_approval.is_some() {
                    Transition::Refreshed
                } else if expected
                    .iter()
                    .any(|entry| same_session(&entry.write, &write))
                {
                    Transition::Replaced
                } else {
                    Transition::Inserted
                };
                store.upsert(&write, now).await.unwrap();
                expected.retain(|entry| {
                    entry.write.approval_id != write.approval_id
                        && !same_session(&entry.write, &write)
                });
                expected.push(ExpectedAdmission {
                    write,
                    created_at,
                    updated_at: now,
                });
                expected.sort_by_key(|entry| entry.created_at);
                transition
            }
            Action::DeleteApproval => {
                let before = expected.len();
                expected.retain(|entry| entry.write.approval_id != write.approval_id);
                let deleted = store
                    .delete_by_approval_id(&write.approval_id)
                    .await
                    .unwrap();
                assert_eq!(deleted, expected.len() < before);
                if deleted {
                    Transition::DeletedApproval
                } else {
                    Transition::ApprovalAbsent
                }
            }
            Action::DeleteSession => {
                let before = expected.len();
                expected.retain(|entry| !same_session(&entry.write, &write));
                let deleted = store
                    .delete_by_session(
                        &write.agent_session_id,
                        &write.endpoint_service_id,
                        &write.endpoint_id,
                    )
                    .await
                    .unwrap();
                assert_eq!(deleted, expected.len() < before);
                if deleted {
                    Transition::DeletedSession
                } else {
                    Transition::SessionAbsent
                }
            }
            Action::Prune => {
                let before = expected.len();
                expected.retain(|entry| entry.write.expires_at > now);
                let pruned = store.prune_expired(now).await.unwrap();
                assert_eq!(usize::try_from(pruned).unwrap(), before - expected.len());
                if pruned != 0 {
                    Transition::Pruned
                } else {
                    Transition::NothingExpired
                }
            }
            Action::Reopen => {
                store = reopen(store, &path).await;
                if expected.is_empty() {
                    Transition::ReopenedEmpty
                } else {
                    Transition::ReopenedWithWork
                }
            }
        };

        let actual = store.list().await.unwrap();
        assert_eq!(actual.len(), expected.len());
        for (row, entry) in actual.iter().zip(&expected) {
            assert_eq!(row.approval_id, entry.write.approval_id);
            assert_eq!(row.agent_session_id, entry.write.agent_session_id);
            assert_eq!(row.endpoint_service_id, entry.write.endpoint_service_id);
            assert_eq!(row.endpoint_id, entry.write.endpoint_id);
            assert_eq!(row.harness, entry.write.harness);
            assert_eq!(row.expires_at, entry.write.expires_at);
            assert_eq!(row.created_at, entry.created_at);
            assert_eq!(row.updated_at, entry.updated_at);
        }
        *hits.entry(transition).or_default() += 1;
    }
}

fn same_session(first: &NewPendingSessionAdmission, second: &NewPendingSessionAdmission) -> bool {
    first.agent_session_id == second.agent_session_id
        && first.endpoint_service_id == second.endpoint_service_id
        && first.endpoint_id == second.endpoint_id
}

async fn reopen(store: PendingSessionAdmissionStore, path: &Path) -> PendingSessionAdmissionStore {
    store.close().await.unwrap();
    PendingSessionAdmissionStore::open(path).await.unwrap()
}
