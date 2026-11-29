//! Literal authorization-revision wire oracles and serializer-generated artifact freshness.
use crate::contract_artifacts;
use collaboration_central_core::identity_contract::{
    AuthorizationRevision, AuthorizationRevisionAcknowledgement,
};
use serde_json::json;

#[test]
fn authorization_revision_wire_contract() {
    // Policy digest copied from switchboard b1c9f6f616f5f77fbc87eaec877120ac06f4b1d3.
    contract_artifacts::assert_contract::<AuthorizationRevision>(
        "AuthorizationRevision",
        vec![
            json!({"kind":"organization","organizationId":"019a3dce-2000-7000-8000-000000000001","permissionPolicyDigest":"af40ec7fb999c4ef7f9611f322bab013e05666b56cd1d3101fac1e9e001d074a","revision":3,"state":"active"}),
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
