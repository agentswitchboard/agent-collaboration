//! SQLITE-COST-01 for the session pin path: every statement a controller pin check
//! issues uses its primary key or a unique index, and the work of one check does
//! not grow with unrelated sessions or profiles (100 versus 5,000 rows).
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
const LOAD_PROFILE: &str =
    "SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE id=?"; // switchboard-account-store profiles.rs

const ENDPOINTS: [&str; 3] = ["codex-local", "claude-local", "cursor-local"];

fn profile_id(index: u32) -> AccountProfileId {
    let [a, b, c, d] = index.to_be_bytes();
    AccountProfileId::new_v7(7, [a, b, c, d, 1, 1, 1, 1, 1, 1])
}

struct Seeded {
    _dir: tempfile::TempDir,
    provider: SqliteConnection,
    accounts: SqliteConnection,
    service: String,
    /// The last session written, on `claude-local`, pinned to the last profile.
    late: (String, String),
    late_profile: String,
}

/// `rows` sessions across three endpoints (every third pinned) and `rows` profiles,
/// written through the owning stores and their production migrations.
async fn seeded(rows: u32) -> Seeded {
    let dir = tempfile::tempdir().unwrap();
    let provider_path = dir.path().join("provider.sqlite");
    let accounts_path = dir.path().join("accounts.sqlite");
    let service = String::from(AccountProfileId::new_v7(5, [4; 10]));
    {
        let mut store = ProviderOperationStore::open(&provider_path).await.unwrap();
        let human = ProviderIdentity::try_human("fixture".into()).unwrap();
        for index in 0..rows {
            let endpoint = ENDPOINTS[usize::try_from(index).unwrap() % ENDPOINTS.len()];
            let endpoint = if index + 1 == rows {
                "claude-local"
            } else {
                endpoint
            };
            let target: ProviderRef = serde_json::from_value(serde_json::json!({
                "endpoint": {"serviceId": service, "endpointId": endpoint},
                "sessionId": format!("session-{index}")
            }))
            .unwrap();
            store
                .record_session(&ProviderSessionRecord {
                    target: target.clone(),
                    antigravity_account_id: None,
                    working_directory: "/fixture".to_owned().try_into().unwrap(),
                    requested_policy: ProviderRequestedPolicy {
                        access: RouterAccess::WriteRestricted,
                    },
                    created_by: human.clone(),
                    approver: human.clone(),
                    updated_at_ms: 10,
                    resume: Default::default(),
                })
                .await
                .unwrap();
            if index % 3 == 0 || index + 1 == rows {
                store
                    .pin_account_profile_if_absent(&target, profile_id(index).as_uuid())
                    .await
                    .unwrap();
            }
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
    Seeded {
        _dir: dir,
        provider: connect(&provider_path).await,
        accounts: connect(&accounts_path).await,
        service,
        late: ("claude-local".to_owned(), format!("session-{}", rows - 1)),
        late_profile: String::from(profile_id(rows - 1)),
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

/// SQLite VM instructions one statement costs.
async fn work(connection: &mut SqliteConnection, sql: &'static str, binds: &[&str]) -> usize {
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
    query.fetch_all(&mut *connection).await.unwrap();
    connection
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    instructions.load(Ordering::Relaxed)
}

/// One controller pin check (`harness_pin`): the pin read resolves the session
/// target and its pin, the harness read resolves the target again, and the pinned
/// profile is loaded. A create adds the conditional write. Late hit and miss.
async fn pin_check_work(seeded: &mut Seeded, hit: bool) -> usize {
    let session = if hit {
        seeded.late.1.clone()
    } else {
        "absent-session".to_owned()
    };
    let endpoint = seeded.late.0.clone();
    let service = seeded.service.clone();
    let profile = seeded.late_profile.clone();
    let provider = &mut seeded.provider;
    work(provider, SESSION_TARGET, &[&session]).await
        + work(provider, READ_PIN, &[&service, &endpoint, &session]).await
        + work(provider, SESSION_TARGET, &[&session]).await
        + work(
            provider,
            PIN_ONCE,
            &[&profile, &service, &endpoint, &session],
        )
        .await
        + work(&mut seeded.accounts, LOAD_PROFILE, &[&profile]).await
}

#[tokio::test]
async fn every_pin_check_statement_uses_an_index_and_costs_the_same_at_any_size() {
    let mut small = seeded(100).await;
    let mut large = seeded(5_000).await;
    let (endpoint, session) = large.late.clone();
    let service = large.service.clone();
    let profile = large.late_profile.clone();
    let plans = [
        (
            "session_target",
            plan(&mut large.provider, SESSION_TARGET, &[&session]).await,
        ),
        (
            "account_profile_pin",
            plan(
                &mut large.provider,
                READ_PIN,
                &[&service, &endpoint, &session],
            )
            .await,
        ),
        (
            "pin_account_profile_if_absent",
            plan(
                &mut large.provider,
                PIN_ONCE,
                &[&profile, &service, &endpoint, &session],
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
                line.starts_with("SEARCH ") && !line.contains("SCAN"),
                "{name} does not use an index: {line}"
            );
        }
    }
    for hit in [true, false] {
        // The first run prepares each statement on its connection; measure the next.
        pin_check_work(&mut small, hit).await;
        pin_check_work(&mut large, hit).await;
        let short = pin_check_work(&mut small, hit).await;
        let long = pin_check_work(&mut large, hit).await;
        eprintln!(
            "pin check {} instructions: 100 rows {short}, 5000 rows {long}",
            if hit { "late hit" } else { "miss" }
        );
        assert!(short > 0);
        assert!(
            long < 2 * short,
            "work grew with unrelated rows: {short} -> {long}"
        );
    }
}
