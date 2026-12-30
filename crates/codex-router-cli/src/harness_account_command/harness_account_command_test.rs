#![deny(clippy::wildcard_enum_match_arm)]
use crate::cli_argument_parsing::CliCommand;
use std::ffi::OsString;
#[test]
fn legacy_and_harness_accounts_parse_separately() {
    let parse = |args: &str| CliCommand::parse(args.split_whitespace().map(OsString::from));
    assert!(matches!(
        parse("codex-router account list"),
        Ok(CliCommand::Account(_))
    ));
    assert!(matches!(
        parse("codex-router harness-account codex list"),
        Ok(CliCommand::HarnessAccount(_))
    ));
    assert!(parse("codex-router harness-account codex add --label test").is_err());
    assert!(
        parse("codex-router harness-account codex add --label test --organization-id org").is_err()
    );
    let id = String::from(AccountProfileId::new_v7(1, [5; 10]));
    let base =
        format!("codex-router harness-account codex add --label test --owner-person-id {id}");
    for opt in ["", " --auth-method oauth", " --auth-method api-key"] {
        assert!(parse(&format!("{base}{opt}")).is_ok());
    }
    for opt in [
        "--auth-method setup-token",
        "--auth-method apiKey",
        "--workspace-id invalid",
        "--organization-id invalid",
    ] {
        assert!(parse(&format!("{base} {opt}")).is_err());
    }
    assert!(parse("codex-router harness-account sync-profile --profile invalid").is_err());
    assert!(parse("codex-router harness-account floor invalid clear").is_err());
}
#[test]
fn weekly_floor_requires_a_bounded_integer_or_clear() {
    for raw in ["clear", "0", "1200", "10000"] {
        assert!(super::floor::parse_floor(raw).is_ok())
    }
    for raw in ["10001", "-1", "15%", "65536", ""] {
        assert!(
            super::floor::parse_floor(raw)
                .unwrap_err()
                .contains("0..=10000")
        )
    }
}

use super::{CliContext, HarnessAccountCommandError as Error, run_harness_account_command};
use std::sync::Arc;
use switchboard_account_contracts::{
    AccountHarnessKind as Harness, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookEvent, AccountRouterHookPort, AdapterPortError, CreditUsagePolicy,
    ExhaustionScope, HarnessAuthMethod, ProfileAdminStatus, ProfileQuotaHealth,
};
use switchboard_account_controller::{AccountAdapterRegistry, AccountController, RuntimeStatus};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};

struct NoProbes;
impl AccountAdapterRegistry for NoProbes {
    async fn runtime_status(&self, _: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        panic!("status started a probe")
    }
    async fn initial_quota(
        &self,
        _: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        panic!("status read live quota")
    }
}
impl AccountRouterHookPort for NoProbes {
    async fn emit(&self, _: AccountRouterHookEvent) -> Result<(), AdapterPortError> {
        panic!("status emitted a hook")
    }
}

async fn invoke(root: &std::path::Path, args: &[&str]) -> Result<String, Error> {
    let mut command = vec![OsString::from("--router-root"), root.as_os_str().to_owned()];
    command.extend(args.iter().map(OsString::from));
    let mut stdout = Vec::new();
    let clock =
        router_clock::ManualClock::new(chrono::DateTime::from_timestamp_millis(100).unwrap());
    let context = CliContext::new(vec![("HOME".into(), root.to_str().unwrap().to_owned())]);
    run_harness_account_command(
        super::parse(command)?,
        &context,
        &mut stdout,
        Arc::new(clock),
    )
    .await?;
    Ok(String::from_utf8(stdout).unwrap())
}

