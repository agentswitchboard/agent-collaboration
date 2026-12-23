//! SQLITE-COST-01 for the session pin path: every statement the controller's pin
//! calls issue is an indexed point lookup, and the whole work of each call branch
//! does not grow with unrelated sessions or profiles (100 versus 5,000 rows).
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::atomic::{AtomicUsize, Ordering};
use switchboard_account_contracts::{
    AccountProfile, AccountProfileStorePort, CredentialClass, ProfileAdminStatus, ProfileHomeKind,
};
use switchboard_account_store::AccountStore;
use switchboard_session_store::ProviderSessionRecord;

/// The statements, verbatim, from their owners.
const SESSION_TARGET: &str = "SELECT target_service_id,target_endpoint_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE target_session_id=?
             LIMIT 2"; // switchboard-session-store provider_session_registration_store.rs
const READ_PIN: &str = "SELECT account_profile_id FROM provider_session_records
                 WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?"; // account_profile_pin.rs
const PIN_ONCE: &str = "UPDATE provider_session_records SET account_profile_id=?
                     WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
                       AND account_profile_id IS NULL"; // account_profile_pin.rs
const CENTRAL_TARGET: &str = "SELECT target_service_id,target_endpoint_id,target_session_id,
                    registration_phase,registration_attachment_json,registration_launch_json,
                    central_session_id,central_settlement_json
             FROM provider_session_records
             WHERE central_session_id = ? AND registration_phase = 'registered'"; // delegate_parent.rs session_target_by_central_id
const LOAD_PROFILE: &str =
    "SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE id=?"; // switchboard-account-store profiles.rs

const ENDPOINTS: [&str; 3] = ["codex-local", "claude-local", "cursor-local"];
/// Unpinned late sessions, one per measured run of the new-pin branch.
const FRESH_SESSIONS: usize = 4;

fn profile_id(index: u32) -> AccountProfileId {
    let [a, b, c, d] = index.to_be_bytes();
    AccountProfileId::new_v7(7, [a, b, c, d, 1, 1, 1, 1, 1, 1])
}

/// A registered session's Central id: every fifth session has one.
fn central_id(index: u32) -> String {
    let [a, b, c, d] = index.to_be_bytes();
    String::from(AccountProfileId::new_v7(9, [a, b, c, d, 2, 2, 2, 2, 2, 2]))
}

struct Seeded {
    _dir: tempfile::TempDir,
    provider: SqliteConnection,
    accounts: SqliteConnection,
    service: String,
    /// The last pinned session written, on `claude-local`, with its Central id.
    late: String,
    late_central: String,
    late_profile: String,
    /// Unpinned `claude-local` sessions written after every other row.
    fresh: Vec<String>,
}

fn record(target: ProviderRef) -> ProviderSessionRecord {
    let human = ProviderIdentity::try_human("fixture".into()).unwrap();
    ProviderSessionRecord {
        target,
        antigravity_account_id: None,
        working_directory: "/fixture".to_owned().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: human.clone(),
        approver: human,
        updated_at_ms: 10,
        resume: Default::default(),
    }
}

fn provider_ref(service: &str, endpoint: &str, session: &str) -> ProviderRef {
    serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": service, "endpointId": endpoint},
        "sessionId": session
    }))
    .unwrap()
}

