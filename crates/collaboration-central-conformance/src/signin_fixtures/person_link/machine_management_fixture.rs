//! The machine-management scenarios' fixture: the managing person, machines
//! enrolled through the private sign-in entry, and the exact wire JSON and
//! stored rows each case compares against.

use super::super::{NOW_SECONDS, OWNER, Person, fresh_request_id};
use super::edge_host::PersonLinkEdgeHost;
use super::organization_reads::{answered, expect_call};
use super::{dial, person_link_bearer};
use crate::ConformanceResult as Result;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

pub(super) const LIST_CALL: &str = "listOrganizationMachines";
pub(super) const SET_CALL: &str = "setMachineWorkspaceAllowance";
pub(super) const WORKSPACE_NAME: &str = "Machine management workspace";
pub(super) const FIRST_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa01";
pub(super) const SECOND_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa02";
pub(super) const ALLOW: &str = "workspaceAdmin:allowMachine";
pub(super) const WITHDRAW: &str = "workspaceAdmin:withdrawMachine";
const NOW_MILLIS: i64 = NOW_SECONDS * 1000;

/// What a person's allowance operations stored, oldest operation first: each
/// change, and each receipt of an operation that left its pair as it was.
/// The key's suffix tells the two apart.
pub(super) const PERSON_ALLOWANCE_RECORDS: &str = "SELECT json_array(request_id,target_id,workspace_id,allowance_state,actor_person_id,permission_checked) FROM signin_change_records WHERE kind IN ('machineAllowanceChanged','machineAllowanceUnchanged') AND permission_checked IN ('workspaceAdmin:allowMachine','workspaceAdmin:withdrawMachine') ORDER BY request_id";
/// How many pairs are stored, and how many of them are active.
pub(super) const PAIR_COUNTS: &str =
    "SELECT json_array(count(*),coalesce(sum(state='active'),0)) FROM login_machine_allowances";
/// Every stored pair, which machine admission reads.
pub(super) const STORED_PAIRS: &str = "SELECT json_array(machine_id,workspace_id,state) FROM login_machine_allowances ORDER BY machine_id,workspace_id";

/// The owner, allowed to manage machines and revoke them.
pub(super) fn manager(organization: &str) -> Result<Person> {
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    // The Owner discovers every workspace, so sees every machine and allowance
    // (`data-and-access-spec` DA-E1, DA-R1).
    person
        .permissions
        .extend([ALLOW, WITHDRAW, "machine:revoke", "workspace:discover"].map(str::to_owned));
    Ok(person)
}

pub(super) async fn open(host: &impl PersonLinkEdgeHost, person: &Person) -> Result<WebSocket> {
    dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &person_link_bearer(person, NOW_SECONDS, 100, 140)?,
    )
    .await
}

/// A completed enrollment and when its first token grant ends.
pub(super) struct Enrolled {
    pub(super) enrollment: String,
    pub(super) grant_expires_at: i64,
}

/// Approves and completes one enrollment through the private sign-in entry,
/// allowed into `workspaces`.
pub(super) async fn enroll(
    host: &impl PersonLinkEdgeHost,
    machine: &str,
    workspaces: &[&str],
) -> Result<Enrolled> {
    let organization = host.organization();
    let (status, body) = host
        .post(
            "/internal/device-login-decisions",
            &json!({"organizationId":organization,"approver":OWNER,
                "permissionChecked":"machine:enroll","requestId":fresh_request_id(NOW_SECONDS)?,
                "machineId":machine,"label":label(machine),"allowedWorkspaces":workspaces,
                "approverSecondFactorAt":NOW_SECONDS-60,"codeExpiresAt":NOW_SECONDS+600}),
        )
        .await?;
    let approval: Value = serde_json::from_slice(&body)?;
    let enrollment = approval
        .get("enrollmentId")
        .and_then(Value::as_str)
        .filter(|_| status == 200 && approval.get("result") == Some(&json!("approved")))
        .ok_or_else(|| format!("{machine}: enrollment was not approved: {approval}"))?
        .to_owned();
    let (status, body) = host
        .post(
            "/internal/machine-token-decisions",
            &json!({"organizationId":organization,"enrollmentId":enrollment,"clientId":enrollment}),
        )
        .await?;
    let grant: Value = serde_json::from_slice(&body)?;
    if status != 200
        || grant.get("result") != Some(&json!("grant"))
        || grant.get("machineId") != Some(&json!(machine))
    {
        return Err(format!("{machine}: the enrollment did not complete: {grant}").into());
    }
    let grant_expires_at = grant
        .get("grantExpiresAt")
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{machine}: the grant has no expiry: {grant}"))?;
    Ok(Enrolled {
        enrollment,
        grant_expires_at,
    })
}

fn label(machine: &str) -> String {
    let suffix: String = machine
        .chars()
        .skip(machine.chars().count().saturating_sub(2))
        .collect();
    format!("Managed machine {suffix}")
}