#[tokio::test]
async fn list_reports_unused_organization_accounts_only_in_text_for_the_selected_harness() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await.unwrap();
    let profile = AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        harness: Harness::Codex,
        label: "personal".to_owned().try_into().unwrap(),
        owner_person_id: String::from(AccountProfileId::new_v7(1, [2; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        principal_slot_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    store.save_profile(&profile).await.unwrap();
    store.close().await.unwrap();
    let text = invoke(root, &["codex", "list"]).await.unwrap();
    let json = invoke(root, &["codex", "list", "--json"]).await.unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("personal"));
    assert!(!text.contains("organization"));
    let rows: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows.first().and_then(|row| row.get("label")),
        Some(&serde_json::json!("personal"))
    );

    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    for (seed, subject) in [
        (1, "1 organization account is"),
        (2, "2 organization accounts are"),
    ] {
        sqlx::query(
            "INSERT INTO account_profiles
            (id,harness,label,owner_person_id,organization_id,admin_status,created_at,updated_at)
            VALUES (?,'codex',?,NULL,?,'enabled',1,1)",
        )
        .bind(String::from(AccountProfileId::new_v7(2, [seed; 10])))
        .bind(format!("hidden-{seed}"))
        .bind(String::from(AccountProfileId::new_v7(3, [seed; 10])))
        .execute(&mut raw)
        .await
        .unwrap();
        let listed = invoke(root, &["codex", "list"]).await.unwrap();
        assert_eq!(
            listed,
            format!(
                "{text}{subject} kept on this Mac but not used because Switchboard has no organization accounts.\n"
            )
        );
        assert_eq!(
            invoke(root, &["codex", "list", "--json"]).await.unwrap(),
            json
        );
        assert_eq!(invoke(root, &["codex", "status"]).await.unwrap(), text);
        assert!(invoke(root, &["claude", "list"]).await.unwrap().is_empty());
    }
    sqlx::query(
        "INSERT INTO account_profiles
        (id,harness,label,owner_person_id,admin_status,created_at,updated_at)
        VALUES (?,'codex','damaged',?,'unknown',1,1)",
    )
    .bind(String::from(AccountProfileId::new_v7(4, [1; 10])))
    .bind(profile.owner_person_id.as_str())
    .execute(&mut raw)
    .await
    .unwrap();
    let notice = "1 account record on this Mac cannot be read and is not used.";
    let listed = invoke(root, &["codex", "list"]).await.unwrap();
    assert_eq!(
        listed,
        format!(
            "{text}{notice}\n2 organization accounts are kept on this Mac but not used because Switchboard has no organization accounts.\n"
        )
    );
    assert_eq!(
        invoke(root, &["codex", "list", "--json"]).await.unwrap(),
        json
    );
    assert!(invoke(root, &["claude", "list"]).await.unwrap().is_empty());
}