/// `rows` sessions across three endpoints (every third pinned, every fifth
/// registered with a Central id) and `rows` profiles, written through the owning
/// stores and their production migrations, then the unpinned fresh sessions.
async fn seeded(rows: u32) -> Seeded {
    let dir = tempfile::tempdir().unwrap();
    let provider_path = dir.path().join("provider.sqlite");
    let accounts_path = dir.path().join("accounts.sqlite");
    let service = String::from(AccountProfileId::new_v7(5, [4; 10]));
    let fresh: Vec<String> = (0..FRESH_SESSIONS).map(|n| format!("fresh-{n}")).collect();
    {
        let mut store = ProviderOperationStore::open(&provider_path).await.unwrap();
        for index in 0..rows {
            let last = index + 1 == rows;
            let endpoint = if last {
                "claude-local"
            } else {
                ENDPOINTS[usize::try_from(index).unwrap() % ENDPOINTS.len()]
            };
            let target = provider_ref(&service, endpoint, &format!("session-{index}"));
            store.record_session(&record(target.clone())).await.unwrap();
            if index % 3 == 0 || last {
                store
                    .pin_account_profile_if_absent(&target, profile_id(index).as_uuid())
                    .await
                    .unwrap();
            }
        }
        for session in &fresh {
            store
                .record_session(&record(provider_ref(&service, "claude-local", session)))
                .await
                .unwrap();
        }
    }
    {
        let store = AccountStore::open(&accounts_path).await.unwrap();
        for index in 0..rows {
            store
                .save_profile(&AccountProfile {
                    profile_id: profile_id(index),
                    label: format!("profile-{index}").try_into().unwrap(),
                    harness: AccountHarnessKind::Claude,
                    credential: CredentialClass::Personal {
                        owner_person_id: String::from(AccountProfileId::new_v7(8, [1; 10]))
                            .parse()
                            .unwrap(),
                    },
                    admin_status: ProfileAdminStatus::Enabled,
                    home: ProfileHomeKind::ManagedIsolated,
                    weekly_quota_floor_bps: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    principal_slot_id: None,
                })
                .await
                .unwrap();
        }
        store.close().await.unwrap();
    }
    let connect = |path: &std::path::Path| {
        let url = format!("sqlite://{}", path.display());
        async move { SqliteConnection::connect(&url).await.unwrap() }
    };
    let mut provider = connect(&provider_path).await;
    // Registration state is written by Central registration; seed it directly.
    for index in (0..rows).filter(|index| index % 5 == 0 || index + 1 == rows) {
        sqlx::query(
            "UPDATE provider_session_records SET central_session_id=?, registration_phase='registered'
             WHERE target_session_id=?",
        )
        .bind(central_id(index))
        .bind(format!("session-{index}"))
        .execute(&mut provider)
        .await
        .unwrap();
    }
    Seeded {
        _dir: dir,
        provider,
        accounts: connect(&accounts_path).await,
        service,
        late: format!("session-{}", rows - 1),
        late_central: central_id(rows - 1),
        late_profile: String::from(profile_id(rows - 1)),
        fresh,
    }
}

async fn plan(connection: &mut SqliteConnection, sql: &'static str, binds: &[&str]) -> Vec<String> {
    let explain = format!("EXPLAIN QUERY PLAN {sql}");
    // The explained statement is one of the fixed constants above.
    let mut query = sqlx::query(sqlx::AssertSqlSafe(explain));
    for bind in binds {
        query = query.bind(*bind);
    }
    query
        .fetch_all(connection)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect()
}

/// SQLite VM instructions one statement costs, and the rows it returned or changed.
async fn work(
    connection: &mut SqliteConnection,
    sql: &'static str,
    binds: &[&str],
) -> (usize, u64) {
    let instructions = Arc::new(AtomicUsize::new(0));
    let counter = instructions.clone();
    connection
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = query.bind(*bind);
    }
    let rows = if sql.trim_start().starts_with("UPDATE") {
        query
            .execute(&mut *connection)
            .await
            .unwrap()
            .rows_affected()
    } else {
        u64::try_from(query.fetch_all(&mut *connection).await.unwrap().len()).unwrap()
    };
    connection
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    (instructions.load(Ordering::Relaxed), rows)
}

/// The five ways the controller's pin calls reach the stores.
#[derive(Clone, Copy, Debug)]
enum Branch {
    /// `harness_pin` on a pinned session: harness, pin, harness, profile.
    PinnedHit,
    /// A new pin: harness, pin read (none), harness, conditional write of one row,
    /// winner read, profile.
    NewPinWrite,
    /// A competing writer won: the same calls, the write changes no row, and the
    /// winner's profile is loaded.
    CompetingWinner,
    /// An unknown session: the target lookup misses and the call stops there.
    AbsentSession,
    /// A session named by its Central id: every target lookup misses by session id
    /// and resolves by Central id, then the pin and profile reads.
    CentralFallback,
}

