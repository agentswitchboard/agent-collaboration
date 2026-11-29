//! A person's workspace create as the organization ledger records it, and the
//! T06 intent digest (`{v:1, operation, organization, target, operationId,
//! params}`, RFC 8785 JCS, SHA-256, base64url) its request log row retains.
use super::compact_jwt::sha256_url;
use super::refusal::PersonRequestRefusal;
use fleet_contracts::workspace_description::deserialize_description;
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The stable operation identity, chosen once by the caller and kept on every
/// retry. Central's request log retains its committed outcome.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AdminOperationId(String);
impl TryFrom<String> for AdminOperationId {
    type Error = PersonRequestRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        super::compact_jwt::uuid_v7(&value, PersonRequestRefusal::OperationBody)?;
        Ok(Self(value))
    }
}
impl From<AdminOperationId> for String {
    fn from(value: AdminOperationId) -> Self {
        value.0
    }
}
impl AdminOperationId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A workspace name exactly as the Fleet stores it: the Fleet's own
/// `ResourceName` rules, but a name that would be trimmed is refused rather
/// than rewritten, so the intent digest hashes the stored name.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct WorkspaceName(message_board::ResourceName);
impl TryFrom<String> for WorkspaceName {
    type Error = PersonRequestRefusal;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let name = message_board::ResourceName::try_from(value.clone())
            .map_err(|_| PersonRequestRefusal::OperationBody)?;
        if name.as_str() != value {
            return Err(PersonRequestRefusal::OperationBody);
        }
        Ok(Self(name))
    }
}
impl From<WorkspaceName> for String {
    fn from(value: WorkspaceName) -> Self {
        value.0.into()
    }
}
impl WorkspaceName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkspaceRequest {
    pub organization_id: OrganizationId,
    pub operation_id: AdminOperationId,
    pub name: WorkspaceName,
    #[serde(deserialize_with = "deserialize_description")]
    pub description: String,
}

/// The version-one create intent; `params` holds every field that changes the effect.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateWorkspaceIntent<'request> {
    v: u8,
    operation: &'static str,
    organization: &'request OrganizationId,
    target: &'request OrganizationId,
    operation_id: &'request AdminOperationId,
    params: CreateWorkspaceParams<'request>,
}

#[derive(Serialize)]
struct CreateWorkspaceParams<'request> {
    name: &'request WorkspaceName,
    description: &'request str,
}

impl CreateWorkspaceRequest {
    /// JCS(intent): the canonical bytes the request log's content digest hashes.
    pub fn canonical_intent(&self) -> Result<String, PersonRequestRefusal> {
        let intent = serde_json::to_value(CreateWorkspaceIntent {
            v: 1,
            operation: "CreateWorkspace",
            organization: &self.organization_id,
            target: &self.organization_id,
            operation_id: &self.operation_id,
            params: CreateWorkspaceParams {
                name: &self.name,
                description: &self.description,
            },
        })
        .map_err(|_| PersonRequestRefusal::OperationBody)?;
        canonical_json(&intent)
    }

    /// base64url(SHA-256(JCS(intent))): the request log's content digest, so a
    /// retry with a changed name or description is a conflict.
    pub fn intent_digest(&self) -> Result<String, PersonRequestRefusal> {
        Ok(sha256_url(self.canonical_intent()?.as_bytes()))
    }
}

/// RFC 8785 for the closed intent shapes: object members sorted by key
/// (all keys here are ASCII, so code-unit and byte order agree), no
/// insignificant whitespace, integers only, JSON string escaping.
pub(crate) fn canonical_json(value: &Value) -> Result<String, PersonRequestRefusal> {
    let mut out = String::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut String) -> Result<(), PersonRequestRefusal> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => {
            out.push_str(
                &serde_json::to_string(value).map_err(|_| PersonRequestRefusal::OperationBody)?,
            );
        }
        Value::Number(number) => {
            if !(number.is_i64() || number.is_u64()) {
                return Err(PersonRequestRefusal::OperationBody);
            }
            out.push_str(&number.to_string());
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out)?;
            }
            out.push(']');
        }
        Value::Object(members) => {
            let mut keys = members.keys().collect::<Vec<_>>();
            keys.sort_unstable_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(
                    &serde_json::to_string(key).map_err(|_| PersonRequestRefusal::OperationBody)?,
                );
                out.push(':');
                let member = members
                    .get(key)
                    .ok_or(PersonRequestRefusal::OperationBody)?;
                write_canonical(member, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "workspace_create_request_test.rs"]
mod tests;