#[tokio::test]
async fn policy_commands_update_all_harnesses_across_store_handles_and_keep_codex_scoped() {
    use codex_router_host::ProviderSessionAccountPinStore;
    use switchboard_session_store::ProviderOperationStore;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let identity = String::from(AccountProfileId::new_v7(1, [99; 10]));
    let owner: switchboard_account_contracts::PersonId = identity.parse().unwrap();
    let sessions = ProviderOperationStore::open(&root.join("sessions.sqlite"))
        .await
        .unwrap();
    let pins = ProviderSessionAccountPinStore::new(
        Arc::new(tokio::sync::Mutex::new(sessions)),
        identity.clone().try_into().unwrap(),
        identity.parse().unwrap(),
    );
    let clock =
        router_clock::ManualClock::new(chrono::DateTime::from_timestamp_millis(100).unwrap());
    let ctrl = AccountController::new(
        Arc::new(clock),
        || panic!("status requested entropy"),
        store,
        pins,
        NoProbes,
        NoProbes,
        1000,
    );
    for (seed, harness) in [
        (1, Harness::Codex),
        (2, Harness::Claude),
        (3, Harness::Antigravity),
        (4, Harness::GrokBuild),
        (5, Harness::Cursor),
    ] {
        let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
        let id = String::from(profile_id);
        let scope = ExhaustionScope {
            harness,
            machine_id: identity.parse().unwrap(),
            owner_person_id: owner.clone(),
        };
        ctrl.store()
            .save_profile(&AccountProfile {
                profile_id,
                harness,
                label: format!("profile-{seed}").try_into().unwrap(),
                owner_person_id: owner.clone(),
                auth_method: HarnessAuthMethod::OAuth,
                local_principal_digest: None,
                admin_status: ProfileAdminStatus::Enabled,
                credit_usage_policy: CreditUsagePolicy::Disallow,
                weekly_quota_floor_bps: None,
                principal_slot_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        for (value, expected) in [
            ("allow", CreditUsagePolicy::Allow),
            ("disallow", CreditUsagePolicy::Disallow),
        ] {
            let out = invoke(root, &["credit-policy", &id, value, "--json"])
                .await
                .unwrap();
            let row: serde_json::Value = serde_json::from_str(&out).unwrap();
            assert_eq!(row["harness"], format!("{harness:?}"));
            assert_eq!(row["credit_usage_policy"], value);
            assert_eq!(row["profile_id"], id);
            let status = ctrl
                .pool_status_snapshot(&scope, &owner, None)
                .await
                .unwrap();
            assert_eq!(status.profiles[0].credit_policy, expected);
            let text = invoke(root, &["credit-policy", &id, value]).await.unwrap();
            assert!(text.contains(&format!("harness={harness:?}")));
            assert!(text.contains(&format!("credit_usage_policy={value}")));
        }
        let result = invoke(root, &["floor", &id, "10000", "--json"]).await;
        if harness == Harness::Cursor {
            assert!(matches!(result, Err(Error::CursorFloorUnsupported)));
            assert!(
                ctrl.store()
                    .load_profile(profile_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .weekly_quota_floor_bps
                    .is_none()
            );
        } else {
            let row: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
            assert_eq!(row["weekly_quota_floor_bps"], 10000);
            assert_eq!(row["harness"], format!("{harness:?}"));
        }
        for clear in ["0", "clear"] {
            invoke(root, &["floor", &id, clear]).await.unwrap();
        }
        assert!(matches!(
            invoke(root, &["credit-policy", &id, "yes"]).await,
            Err(Error::Arguments(_))
        ));
        if harness == Harness::Claude {
            for action in ["status", "login", "disable", "enable", "drain", "retire"] {
                assert!(matches!(
                    invoke(root, &["codex", action, "--profile", &id]).await,
                    Err(Error::UnknownProfile)
                ));
            }
        }
    }
}

#[tokio::test]
async fn sync_profile_compiles_local_files_for_each_primary_harness_and_defers_phase_two() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .unwrap();
    let owner = String::from(AccountProfileId::new_v7(1, [91; 10]));
    for (seed, harness, source, target) in [
        (
            1,
            Harness::Codex,
            ".codex/AGENTS.md",
            "harness-profiles/ID/AGENTS.md",
        ),
        (
            2,
            Harness::Claude,
            ".claude/CLAUDE.md",
            "accounts/claude/ID/config/CLAUDE.md",
        ),
        (
            3,
            Harness::Antigravity,
            ".gemini/GEMINI.md",
            "accounts/antigravity/ID/gemini/GEMINI.md",
        ),
        (4, Harness::Cursor, "", ""),
        (5, Harness::GrokBuild, "", ""),
    ] {
        let profile_id = AccountProfileId::new_v7(1, [seed; 10]);
        let id = String::from(profile_id);
        let profile = AccountProfile {
            profile_id,
            harness,
            label: format!("sync-{seed}").try_into().unwrap(),
            owner_person_id: owner.parse().unwrap(),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            principal_slot_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.save_profile(&profile).await.unwrap();
        let command = ["sync-profile", "--profile", &id];
        if matches!(harness, Harness::Cursor | Harness::GrokBuild) {
            assert!(matches!(
                invoke(root, &command).await,
                Err(Error::Phase2HarnessDeferred)
            ));
            continue;
        }
        let source = root.join(source);
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "local instructions").unwrap();
        let target = root.join(target.replace("ID", &id));
        assert!(!target.exists());
        let output = invoke(root, &["sync-profile", "--profile", &id, "--json"])
            .await
            .unwrap();
        let row: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(row["profile_id"], id);
        assert_eq!(row["harness"], format!("{harness:?}"));
        assert_eq!(row["synced"], true);
        assert_eq!(row["discovery_status"], "unchecked");
        assert_eq!(fs::read_link(&target).unwrap(), source);
        assert_eq!(fs::read(&target).unwrap(), b"local instructions");
        let human = invoke(root, &command).await.unwrap();
        assert!(
            human.contains("Synced")
                && human.contains(&id)
                && human.contains("discovery unchecked")
        );
        assert_eq!(store.load_profile(profile_id).await.unwrap(), Some(profile));
        let workspace = "019f0000-0000-7000-8000-000000000012";
        let folder = root.join("workspace-plugins").join(workspace);
        fs::create_dir_all(&folder).unwrap();
        let manifest = folder.join("manifest.json");
        fs::write(&manifest, "{}").unwrap();
        let failed = invoke(root, &command).await.unwrap_err();
        assert!(failed.to_string().contains(workspace));
        fs::remove_file(manifest).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}

#[test]
fn credential_input_accepts_one_line_and_redacts_the_value() {
    use super::credential::parse_credential;
    let limit = codex_router_host::HarnessDefaultHomes::MAX_CREDENTIAL_BYTES;
    for suffix in ["", "\n", "\r\n"] {
        let key = parse_credential(format!("fixture-canary{suffix}")).unwrap();
        assert_eq!(key.expose_secret(), "fixture-canary");
        assert!(!format!("{key:?}").contains("fixture-canary"));
    }
    for invalid in ["", " \r\n", "key\nsecond", "key\n\n", "key\0"] {
        assert!(matches!(
            parse_credential(invalid.into()),
            Err(Error::InvalidCredential)
        ));
    }
    assert!(parse_credential(format!("{}\r\n", "a".repeat(limit))).is_ok());
    assert!(matches!(
        parse_credential("a".repeat(limit + 1)),
        Err(Error::InvalidCredential)
    ));
}

#[test]
fn only_the_selected_harness_exposes_its_credential_actions() {
    let id = String::from(AccountProfileId::new_v7(1, [8; 10]));
    for (harness, operation) in [
        ("claude", "seal-credential"),
        ("antigravity", "seal-api-key"),
        ("codex", "login"),
    ] {
        for selected in ["claude", "antigravity", "codex"] {
            let args = [selected, operation, "--profile", &id];
            assert_eq!(
                super::parse(args.into_iter().map(OsString::from).collect()).is_ok(),
                selected == harness
            );
        }
        for method in ["oauth", "api-key", "setup-token"] {
            let args = [
                harness,
                "add",
                "--label",
                "test",
                "--owner-person-id",
                &id,
                "--auth-method",
                method,
            ];
            assert_eq!(
                super::parse(args.into_iter().map(OsString::from).collect()).is_ok(),
                method != "setup-token" || harness == "claude"
            );
        }
    }
}

/// The command cannot see a program that the Router runs, so it says when the key counts.
#[test]
fn a_sealed_credential_says_that_the_next_start_uses_it() {
    for harness in [Harness::Claude, Harness::Antigravity] {
        let mut answer = Vec::new();
        let profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [1; 10]),
            harness,
            label: "personal".to_owned().try_into().unwrap(),
            owner_person_id: String::from(AccountProfileId::new_v7(1, [2; 10]))
                .parse()
                .unwrap(),
            auth_method: HarnessAuthMethod::ApiKey,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            principal_slot_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        super::output::Output::Sealed(profile)
            .write(&mut answer, false)
            .unwrap();
        let answer = String::from_utf8(answer).unwrap();
        assert!(
            answer.contains("used from the account's next start"),
            "{answer}"
        );
    }
}
