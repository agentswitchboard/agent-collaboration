//! F2: operation replay expires; the workspace identity and unique name do not.
use super::support::*;
use central_storage::SqlValue;
use serde_json::json;
use std::time::Duration;

async fn unchanged_directory(f: &Fixture) -> Result<Vec<Vec<Vec<SqlValue>>>> {
    let mut rows = vec![];
    for sql in [
        "SELECT * FROM directory_workspaces ORDER BY workspace_id",
        "SELECT * FROM signin_change_records ORDER BY id",
        collaboration_central_conformance::canonical_actor_readback!(
            "SELECT * FROM canonical_actors ORDER BY actor_identity_id"
        ),
        "SELECT * FROM signin_organization_identity ORDER BY id",
        "SELECT * FROM signin_authorization_floors ORDER BY id",
        "SELECT * FROM signin_person_authorization_floors ORDER BY id",
    ] {
        rows.push(f.rows(A, sql, vec![]).await?);
    }
    Ok(rows)
}

async fn ledger(f: &Fixture, operation: &str) -> Result<Vec<Vec<SqlValue>>> {
    f.rows(A,"SELECT caller,content_digest,answer,created_at,updated_at FROM runtime_request_log WHERE request_id=?",vec![text(operation)]).await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Independent late retries must expose the exact retained refusal or fully rolled-back PK conflict over the real person link."
)]
#[tokio::test]
async fn person_create_after_ledger_expiry_retains_name_refusal_and_rolls_back_identity_conflict()
-> Result {
    // Each path owns its original Applied ledger row. The same-name refusal
    // cannot replace the row before the changed-name PK path is exercised.
    for changed_name in [false, true] {
        let f = Fixture::new().await?;
        f.ready().await?;
        let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
        let operation = if changed_name {
            "019f0000-0000-7000-8000-00000000d7f2"
        } else {
            "019f0000-0000-7000-8000-00000000d7f1"
        };
        let first = create(
            &f,
            &owner,
            operation,
            "Original workspace",
            "Original description",
        )
        .await?;
        let workspace = json!({"workspaceId":operation,"name":"Original workspace","description":"Original description","state":"active"});
        assert_eq!(first, json!({"result":"created","workspace":workspace}));
        let original = ledger(&f, operation).await?;
        assert_eq!(original.len(), 1);
        let Some(SqlValue::Text(answer)) = original.first().and_then(|row| row.get(2)) else {
            return Err("initial ledger answer missing".into());
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(answer)?,
            json!({"result":"applied","workspace":workspace}),
            "initial ledger must hold the original Applied answer"
        );
        let directory = unchanged_directory(&f).await?;
        f.clock.advance(Duration::from_millis(86_400_001)).await?;
        let now = signed::NOW_SECONDS * 1000 + 86_400_001;
        let now_text = chrono::DateTime::from_timestamp_millis(now)
            .ok_or("fixture UTC range")?
            .to_rfc3339();
        let owner = signed::Person::owner(A, f.clock_time())?;
        let name = if changed_name {
            "Changed unused name"
        } else {
            "Original workspace"
        };
        if changed_name {
            assert!(
                f.rows(
                    A,
                    "SELECT workspace_id FROM directory_workspaces WHERE lower(trim(name))=lower(trim(?))",
                    vec![text(name)]
                )
                .await?
                .is_empty(),
                "changed-name path must reach the existing workspace PK, not name collision"
            );
        }
        let before = all_effects(&f).await?;
        let late = create(&f, &owner, operation, name, "Original description").await?;
        if changed_name {
            assert_eq!(late, refused("conflict"));
            assert!(
                all_effects(&f).await? == before,
                "PK conflict retained an answer or partial effect"
            );
            assert!(
                ledger(&f, operation).await? == original,
                "unretained PK conflict replaced the original Applied ledger row"
            );
            assert_eq!(
                create(&f, &owner, operation, name, "Original description").await?,
                late,
                "the identical retry must conflict again"
            );
            assert!(
                all_effects(&f).await? == before,
                "PK retry changed owning rows"
            );
        } else {
            assert_eq!(late, refused("nameInUse"));
            let refusal = ledger(&f, operation).await?;
            let row = refusal.first().ok_or("new refusal ledger row missing")?;
            let old = original.first().ok_or("original ledger row missing")?;
            assert_eq!(refusal.len(), 1);
            assert!(
                row.first() == old.first() && row.get(1) == old.get(1),
                "late same-name decision changes neither actor nor content identity"
            );
            assert_eq!(
                row.get(2),
                Some(&text("{\"result\":\"refused\",\"reason\":\"nameInUse\"}"))
            );
            assert_eq!(row.get(3), Some(&text(&now_text)));
            assert_eq!(row.get(4), Some(&text(&now_text)));
            assert!(
                refusal != original,
                "the expired Applied answer was not replaced by a newly retained refusal"
            );
            assert!(
                unchanged_directory(&f).await? == directory,
                "late name refusal changed workspace, audit, actor or authority"
            );
            assert_eq!(
                create(
                    &f,
                    &owner,
                    operation,
                    "Original workspace",
                    "Original description",
                )
                .await?,
                late,
                "a replay serves the newly retained refusal"
            );
            assert!(
                ledger(&f, operation).await? == refusal,
                "refusal replay rewrote the new decision timestamp"
            );
        }
        // A late same-name caller can recover its real workspace by operation ID.
        let lookup = f
            .person_answer(
                &owner,
                "lookupOrganizationWorkspace",
                json!({"workspaceId":operation}),
            )
            .await?;
        assert_eq!(lookup, json!({"result":"found","workspace":workspace}));
        assert!(
            unchanged_directory(&f).await? == directory,
            "lookup or late retry changed the original directory or audit"
        );
        if changed_name {
            assert!(ledger(&f, operation).await? == original);
        }
        f.close().await?;
    }
    Ok(())
}
