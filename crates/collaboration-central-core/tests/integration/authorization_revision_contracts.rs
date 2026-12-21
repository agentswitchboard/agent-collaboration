//! Literal authorization-revision wire oracles and serializer-generated artifact freshness.
use crate::contract_artifacts;
use collaboration_central_core::identity_contract::{
    AuthorizationRevision, AuthorizationRevisionAcknowledgement,
};
use serde_json::json;

#[test]
fn authorization_revision_wire_contract() {
    // Pinned switchboard-public fleetPermissionPolicyDigest for Stage 3.
    contract_artifacts::assert_contract::<AuthorizationRevision>(
        "AuthorizationRevision",
        vec![
            json!({"kind":"organization","organizationId":"019a3dce-2000-7000-8000-000000000001","permissionPolicyDigest":"cae0eb3716ec9729e3f61674ef53306e0ac7119f626d93e01ec205fd79d30d7bd1dcede94530a6b1c094d6d2dacfd1089a99941ac76db009911a24011ad2bf4d","revision":3,"state":"active"}),
            json!({"kind":"person","organizationId":"019a3dce-2000-7000-8000-000000000001","personId":"019a3dce-2000-7000-8000-000000000002","subjectId":"019a3dce-2000-7000-8000-000000000003","revision":4,"state":"inactive"}),
        ],
        false,
    );
}

#[test]
fn authorization_revision_acknowledgement_wire_contract() {
    contract_artifacts::assert_contract::<AuthorizationRevisionAcknowledgement>(
        "AuthorizationRevisionAcknowledgement",
        vec![json!({"acknowledgedRevision":4})],
        false,
    );
}
