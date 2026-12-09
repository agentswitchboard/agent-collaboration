//! pq/DEL-01 Review Round 1 F2 regression on real local `workerd`:
//! reproduces `probe-custody.json` (paused snapshot vs revoke, plus retire and
//! paused issuance vs revoke) and proves `TicketKeyOwnerCache` never resurrects
//! an evicted signing handle.

use super::support::HeldClock;
use super::workerd_host::{WorkerdHost, workerd_control_http_client};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_core::ticket_key_custody::{
    KeyLifecycleTransitionReceipt, STAGE_INTERVAL_MS, TicketKeyCustodyError, TicketKeyLifecycle,
};
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicI64};

const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
const BASE_TIME_MS: i64 = 1_861_920_000_000;
const PERSON_ID: &str = "0195c1e0-0000-7000-8000-000000000901";
const MACHINE_ID: &str = "0195c1e0-0000-7000-8000-000000000902";
const WORKSPACE_ID: &str = "0195c1e0-0000-7000-8000-000000000903";

fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000008{suffix}\""))
        .expect("valid org id")
}

fn kek_doc_v1_json() -> String {
    format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x11_u8; 32]),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StagedKeyJson {
    kid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotResponseJson {
    keys: Vec<serde_json::Value>,
}

async fn post_ledger<T: DeserializeOwned>(origin: &str, op: &str, body: &impl Serialize) -> T {
    let response = workerd_control_http_client()
        .post(format!("{origin}/test-support/ticket-custody/ledger/{op}"))
        .json(body)
        .send()
        .await
        .expect("ledger request sent");
    assert_eq!(response.status(), 200);
    response.json().await.expect("ledger json")
}

async fn post_org<T: DeserializeOwned>(
    origin: &str,
    org: &OrganizationId,
    op: &str,
    body: &impl Serialize,
) -> T {
    let response = workerd_control_http_client()
        .post(format!(
            "{origin}/test-support/ticket-custody/org/{}/{op}",
            org.as_str()
        ))
        .json(body)
        .send()
        .await
        .expect("org request sent");
    assert_eq!(response.status(), 200);
    response.json().await.expect("org json")
}

#[tokio::test]
async fn v5_f2_workerd_in_flight_snapshot_and_issuance_never_resurrect_evicted_cache_entry() {
    let clock = Arc::new(HeldClock(AtomicI64::new(BASE_TIME_MS)));
    let host = WorkerdHost::open(clock).await.unwrap();
    let origin = host.public_origin().to_owned();

    let _: bool = post_ledger(
        &origin,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;

    // Cases 1 & 2: Paused snapshot after SQL cut vs revoke (Case 1) and retire (Case 2).
    for (suffix, do_revoke) in [("01", true), ("02", false)] {
        let org = org_id(suffix);
        let _: bool = post_org(
            &origin,
            &org,
            "set-clock",
            &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
        )
        .await;
        let _: bool = post_org(
            &origin,
            &org,
            "set-kek-doc",
            &serde_json::json!({ "kekDocJson": kek_doc_v1_json() }),
        )
        .await;

        let staged: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
            &origin,
            &org,
            "stage-key",
            &serde_json::json!({ "injectFault": false }),
        )
        .await;
        let kid = staged.expect("stage key").kid;

        let _: bool = post_org(
            &origin,
            &org,
            "arm-pause",
            &serde_json::json!({ "slot": "snapshot" }),
        )
        .await;

        let snap_origin = origin.clone();
        let snap_org = org.clone();
        let snap_task = tokio::spawn(async move {
            let res: Result<SnapshotResponseJson, TicketKeyCustodyError> =
                post_org(&snap_origin, &snap_org, "snapshot-key-set", &()).await;
            res
        });

        let _: bool = post_org(
            &origin,
            &org,
            "wait-paused",
            &serde_json::json!({ "slot": "snapshot" }),
        )
        .await;

        let op = if do_revoke {
            "revoke-key"
        } else {
            "retire-key"
        };
        let transition: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> =
            post_org(&origin, &org, op, &serde_json::json!({ "kid": kid })).await;
        let expected_lc = if do_revoke {
            TicketKeyLifecycle::Revoked
        } else {
            TicketKeyLifecycle::Retired
        };
        assert_eq!(transition.expect("transition").lifecycle, expected_lc);

        let contains_after_evict: bool = post_org(
            &origin,
            &org,
            "inspect-cache-contains",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(!contains_after_evict);

        let released: bool = post_org(
            &origin,
            &org,
            "release-pause",
            &serde_json::json!({ "slot": "snapshot" }),
        )
        .await;
        assert!(released);

        let historical = snap_task
            .await
            .expect("snapshot joined")
            .expect("historical cut validates");
        assert_eq!(historical.keys.len(), 1);

        let contains_after_resume: bool = post_org(
            &origin,
            &org,
            "inspect-cache-contains",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(
            !contains_after_resume,
            "F2 workerd: resumed snapshot must NOT resurrect evicted handle (revoke={do_revoke})"
        );

        let current: Result<SnapshotResponseJson, TicketKeyCustodyError> =
            post_org(&origin, &org, "snapshot-key-set", &()).await;
        assert!(current.expect("fresh snapshot").keys.is_empty());
        let contains_after_current: bool = post_org(
            &origin,
            &org,
            "inspect-cache-contains",
            &serde_json::json!({ "kid": kid }),
        )
        .await;
        assert!(!contains_after_current);
    }

    // Case 3: In-flight issuance paused after Phase 1 Reserve vs revoke.
    let org = org_id("03");
    let _: bool = post_org(
        &origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": BASE_TIME_MS }),
    )
    .await;
    let _: bool = post_org(
        &origin,
        &org,
        "set-kek-doc",
        &serde_json::json!({ "kekDocJson": kek_doc_v1_json() }),
    )
    .await;
    let staged: Result<StagedKeyJson, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "stage-key",
        &serde_json::json!({ "injectFault": false }),
    )
    .await;
    let kid = staged.expect("stage key").kid;
    let t_issue = BASE_TIME_MS + STAGE_INTERVAL_MS;
    let _: bool = post_org(
        &origin,
        &org,
        "set-clock",
        &serde_json::json!({ "unixMillis": t_issue }),
    )
    .await;
    let activated: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "activate-key",
        &serde_json::json!({ "kid": kid }),
    )
    .await;
    assert_eq!(
        activated.expect("activate").lifecycle,
        TicketKeyLifecycle::Active
    );

    let _: bool = post_org(
        &origin,
        &org,
        "arm-pause",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;
    let issue_origin = origin.clone();
    let issue_org = org.clone();
    let issue_task = tokio::spawn(async move {
        let res: Result<serde_json::Value, TicketKeyCustodyError> = post_org(
            &issue_origin,
            &issue_org,
            "issue-ticket",
            &serde_json::json!({
                "personId": PERSON_ID,
                "machineId": MACHINE_ID,
                "workspaceId": WORKSPACE_ID,
                "issuedAtMs": u64::try_from(t_issue).expect("u64"),
                "expiresAtMs": u64::try_from(t_issue + 300_000).expect("u64"),
            }),
        )
        .await;
        res
    });

    let _: bool = post_org(
        &origin,
        &org,
        "wait-paused",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;
    let revoked: Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError> = post_org(
        &origin,
        &org,
        "revoke-key",
        &serde_json::json!({ "kid": kid }),
    )
    .await;
    assert_eq!(
        revoked.expect("revoke").lifecycle,
        TicketKeyLifecycle::Revoked
    );

    let released: bool = post_org(
        &origin,
        &org,
        "release-pause",
        &serde_json::json!({ "slot": "reserve" }),
    )
    .await;
    assert!(released);
    assert_eq!(
        issue_task.await.expect("issue joined").unwrap_err(),
        TicketKeyCustodyError::IssuanceConflict
    );
    let contains_after_issue: bool = post_org(
        &origin,
        &org,
        "inspect-cache-contains",
        &serde_json::json!({ "kid": kid }),
    )
    .await;
    assert!(
        !contains_after_issue,
        "F2 workerd: in-flight issuance must NOT resurrect revoked handle in owner cache"
    );

    host.close().await;
}
