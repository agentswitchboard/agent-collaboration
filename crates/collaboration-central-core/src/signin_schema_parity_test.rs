use fleet_contracts::{
    OrganizationStatementDigestReply, ProvisionOrganization, ProvisionOrganizationResult,
    ReadOrganizationStatementDigest,
};
use serde_json::json;

#[path = "../tests/support/contract_artifacts.rs"]
mod contract_artifacts;
#[path = "../tests/support/schema_validation.rs"]
mod schema_validation;

#[test]
fn provisioning_wire_contracts() {
    contract_artifacts::assert_contract::<ProvisionOrganization>(
        "ProvisionOrganization",
        vec![json!({
            "organizationId": "019a3dce-2000-7000-8000-000000000001",
            "organizationStatement": "e30.e30.AA"
        })],
        false,
    );
    contract_artifacts::assert_contract::<ProvisionOrganizationResult>(
        "ProvisionOrganizationResult",
        vec![json!({"result":"provisioned"})],
        false,
    );
    contract_artifacts::assert_contract::<ReadOrganizationStatementDigest>(
        "ReadOrganizationStatementDigest",
        vec![json!({"organizationId":"019a3dce-2000-7000-8000-000000000001"})],
        false,
    );
    contract_artifacts::assert_contract::<OrganizationStatementDigestReply>(
        "OrganizationStatementDigestReply",
        vec![
            serde_json::from_str(include_str!(
                "../../fleet-contracts/tests/fixtures/organization-statement-digest.json"
            ))
            .unwrap(),
        ],
        false,
    );
}
