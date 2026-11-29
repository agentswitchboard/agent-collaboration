//! Exact issuer-owned vectors from switchboard b1c9f6f6, with no local verdict changes.
//! The pinned source bytes stay intact. Contract 1 changes only the machine identity fields.
use fleet_contracts::{
    DecideDeviceLogin, DecideMachineToken, DeviceLoginDecision, DeviceLoginRefusal,
    MachineTokenDecision, MachineTokenRefusal,
};
// The issuer's targeted change records are judged by Central's stored record codec.
use fleet_signin::organization_change::OrganizationChangeRecord;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};

const VECTORS: &str =
    include_str!("../../contracts/issuer-mirror/machine-login-validation-vectors.json");
const VARIANTS: &str =
    include_str!("../../contracts/issuer-mirror/machine-login-decision-variants.json");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VectorFile {
    source: String,
    vectors: Vec<Vector>,
}
#[derive(Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase", deny_unknown_fields)]
enum Vector {
    Accept {
        contract: String,
        input: Value,
        output: String,
    },
    Refuse {
        contract: String,
        input: Value,
    },
}
impl Vector {
    fn contract(&self) -> &str {
        match self {
            Self::Accept { contract, .. } | Self::Refuse { contract, .. } => contract,
        }
    }
    fn input(&self) -> &Value {
        match self {
            Self::Accept { input, .. } | Self::Refuse { input, .. } => input,
        }
    }
}
fn judge<T: DeserializeOwned + Serialize>(vector: &Vector) -> Result<(), String> {
    let project_identity = matches!(
        vector.contract(),
        "DecideDeviceLogin" | "MachineTokenDecision"
    );
    let mut input = vector.input().clone();
    if project_identity {
        project_machine_id(&mut input);
    }
    let parsed = serde_json::from_value::<T>(input);
    if matches!(vector, Vector::Refuse { .. }) {
        return if parsed.is_err() {
            Ok(())
        } else {
            Err("accepted a refused input".to_owned())
        };
    }
    let Vector::Accept { output, .. } = vector else {
        return Err("refusal vector reached the accepted-output comparison".to_owned());
    };
    let parsed = parsed.map_err(|error| format!("refused an accepted input: {error}"))?;
    let written = serde_json::to_string(&parsed).map_err(|error| error.to_string())?;
    let expected = if project_identity {
        let mut expected = output.replacen("\"installation\":", "\"machineId\":", 1);
        if let Some(peer) = vector.input().get("peer") {
            expected = expected.replacen(&format!(",\"peer\":{peer}"), "", 1);
        }
        expected
    } else {
        output.clone()
    };
    if written == expected {
        Ok(())
    } else {
        Err("serialized bytes differ from issuer output".to_owned())
    }
}
/// Project the superseded wire names while preserving the original verdicts.
/// A malformed legacy peer remains an unknown field, so that vector must still
/// fail. The separate issuer vectors also require rejection of a valid legacy
/// field alongside a valid machine ID.
fn project_machine_id(value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    if let Some(installation) = fields.remove("installation") {
        fields.insert("machineId".to_owned(), installation);
    }
    if fields
        .get("peer")
        .and_then(Value::as_str)
        .is_some_and(|id| id.parse::<workspace_ids::MachineId>().is_ok())
    {
        fields.remove("peer");
    }
}

fn check(vector: &Vector) -> Result<(), String> {
    match vector.contract() {
        "DecideDeviceLogin" => judge::<DecideDeviceLogin>(vector),
        "DeviceLoginDecision" => judge::<DeviceLoginDecision>(vector),
        "DeviceLoginRefusal" => judge::<DeviceLoginRefusal>(vector),
        "DecideMachineToken" => judge::<DecideMachineToken>(vector),
        "MachineTokenDecision" => judge::<MachineTokenDecision>(vector),
        "MachineTokenRefusal" => judge::<MachineTokenRefusal>(vector),
        "OrganizationChangeRecord"
            if matches!(vector, Vector::Accept { .. })
                && vector.input()["kind"] == "allowanceChanged" =>
        {
            if serde_json::from_value::<OrganizationChangeRecord>(vector.input().clone()).is_err() {
                Ok(())
            } else {
                Err("D7 retired the historical allowanceChanged variant".to_owned())
            }
        }
        "OrganizationChangeRecord" => judge::<OrganizationChangeRecord>(vector),
        other => Err(format!("unmapped central contract: {other}")),
    }
}

#[test]
fn central_agrees_with_every_issuer_vector_byte_for_byte() {
    assert_eq!(
        format!("{:x}", Sha256::digest(VECTORS.as_bytes())),
        "e1aef1e60ec377e284cc27b64bd326788f979f95916c16d2251a0f092972dbf8"
    );
    let file: VectorFile = serde_json::from_str(VECTORS).unwrap();
    assert!(file.source.contains("N03"));
    assert_eq!(file.vectors.len(), 106);
    let mut disagreements = Vec::new();
    for (index, vector) in file.vectors.iter().enumerate() {
        if let Err(disagreement) = check(vector) {
            disagreements.push(format!(
                "vector {} {}: {disagreement}",
                index + 1,
                vector.contract()
            ));
        }
    }
    assert!(
        disagreements.is_empty(),
        "issuer vector disagreements:\n{}",
        disagreements.join("\n")
    );
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecisionVariants {
    device_login: Vec<Value>,
    machine_token: Vec<Value>,
}

#[test]
fn every_issuer_decision_variant_is_consumed_without_local_exceptions() {
    assert_eq!(
        format!("{:x}", Sha256::digest(VARIANTS.as_bytes())),
        "111526de90e8d1766cd88971b0f4fbb1f211678428cde7daaca053ddc9d795d0"
    );
    let variants: DecisionVariants = serde_json::from_str(VARIANTS).unwrap();
    assert_eq!(variants.device_login.len(), 5);
    assert_eq!(variants.machine_token.len(), 6);
    for input in variants.device_login {
        let parsed: DeviceLoginDecision = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), input);
    }
    for mut input in variants.machine_token {
        project_machine_id(&mut input);
        let parsed: MachineTokenDecision = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), input);
    }
}
