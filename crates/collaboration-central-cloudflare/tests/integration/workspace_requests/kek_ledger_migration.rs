use super::*;

use serde_json::json;
use std::os::unix::fs::PermissionsExt as _;

pub(super) fn assert_history(history: &central_storage::ReadOutcome, versions: usize) {
    use fleet_storage_schema::workspace_migrations::kek_ledger_migrator;
    let source = kek_ledger_migrator();
    assert_eq!(history.rows.len(), versions);
    let checked =
        collaboration_central_conformance::workspace_schema_fixture::check_applied_migrations(
            history,
            source
                .iter()
                .take(versions)
                .map(|m| (m.version, m.description.as_ref(), m.checksum.as_ref())),
        );
    assert_eq!(checked, Ok(()));
}

#[tokio::test]
async fn workerd_v1_ledger_survives_expand_and_a_rollback_that_knows_both_migrations() {
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let seed = WorkerdHost::open_with_persistence(clock.clone(), root.path())
        .await
        .unwrap();
    assert!(
        post_ledger::<bool>(
            seed.public_origin(),
            "set-clock",
            &json!({"unixMillis":BASE_TIME_MS})
        )
        .await
    );
    let history: Result<ReadOutcome, StoreFailure> =
        post_ledger(seed.public_origin(), "seed-ledger-v1", &()).await;
    assert_history(&history.unwrap(), 1);
    seed.close().await;

    let org = json!({"organizationId":org_id("73")});
    for rollback in [false, true] {
        let host = WorkerdHost::open_with_persistence(clock.clone(), root.path())
            .await
            .unwrap();
        let origin = host.public_origin();
        assert!(
            post_ledger::<bool>(origin, "set-clock", &json!({"unixMillis":BASE_TIME_MS})).await
        );
        if rollback {
            assert_eq!(
                post_ledger::<String>(origin, "open-ledger-v1", &()).await,
                "VersionMissing(2)"
            );
        }
        // Each cold open uses the production migrator shared with the rollback build.
        assert_eq!(
            post_ledger::<Result<u32, KekLedgerError>>(origin, "write-floor", &())
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            post_ledger::<Result<u64, KekLedgerError>>(
                origin,
                "reservations-committed",
                &json!({"generation":2})
            )
            .await
            .unwrap(),
            7
        );
        let history: Result<ReadOutcome, StoreFailure> =
            post_ledger(origin, "migrations", &()).await;
        assert_history(&history.unwrap(), 2);
        if !rollback {
            assert!(
                !post_ledger::<Result<bool, KekLedgerError>>(origin, "organization-exists", &org)
                    .await
                    .unwrap()
            );
            post_ledger::<Result<(), KekLedgerError>>(
                origin,
                "record-provisioned-organization",
                &org,
            )
            .await
            .unwrap();
        }
        assert!(
            post_ledger::<Result<bool, KekLedgerError>>(origin, "organization-exists", &org)
                .await
                .unwrap()
        );
        host.close().await;
    }
}