pub(super) fn machine_view(
    machine: &str,
    enrollment: &str,
    generation: u64,
    state: &str,
    allowed: Vec<Value>,
) -> Value {
    json!({
        "machineId":machine,"enrollmentId":enrollment,"enrollmentGeneration":generation,
        "label":label(machine),"state":state,"presence":{"kind":"unknown"},
        "allowedWorkspaces":allowed,"createdAtMillis":NOW_MILLIS,"updatedAtMillis":NOW_MILLIS,
    })
}

pub(super) fn allowance(workspace: &str, state: &str) -> Value {
    allowance_with_name(workspace, WORKSPACE_NAME, state)
}

pub(super) fn allowance_with_name(workspace: &str, name: &str, state: &str) -> Value {
    json!({"workspaceId":workspace,"workspaceName":name,"state":state,
        "updatedAtMillis":NOW_MILLIS})
}

pub(super) fn applied(workspace: &str, state: &str) -> Value {
    json!({"result":"applied","allowance":allowance(workspace, state)})
}

pub(super) fn refused(kind: &str) -> Value {
    json!({"result":"refused","reason":{"kind":kind}})
}

pub(super) fn change(operation: &str, workspace: &str, state: &str, permission: &str) -> Value {
    // The key names the operation only, so it holds one change in total.
    stored_record(
        "machineAllowanceChanged",
        operation,
        workspace,
        state,
        permission,
    )
}

/// The receipt of an operation that found its pair already as requested.
pub(super) fn receipt(operation: &str, workspace: &str, state: &str, permission: &str) -> Value {
    stored_record(
        "machineAllowanceUnchanged",
        operation,
        workspace,
        state,
        permission,
    )
}

fn stored_record(
    kind: &str,
    operation: &str,
    workspace: &str,
    state: &str,
    permission: &str,
) -> Value {
    json!([
        format!("personLink:{operation}:{kind}"),
        FIRST_MACHINE,
        workspace,
        state,
        OWNER,
        permission,
    ])
}

/// The allowance changes a person made over the person link that the audit
/// feed shows, as `[machine, workspace, state, permission]`, sorted.
pub(super) async fn audited_person_allowances(
    socket: &mut WebSocket,
    serial: u16,
    organization: &str,
) -> Result<Vec<Value>> {
    let page = super::organization_reads::call_reply(
        socket,
        serial,
        organization,
        "readOrganizationChangeRecords",
        json!({"limit":100}),
    )
    .await?;
    let records = page
        .get("records")
        .and_then(Value::as_array)
        .ok_or("expected the audit records")?;
    if let Some(receipt) = records
        .iter()
        .find(|record| record.get("kind") == Some(&json!("machineAllowanceUnchanged")))
    {
        return Err(format!("the audit feed shows a receipt: {receipt}").into());
    }
    let mut changes: Vec<Value> = records
        .iter()
        .filter(|record| {
            record.get("kind") == Some(&json!("machineAllowanceChanged"))
                && record.pointer("/origin/kind") == Some(&json!("person"))
                && [ALLOW, WITHDRAW]
                    .map(|permission| Some(json!(permission)))
                    .contains(&record.pointer("/origin/permissionChecked").cloned())
        })
        .map(|record| {
            if record.pointer("/origin/personId") != Some(&json!(OWNER)) {
                return Err(format!("unexpected audit origin: {record}"));
            }
            Ok(json!([
                record.get("machineId"),
                record.get("workspaceId"),
                record.get("state"),
                record.pointer("/origin/permissionChecked"),
            ]))
        })
        .collect::<std::result::Result<_, _>>()?;
    changes.sort_by_key(Value::to_string);
    Ok(changes)
}

/// `audited_person_allowances` expectation for `[workspace, state, permission]` rows.
pub(super) fn audited(rows: &[(&str, &str, &str)]) -> Vec<Value> {
    let mut expected: Vec<Value> = rows
        .iter()
        .map(|(workspace, state, permission)| json!([FIRST_MACHINE, workspace, state, permission]))
        .collect();
    expected.sort_by_key(Value::to_string);
    expected
}

/// One allowance call on the person socket, answered as `expected`.
pub(super) async fn set_call(
    socket: &mut WebSocket,
    serial: u16,
    organization: &str,
    request: Value,
    expected: Value,
) -> Result<()> {
    expect_call(
        socket,
        serial,
        organization,
        SET_CALL,
        request,
        answered(organization, SET_CALL, expected),
    )
    .await
}

pub(super) async fn expect_list(
    socket: &mut WebSocket,
    organization: &str,
    serial: u16,
    machines: Value,
) -> Result<()> {
    expect_call(
        socket,
        serial,
        organization,
        LIST_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?}),
        answered(
            organization,
            LIST_CALL,
            json!({"machines":machines,"next":null}),
        ),
    )
    .await
}

pub(super) async fn expect_rows(
    host: &impl PersonLinkEdgeHost,
    sql: &'static str,
    expected: Vec<Value>,
    label: &str,
) -> Result<()> {
    let rows = host.rows(sql).await?;
    if rows != expected {
        return Err(format!("{label}: stored {rows:?}, expected {expected:?}").into());
    }
    Ok(())
}
