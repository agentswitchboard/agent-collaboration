//! The active private surface refuses unstamped digests and revisions without a body.
use super::support::*;
use serde_json::json;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Exact private status/body and owning-row assertions propagate fixture failures."
)]
#[tokio::test]
async fn unstamped_private_digests_and_revisions_reveal_nothing_and_unknown_routes_remain_absent()
-> Result {
    let f = Fixture::new().await?;
    let revision = f
        .post(REVISIONS, &organization_floor(A, 1, "active"))
        .await?;
    assert_eq!(revision.status, 503);
    assert!(
        revision.body.is_empty(),
        "an unstamped revision revealed a response payload"
    );
    let digest = f.digest(A).await?;
    assert_eq!(digest.status, 404);
    assert!(
        digest.body.is_empty(),
        "an unknown private digest revealed a response payload"
    );
    for path in [
        "/internal/no-such-signin-route",
        "/organization-admin/v1/engine-health",
        "/organization-admin/v1/engine-retired",
        "/organization-admin/v1/engine-retry",
        "/organization-admin/v1/engine-discard",
    ] {
        let unknown = f.post(path, &json!({"organizationId":A})).await?;
        assert_eq!(unknown.status, 404, "{path}");
        assert!(unknown.body.is_empty(), "{path} returned a body");
    }
    let counts=f.rows(A,"SELECT (SELECT COUNT(*) FROM signin_organization_identity),(SELECT COUNT(*) FROM signin_change_records),(SELECT COUNT(*) FROM admin_used_requests),(SELECT COUNT(*) FROM signin_authorization_floors),(SELECT COUNT(*) FROM signin_person_authorization_floors),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM directory_workspaces)",vec![]).await?;
    assert!(
        counts == vec![vec![number(0)?; 7]],
        "refused private requests wrote business, proof or decision rows"
    );
    f.close().await
}