/// Sum every statement one branch issues, in production order. `run` picks which
/// unpinned session a new-pin write uses, so each run writes a fresh row.
async fn branch_work(seeded: &mut Seeded, branch: Branch, run: usize) -> usize {
    let service = seeded.service.clone();
    let profile = seeded.late_profile.clone();
    let endpoint = "claude-local";
    let (provider, accounts) = (&mut seeded.provider, &mut seeded.accounts);
    let mut total = 0;
    let mut add = |(instructions, _): (usize, u64)| total += instructions;
    match branch {
        Branch::PinnedHit => {
            let session = seeded.late.clone();
            add(work(provider, SESSION_TARGET, &[&session]).await);
            add(work(provider, SESSION_TARGET, &[&session]).await);
            add(work(provider, READ_PIN, &[&service, endpoint, &session]).await);
            add(work(provider, SESSION_TARGET, &[&session]).await);
            add(work(accounts, LOAD_PROFILE, &[&profile]).await);
        }
        Branch::NewPinWrite | Branch::CompetingWinner => {
            let session = match branch {
                Branch::NewPinWrite => seeded.fresh[run].clone(),
                Branch::PinnedHit
                | Branch::CompetingWinner
                | Branch::AbsentSession
                | Branch::CentralFallback => seeded.late.clone(),
            };
            add(work(provider, SESSION_TARGET, &[&session]).await);
            add(work(provider, SESSION_TARGET, &[&session]).await);
            add(work(provider, READ_PIN, &[&service, endpoint, &session]).await);
            add(work(provider, SESSION_TARGET, &[&session]).await);
            let (instructions, changed) = work(
                provider,
                PIN_ONCE,
                &[&profile, &service, endpoint, &session],
            )
            .await;
            let expected = u64::from(matches!(branch, Branch::NewPinWrite));
            assert_eq!(changed, expected, "{branch:?} changed {changed} rows");
            add((instructions, changed));
            add(work(provider, READ_PIN, &[&service, endpoint, &session]).await);
            add(work(accounts, LOAD_PROFILE, &[&profile]).await);
        }
        Branch::AbsentSession => {
            let (instructions, found) = work(provider, SESSION_TARGET, &["absent-session"]).await;
            assert_eq!(found, 0);
            add((instructions, found));
        }
        Branch::CentralFallback => {
            let central = seeded.late_central.clone();
            let session = seeded.late.clone();
            for _ in 0..3 {
                let (instructions, found) = work(provider, SESSION_TARGET, &[&central]).await;
                assert_eq!(found, 0);
                add((instructions, found));
                let (instructions, found) = work(provider, CENTRAL_TARGET, &[&central]).await;
                assert_eq!(found, 1);
                add((instructions, found));
            }
            add(work(provider, READ_PIN, &[&service, endpoint, &session]).await);
            add(work(accounts, LOAD_PROFILE, &[&profile]).await);
        }
    }
    total
}

#[tokio::test]
async fn every_pin_call_branch_uses_indexes_and_costs_the_same_at_any_size() {
    let mut small = seeded(100).await;
    let mut large = seeded(5_000).await;
    let session = large.late.clone();
    let central = large.late_central.clone();
    let service = large.service.clone();
    let profile = large.late_profile.clone();
    let endpoint = "claude-local";
    let plans = [
        (
            "session_target",
            plan(&mut large.provider, SESSION_TARGET, &[&session]).await,
        ),
        (
            "session_target_by_central_id",
            plan(&mut large.provider, CENTRAL_TARGET, &[&central]).await,
        ),
        (
            "account_profile_pin",
            plan(
                &mut large.provider,
                READ_PIN,
                &[&service, endpoint, &session],
            )
            .await,
        ),
        (
            "pin_account_profile_if_absent",
            plan(
                &mut large.provider,
                PIN_ONCE,
                &[&profile, &service, endpoint, &session],
            )
            .await,
        ),
        (
            "load_profile",
            plan(&mut large.accounts, LOAD_PROFILE, &[&profile]).await,
        ),
    ];
    for (name, lines) in &plans {
        eprintln!("plan {name}: {lines:?}");
        assert!(!lines.is_empty(), "{name}");
        for line in lines {
            assert!(
                line.starts_with("SEARCH ")
                    && !line.contains("SCAN")
                    && !line.contains("TEMP B-TREE"),
                "{name} is not an indexed point lookup: {line}"
            );
        }
    }
    for branch in [
        Branch::PinnedHit,
        Branch::NewPinWrite,
        Branch::CompetingWinner,
        Branch::AbsentSession,
        Branch::CentralFallback,
    ] {
        // The first run prepares each statement on its connection; measure the next.
        branch_work(&mut small, branch, 0).await;
        branch_work(&mut large, branch, 0).await;
        let short = branch_work(&mut small, branch, 1).await;
        let long = branch_work(&mut large, branch, 1).await;
        eprintln!("branch {branch:?} instructions: 100 rows {short}, 5000 rows {long}");
        assert!(short > 0);
        assert!(
            long < 2 * short,
            "{branch:?} work grew with unrelated rows: {short} -> {long}"
        );
    }
}
